//! The server's notices (`RAISE NOTICE`, the lines of `VACUUM VERBOSE`),
//! from the task that drives a session's connection to the statement that
//! is running on it.
//!
//! The protocol does not tie a notice to a statement: it comes on the
//! connection, between the replies. The driver hands it out of the
//! connection's future ([`tokio_postgres::Connection::poll_message`]), on
//! its own task, so [`drive`] reads it there and puts it in [`Notices`];
//! the running statement takes it out through [`PgSink`], before each row
//! and at its end. A notice read before a reply is in [`Notices`] before
//! that reply reaches the statement (the driver reads the socket in
//! order), so nothing that came before the end of a statement is missed.
//! Notices while no statement runs (a catalog load) are dropped, and so
//! are those caused by a statement the adapter sends for its own purposes
//! around the user's (the cursor's `BEGIN`, `SAVEPOINT`, `ROLLBACK`,
//! `CLOSE`…): [`Notices::quietly`]. For the same reason (in order), every
//! notice such a statement caused is in [`Notices`] when it returns, and
//! none of the user's statement comes while it runs.

use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};

use tablecli_core::{
    Column, ExecSummary, MAX_MESSAGE_BYTES, MAX_MESSAGES, Message, RowSink, Value,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_postgres::AsyncMessage;
use tokio_postgres::error::DbError;

/// Notices waiting for the running statement. Bounded as the sink is
/// ([`MAX_MESSAGES`], [`MAX_MESSAGE_BYTES`]), counted from the start of
/// the statement, so a function raising a million notices while its
/// statement waits for a reply does not fill the memory.
#[derive(Debug, Default)]
pub(crate) struct Notices(Mutex<Inbox>);

#[derive(Debug, Default)]
struct Inbox {
    /// The statement notices are for; `None` while none runs.
    open: Option<u64>,
    /// The last statement opened, to tell them apart.
    last: u64,
    queue: VecDeque<Message>,
    /// Kept since the statement started (taken out or not), their size,
    /// and how many more came.
    kept: usize,
    bytes: usize,
    dropped: u64,
}

impl Notices {
    fn inbox(&self) -> std::sync::MutexGuard<'_, Inbox> {
        // A panic while holding the lock leaves a valid inbox.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A statement starts: notices from now on are its own. Returns what
    /// [`Notices::close`] takes.
    pub(crate) fn open(&self) -> u64 {
        let mut inbox = self.inbox();
        inbox.last += 1;
        let id = inbox.last;
        *inbox = Inbox {
            open: Some(id),
            last: id,
            ..Inbox::default()
        };
        id
    }

    /// Statement `id` ended: notices are dropped again (unless another
    /// statement has opened since).
    pub(crate) fn close(&self, id: u64) {
        let mut inbox = self.inbox();
        if inbox.open == Some(id) {
            let last = inbox.last;
            *inbox = Inbox {
                last,
                ..Inbox::default()
            };
        }
    }

    fn push(&self, message: Message) {
        let mut inbox = self.inbox();
        if inbox.open.is_none() {
            return;
        }
        let size = message.size();
        if inbox.kept >= MAX_MESSAGES || inbox.bytes + size > MAX_MESSAGE_BYTES {
            inbox.dropped += 1;
            return;
        }
        inbox.kept += 1;
        inbox.bytes += size;
        inbox.queue.push_back(message);
    }

    /// The notices waiting, and how many were dropped since last asked.
    fn take(&self) -> (Vec<Message>, u64) {
        let mut inbox = self.inbox();
        let dropped = std::mem::take(&mut inbox.dropped);
        (inbox.queue.drain(..).collect(), dropped)
    }

    /// Runs `own`, a statement the adapter sends for its own purposes,
    /// and forgets what the server said about it: a warning about
    /// tablecli's `ROLLBACK` is not the user's.
    pub(crate) async fn quietly<F: std::future::Future>(&self, own: F) -> F::Output {
        let mark = self.mark();
        let out = own.await;
        self.forget_since(mark);
        out
    }

    /// Where the notices are now, for [`Notices::forget_since`].
    pub(crate) fn mark(&self) -> Mark {
        let inbox = self.inbox();
        Mark {
            open: inbox.open,
            len: inbox.queue.len(),
            kept: inbox.kept,
            bytes: inbox.bytes,
            dropped: inbox.dropped,
        }
    }

    /// Forgets the notices that came since `mark` (nothing was taken out
    /// meanwhile), unless another statement has started since.
    pub(crate) fn forget_since(&self, mark: Mark) {
        let mut inbox = self.inbox();
        if inbox.open == mark.open && inbox.queue.len() >= mark.len {
            inbox.queue.truncate(mark.len);
            inbox.kept = mark.kept;
            inbox.bytes = mark.bytes;
            inbox.dropped = mark.dropped;
        }
    }

    fn pending(&self) -> bool {
        let inbox = self.inbox();
        !inbox.queue.is_empty() || inbox.dropped > 0
    }
}

/// A point in the notices of a statement (see [`Notices::mark`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Mark {
    open: Option<u64>,
    len: usize,
    kept: usize,
    bytes: usize,
    dropped: u64,
}

/// Drives `connection` on a task of its own, as `tokio::spawn(connection)`
/// would, and puts its notices in `notices`.
pub(crate) fn drive<S, T>(mut connection: tokio_postgres::Connection<S, T>, notices: Arc<Notices>)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        // `None` or an error ends the connection (the client then reports
        // it closed), as the driver's own future does.
        while let Some(Ok(message)) = std::future::poll_fn(|cx| connection.poll_message(cx)).await {
            if let AsyncMessage::Notice(notice) = message {
                notices.push(Message::new(notice.severity(), text(&notice)));
            }
        }
    });
}

/// The server's message, then its detail and its hint on lines of their
/// own when it sent them.
pub(crate) fn text(db: &DbError) -> String {
    let mut text = db.message().to_owned();
    if let Some(detail) = db.detail() {
        text.push_str("\nDETAIL: ");
        text.push_str(detail);
    }
    if let Some(hint) = db.hint() {
        text.push_str("\nHINT: ");
        text.push_str(hint);
    }
    text
}

/// The statement's [`RowSink`], handing it the notices that came before
/// each row, and the rest at the end.
pub(crate) struct PgSink<'a> {
    sink: RowSink,
    notices: &'a Notices,
}

impl<'a> PgSink<'a> {
    pub(crate) fn new(sink: RowSink, notices: &'a Notices) -> Self {
        Self { sink, notices }
    }

    /// The notices the sink is handed, for [`Notices::quietly`].
    pub(crate) fn notices(&self) -> &'a Notices {
        self.notices
    }

    pub(crate) fn limit(&self) -> Option<u64> {
        self.sink.limit()
    }

    pub(crate) fn set_columns(&mut self, columns: Vec<Column>) {
        self.sink.set_columns(columns);
    }

    pub(crate) async fn push(&mut self, row: Vec<Value>) -> ControlFlow<()> {
        self.deliver().await;
        self.sink.push(row).await
    }

    async fn deliver(&mut self) {
        let (messages, dropped) = self.notices.take();
        for message in messages {
            self.sink.message(message).await;
        }
        self.sink.messages_dropped(dropped);
    }

    /// The statement ran: the last notices, then the summary.
    pub(crate) async fn finish(mut self, rows_affected: Option<u64>) -> ExecSummary {
        self.deliver().await;
        self.sink.finish(rows_affected).await
    }

    /// The statement failed: the notices it raised before are still
    /// delivered (`RAISE NOTICE` before `RAISE EXCEPTION`). Without any,
    /// nothing is sent, as before there were messages.
    pub(crate) async fn fail(mut self) {
        if self.notices.pending() {
            self.deliver().await;
            let _ = self.sink.finish(None).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_the_adapters_own_statements_cause_is_forgotten() {
        let notices = Notices::default();
        notices.open();
        notices.push(Message::new("NOTICE", "the user's"));
        notices
            .quietly(async { notices.push(Message::new("WARNING", "tablecli's")) })
            .await;
        notices.push(Message::new("NOTICE", "the user's again"));
        let texts: Vec<String> = notices.take().0.into_iter().map(|m| m.text).collect();
        assert_eq!(texts, ["the user's", "the user's again"]);
    }

    #[test]
    fn notices_are_kept_only_while_a_statement_runs_and_are_bounded() {
        let notices = Notices::default();
        notices.push(Message::new("NOTICE", "before"));
        let id = notices.open();
        for i in 0..MAX_MESSAGES + 10 {
            notices.push(Message::new("NOTICE", i.to_string()));
        }
        let (taken, dropped) = notices.take();
        assert_eq!((taken.len(), dropped), (MAX_MESSAGES, 10));
        assert_eq!(taken[0].text, "0", "the one before the statement is gone");
        // Taken out still counts: the statement keeps no more in all.
        notices.push(Message::new("NOTICE", "more"));
        assert_eq!(notices.take(), (vec![], 1));
        // A statement opened since is not closed by the earlier one.
        let next = notices.open();
        notices.close(id);
        notices.push(Message::new("NOTICE", "next"));
        assert_eq!(notices.take().0.len(), 1);
        notices.close(next);
        notices.push(Message::new("NOTICE", "after"));
        assert!(!notices.pending());
    }
}
