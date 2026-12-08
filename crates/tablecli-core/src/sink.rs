//! Streaming result delivery from adapters to the UI (ADR 0003).
//!
//! An adapter receives a [`RowSink`], declares its columns, pushes rows and
//! finally calls [`RowSink::finish`], which is the *only* way to obtain the
//! [`ExecSummary`] that `execute` must return. Rows are buffered into batches and
//! sent over a bounded channel; the consumer receives [`ResultEvent`]s.
//!
//! Messages the server sends while a statement runs (`NOTICE`, `WARNING`,
//! the lines of `VACUUM VERBOSE`) travel in the same stream, in the order
//! they came: [`RowSink::message`]. A statement keeps the first
//! [`MAX_MESSAGES`] of them, and at most [`MAX_MESSAGE_BYTES`] of text
//! ([`MessageBudget`]); [`ExecSummary::messages_dropped`] says how many
//! more came.
//!
//! Blocking adapters receive a [`BlockingRowSink`] instead, which has the same
//! API with synchronous methods. Keeping the two as distinct types means a
//! blocking send can never be issued from async code by accident.

use std::ops::ControlFlow;

use tokio::sync::mpsc;

use crate::value::{Column, Row, Value};

/// Default number of rows per batch sent to the consumer.
pub const DEFAULT_BATCH_SIZE: usize = 512;
/// Default channel capacity, in batches.
pub const DEFAULT_CHANNEL_CAPACITY: usize = 8;

/// Messages a statement keeps (see [`RowSink::message`]).
pub const MAX_MESSAGES: usize = 1000;
/// Text of messages a statement keeps, in bytes (severity and text).
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// A message the server sent while a statement ran: a notice, a warning,
/// a line of `VACUUM VERBOSE`. The text is the server's, as it sent it:
/// it may hold line breaks and control characters, so a consumer that
/// shows it makes them harmless first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// The severity as the server names it (`NOTICE`, `WARNING`, `Note`…).
    pub severity: String,
    /// The message, then any detail and hint on lines of their own.
    pub text: String,
}

impl Message {
    /// A message of `severity` saying `text`.
    pub fn new(severity: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            severity: severity.into(),
            text: text.into(),
        }
    }

    /// Bytes counted against [`MAX_MESSAGE_BYTES`].
    pub fn size(&self) -> usize {
        self.severity.len() + self.text.len()
    }
}

/// What a statement keeps of the server's messages: the first
/// [`MAX_MESSAGES`], and at most [`MAX_MESSAGE_BYTES`] of their text.
///
/// A message that doesn't fit in the bytes left is cut to them, on a
/// character boundary, and says so (`… (cut: 2.9 MiB)`, its whole size),
/// so its beginning is seen; the budget is then spent, and every later
/// message is only counted, as are those past [`MAX_MESSAGES`]. Only when
/// too little is left for any of its text is a message dropped whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MessageBudget {
    kept: usize,
    bytes: usize,
    dropped: u64,
}

impl MessageBudget {
    /// `message` as kept (perhaps cut), or `None` if it is only counted.
    pub fn admit(&mut self, message: Message) -> Option<Message> {
        if self.kept >= MAX_MESSAGES || self.bytes >= MAX_MESSAGE_BYTES {
            self.dropped += 1;
            return None;
        }
        let size = message.size();
        if self.bytes + size <= MAX_MESSAGE_BYTES {
            self.kept += 1;
            self.bytes += size;
            return Some(message);
        }
        let marker = format!(" … (cut: {})", human_size(message.text.len()));
        let room =
            (MAX_MESSAGE_BYTES - self.bytes).saturating_sub(message.severity.len() + marker.len());
        let end = message.text.floor_char_boundary(room);
        if end == 0 {
            self.dropped += 1;
            return None;
        }
        let mut text = message.text;
        text.truncate(end);
        text.push_str(&marker);
        self.kept += 1;
        self.bytes = MAX_MESSAGE_BYTES;
        Some(Message {
            severity: message.severity,
            text,
        })
    }

    /// Counts `n` messages dropped elsewhere.
    pub fn add_dropped(&mut self, n: u64) {
        self.dropped += n;
    }

    /// Messages only counted so far.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Takes the count of messages only counted, leaving zero.
    pub fn take_dropped(&mut self) -> u64 {
        std::mem::take(&mut self.dropped)
    }
}

/// `3.0 MiB`, `12.5 KiB`, `800 bytes`.
fn human_size(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KIB * KIB {
        format!("{:.1} MiB", b / (KIB * KIB))
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} bytes")
    }
}

/// Messages sent from a running statement to the consumer.
#[derive(Debug, Clone, PartialEq)]
pub enum ResultEvent {
    /// Column metadata; always sent before the first [`ResultEvent::Rows`].
    Columns(Vec<Column>),
    /// Columns that join the result after rows were sent (a field first
    /// seen in a later document), after those of [`ResultEvent::Columns`]
    /// and any added before. The rows sent before lack them: a consumer
    /// that keeps rows treats those cells as [`Value::Absent`]. Rows sent
    /// after have them, at the end.
    ColumnsAdded(Vec<Column>),
    /// A batch of rows.
    Rows(Vec<Row>),
    /// A message from the server, after the rows that came before it.
    Message(Message),
}

/// Outcome of one statement. Obtainable only through `finish`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecSummary {
    /// Whether the statement produced a result set (even an empty one).
    pub has_result_set: bool,
    /// Rows delivered to the consumer.
    pub rows: u64,
    /// `true` when more rows existed than the limit allowed.
    pub truncated: bool,
    /// Rows inserted/updated/deleted, when the driver reports it.
    pub rows_affected: Option<u64>,
    /// `true` when the result stopped because it hit the memory cap
    /// (`truncated` is then also set).
    pub memory_capped: bool,
    /// Messages the server sent past what a statement keeps
    /// ([`MAX_MESSAGES`], [`MAX_MESSAGE_BYTES`]): counted, not delivered.
    pub messages_dropped: u64,
}

/// Shared state behind both sink flavours.
#[derive(Debug)]
struct SinkState {
    tx: mpsc::Sender<ResultEvent>,
    limit: Option<u64>,
    batch_size: usize,
    columns: Option<Vec<Column>>,
    columns_sent: bool,
    buffer: Vec<Row>,
    rows: u64,
    truncated: bool,
    disconnected: bool,
    /// Memory budget for the delivered rows, and what they use so far.
    max_bytes: Option<usize>,
    bytes: usize,
    memory_capped: bool,
    /// What is kept of the server's messages.
    messages: MessageBudget,
}

/// What to do after accepting a row.
enum Accept {
    /// Keep going.
    Continue,
    /// Buffer is full; flush, then keep going.
    Flush,
    /// Limit reached or consumer gone; flush and stop.
    Stop,
}

impl SinkState {
    fn new(tx: mpsc::Sender<ResultEvent>, limit: Option<u64>, batch_size: usize) -> Self {
        Self {
            tx,
            limit,
            batch_size: batch_size.max(1),
            columns: None,
            columns_sent: false,
            buffer: Vec::new(),
            rows: 0,
            truncated: false,
            disconnected: false,
            max_bytes: None,
            bytes: 0,
            memory_capped: false,
            messages: MessageBudget::default(),
        }
    }

    fn accept(&mut self, row: Vec<Value>) -> Accept {
        if self.disconnected || self.truncated {
            return Accept::Stop;
        }
        if self.limit.is_some_and(|limit| self.rows >= limit) {
            // This is the `limit + 1`-th row: it proves the result was truncated.
            self.truncated = true;
            return Accept::Stop;
        }
        let size = std::mem::size_of::<Row>() + row.iter().map(Value::heap_size).sum::<usize>();
        if self.max_bytes.is_some_and(|max| self.bytes + size > max) {
            // Over the memory budget: stop instead of growing until the
            // process is killed (keeps what was delivered so far).
            self.truncated = true;
            self.memory_capped = true;
            return Accept::Stop;
        }
        self.bytes += size;
        self.buffer.push(row.into_boxed_slice());
        self.rows += 1;
        if self.limit.is_some_and(|limit| self.rows >= limit) {
            // Keep accepting one more row to detect truncation, but flush now so
            // the consumer sees everything even if the adapter stops here.
            return Accept::Flush;
        }
        if self.buffer.len() >= self.batch_size {
            Accept::Flush
        } else {
            Accept::Continue
        }
    }

    /// Adds `columns` at the end of the result's. Before any row is sent
    /// they join the declared columns (the rows still buffered get
    /// [`Value::Absent`] for them); after, the buffered rows are sent first
    /// and the columns follow in a [`ResultEvent::ColumnsAdded`], which
    /// this returns.
    fn add_columns(&mut self, columns: Vec<Column>) -> Vec<ResultEvent> {
        if columns.is_empty() {
            return Vec::new();
        }
        if !self.columns_sent {
            let n = columns.len();
            self.columns.get_or_insert_with(Vec::new).extend(columns);
            for row in &mut self.buffer {
                let mut wider = std::mem::take(row).into_vec();
                wider.resize(wider.len() + n, Value::Absent);
                *row = wider.into_boxed_slice();
            }
            self.bytes += self.buffer.len() * n * std::mem::size_of::<Value>();
            return Vec::new();
        }
        let mut events = self.take_pending();
        // What the consumer adds to the rows it holds.
        let sent = usize::try_from(self.rows).unwrap_or(usize::MAX);
        self.bytes = self
            .bytes
            .saturating_add(sent.saturating_mul(columns.len() * std::mem::size_of::<Value>()));
        if let Some(cols) = &mut self.columns {
            cols.extend(columns.iter().cloned());
        }
        events.push(ResultEvent::ColumnsAdded(columns));
        events
    }

    /// Events to send for a flush, in order.
    fn take_pending(&mut self) -> Vec<ResultEvent> {
        let mut events = Vec::with_capacity(2);
        if !self.columns_sent && self.columns.is_some() {
            self.columns_sent = true;
            events.push(ResultEvent::Columns(
                self.columns.clone().unwrap_or_default(),
            ));
        }
        if !self.buffer.is_empty() {
            let cap = self.batch_size.min(1024);
            let batch = std::mem::replace(&mut self.buffer, Vec::with_capacity(cap));
            events.push(ResultEvent::Rows(batch));
        }
        events
    }

    fn summary(&self, rows_affected: Option<u64>) -> ExecSummary {
        ExecSummary {
            has_result_set: self.columns.is_some(),
            rows: self.rows,
            truncated: self.truncated,
            rows_affected,
            memory_capped: self.memory_capped,
            messages_dropped: self.messages.dropped(),
        }
    }

    fn after_flush(&self, accept: Accept) -> ControlFlow<()> {
        match accept {
            Accept::Stop => ControlFlow::Break(()),
            _ if self.disconnected => ControlFlow::Break(()),
            _ => ControlFlow::Continue(()),
        }
    }
}

/// Async sink handed to [`crate::Connection::execute`].
#[derive(Debug)]
pub struct RowSink {
    state: SinkState,
}

impl RowSink {
    /// Creates a sink sending to `tx`. `limit = None` means unlimited.
    pub fn new(tx: mpsc::Sender<ResultEvent>, limit: Option<u64>) -> Self {
        Self::with_batch_size(tx, limit, DEFAULT_BATCH_SIZE)
    }

    /// Like [`RowSink::new`] with a custom batch size.
    pub fn with_batch_size(
        tx: mpsc::Sender<ResultEvent>,
        limit: Option<u64>,
        batch_size: usize,
    ) -> Self {
        Self {
            state: SinkState::new(tx, limit, batch_size),
        }
    }

    /// Caps the memory the delivered rows may use (estimated); `None` means
    /// no cap.
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: Option<usize>) -> Self {
        self.state.max_bytes = max_bytes;
        self
    }

    /// The row limit (`None` = unlimited), e.g. to pass on to a plugin.
    pub fn limit(&self) -> Option<u64> {
        self.state.limit
    }

    /// Creates a sink and the receiver for its events.
    pub fn channel(limit: Option<u64>) -> (Self, mpsc::Receiver<ResultEvent>) {
        let (tx, rx) = mpsc::channel(DEFAULT_CHANNEL_CAPACITY);
        (Self::new(tx, limit), rx)
    }

    /// Declares the result columns. Call once, before pushing rows, for every
    /// statement that returns a result set — even an empty one.
    pub fn set_columns(&mut self, columns: Vec<Column>) {
        self.state.columns = Some(columns);
    }

    /// Adds columns at the end of the result's, for a field first seen
    /// after rows were pushed (documents differ). Rows pushed before lack
    /// them (they read as [`Value::Absent`]); rows pushed after must have
    /// them, at the end. Call [`RowSink::set_columns`] first.
    pub async fn add_columns(&mut self, columns: Vec<Column>) {
        for event in self.state.add_columns(columns) {
            if self.state.disconnected {
                break;
            }
            if self.state.tx.send(event).await.is_err() {
                self.state.disconnected = true;
            }
        }
    }

    /// Pushes a row. Returns [`ControlFlow::Break`] when the adapter should stop
    /// fetching (limit reached or the consumer went away).
    pub async fn push(&mut self, row: Vec<Value>) -> ControlFlow<()> {
        let accept = self.state.accept(row);
        if !matches!(accept, Accept::Continue) {
            self.flush().await;
        }
        self.state.after_flush(accept)
    }

    async fn flush(&mut self) {
        for event in self.state.take_pending() {
            if self.state.tx.send(event).await.is_err() {
                self.state.disconnected = true;
                break;
            }
        }
    }

    /// Sends a message from the server, after the rows pushed before it.
    /// What is kept of it follows [`MessageBudget`]: past the limits it is
    /// cut, or only counted ([`ExecSummary::messages_dropped`]). Never
    /// stops the statement.
    pub async fn message(&mut self, message: Message) {
        let Some(message) = self.state.messages.admit(message) else {
            return;
        };
        if self.state.disconnected {
            return;
        }
        self.flush().await;
        if !self.state.disconnected
            && self
                .state
                .tx
                .send(ResultEvent::Message(message))
                .await
                .is_err()
        {
            self.state.disconnected = true;
        }
    }

    /// Counts `n` messages the adapter had to drop before handing them in
    /// (its own buffer was full), with those past the limits.
    pub fn messages_dropped(&mut self, n: u64) {
        self.state.messages.add_dropped(n);
    }

    /// Flushes remaining rows and returns the statement summary.
    pub async fn finish(mut self, rows_affected: Option<u64>) -> ExecSummary {
        self.flush().await;
        self.state.summary(rows_affected)
    }

    /// Converts into the blocking flavour, for use on a dedicated thread.
    pub fn into_blocking(self) -> BlockingRowSink {
        BlockingRowSink { state: self.state }
    }
}

/// Blocking sink handed to [`crate::BlockingConnection::execute`]. Must only be
/// used outside the async runtime (e.g. on a dedicated worker thread).
#[derive(Debug)]
pub struct BlockingRowSink {
    state: SinkState,
}

impl BlockingRowSink {
    /// See [`RowSink::set_columns`].
    pub fn set_columns(&mut self, columns: Vec<Column>) {
        self.state.columns = Some(columns);
    }

    /// See [`RowSink::add_columns`].
    pub fn add_columns(&mut self, columns: Vec<Column>) {
        for event in self.state.add_columns(columns) {
            if self.state.disconnected {
                break;
            }
            if self.state.tx.blocking_send(event).is_err() {
                self.state.disconnected = true;
            }
        }
    }

    /// See [`RowSink::push`].
    pub fn push(&mut self, row: Vec<Value>) -> ControlFlow<()> {
        let accept = self.state.accept(row);
        if !matches!(accept, Accept::Continue) {
            self.flush();
        }
        self.state.after_flush(accept)
    }

    fn flush(&mut self) {
        for event in self.state.take_pending() {
            if self.state.tx.blocking_send(event).is_err() {
                self.state.disconnected = true;
                break;
            }
        }
    }

    /// See [`RowSink::message`].
    pub fn message(&mut self, message: Message) {
        let Some(message) = self.state.messages.admit(message) else {
            return;
        };
        if self.state.disconnected {
            return;
        }
        self.flush();
        if !self.state.disconnected
            && self
                .state
                .tx
                .blocking_send(ResultEvent::Message(message))
                .is_err()
        {
            self.state.disconnected = true;
        }
    }

    /// See [`RowSink::messages_dropped`].
    pub fn messages_dropped(&mut self, n: u64) {
        self.state.messages.add_dropped(n);
    }

    /// See [`RowSink::finish`].
    pub fn finish(mut self, rows_affected: Option<u64>) -> ExecSummary {
        self.flush();
        self.state.summary(rows_affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(i: i64) -> Vec<Value> {
        vec![Value::Int(i)]
    }

    async fn collect(mut rx: mpsc::Receiver<ResultEvent>) -> (Option<Vec<Column>>, Vec<i64>) {
        let mut cols = None;
        let mut values = Vec::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => {
                    assert!(values.is_empty(), "columns must come first");
                    cols = Some(c);
                }
                ResultEvent::Rows(rows) => values.extend(rows.iter().map(|r| match r[0] {
                    Value::Int(i) => i,
                    _ => unreachable!(),
                })),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, values)
    }

    fn drain(rx: &mut mpsc::Receiver<ResultEvent>) -> Vec<ResultEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        events
    }

    /// A column added before any row was sent joins the declared columns,
    /// and the rows still buffered lack it.
    #[tokio::test]
    async fn columns_added_before_rows_are_sent_join_the_columns() {
        let (tx, mut rx) = mpsc::channel(64);
        let mut sink = RowSink::with_batch_size(tx, None, 10);
        sink.set_columns(vec![Column::new("a", "int")]);
        assert!(sink.push(row(1)).await.is_continue());
        sink.add_columns(vec![Column::new("b", "int")]).await;
        assert!(
            sink.push(vec![Value::Int(2), Value::Int(3)])
                .await
                .is_continue()
        );
        sink.finish(None).await;
        let events = drain(&mut rx);
        assert_eq!(
            events,
            [
                ResultEvent::Columns(vec![Column::new("a", "int"), Column::new("b", "int")]),
                ResultEvent::Rows(vec![
                    vec![Value::Int(1), Value::Absent].into(),
                    vec![Value::Int(2), Value::Int(3)].into(),
                ]),
            ]
        );
    }

    /// After rows were sent, they go first and the column follows in an
    /// event of its own; the rows after it have it.
    #[test]
    fn columns_added_after_rows_are_sent_come_in_order() {
        let (tx, mut rx) = mpsc::channel(64);
        let mut sink = RowSink::with_batch_size(tx, None, 2).into_blocking();
        sink.set_columns(vec![Column::new("a", "int")]);
        for i in 0..3 {
            assert!(sink.push(row(i)).is_continue());
        }
        sink.add_columns(vec![Column::new("b", "")]);
        sink.add_columns(Vec::new());
        assert!(sink.push(vec![Value::Int(3), Value::Int(4)]).is_continue());
        let summary = sink.finish(None);
        assert_eq!(summary.rows, 4);
        assert_eq!(
            drain(&mut rx),
            [
                ResultEvent::Columns(vec![Column::new("a", "int")]),
                ResultEvent::Rows(vec![row(0).into(), row(1).into()]),
                ResultEvent::Rows(vec![row(2).into()]),
                ResultEvent::ColumnsAdded(vec![Column::new("b", "")]),
                ResultEvent::Rows(vec![vec![Value::Int(3), Value::Int(4)].into()]),
            ]
        );
    }

    #[tokio::test]
    async fn limit_plus_one_detects_truncation() {
        let (tx, rx) = mpsc::channel(64);
        let consumer = tokio::spawn(collect(rx));
        let mut sink = RowSink::with_batch_size(tx, Some(3), 2);
        sink.set_columns(vec![Column::new("n", "int")]);
        let mut pushed = 0;
        for i in 0..10 {
            pushed += 1;
            if sink.push(row(i)).await.is_break() {
                break;
            }
        }
        let summary = sink.finish(None).await;
        assert_eq!(pushed, 4, "adapter is stopped on the limit+1-th row");
        assert!(summary.truncated);
        assert_eq!(summary.rows, 3);
        let (cols, values) = consumer.await.expect("consumer task");
        assert_eq!(cols.map(|c| c.len()), Some(1));
        assert_eq!(values, vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn exactly_limit_rows_is_not_truncated() {
        let (sink, rx) = RowSink::channel(Some(2));
        let consumer = tokio::spawn(collect(rx));
        let mut sink = sink;
        sink.set_columns(vec![Column::new("n", "int")]);
        assert!(sink.push(row(1)).await.is_continue());
        assert!(sink.push(row(2)).await.is_continue());
        let summary = sink.finish(None).await;
        assert!(!summary.truncated);
        assert_eq!(consumer.await.expect("consumer").1, vec![1, 2]);
    }

    #[tokio::test]
    async fn empty_result_set_still_sends_columns() {
        let (mut sink, rx) = RowSink::channel(None);
        sink.set_columns(vec![Column::new("a", "")]);
        let summary = sink.finish(None).await;
        assert!(summary.has_result_set);
        let (cols, values) = collect(rx).await;
        assert!(cols.is_some());
        assert!(values.is_empty());
    }

    #[tokio::test]
    async fn statement_without_result_set() {
        let (sink, rx) = RowSink::channel(None);
        let summary = sink.finish(Some(7)).await;
        assert!(!summary.has_result_set);
        assert_eq!(summary.rows_affected, Some(7));
        assert_eq!(collect(rx).await, (None, vec![]));
    }

    #[tokio::test]
    async fn dropped_consumer_stops_adapter() {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let mut sink = RowSink::with_batch_size(tx, None, 1);
        sink.set_columns(vec![]);
        assert!(sink.push(row(1)).await.is_break());
    }

    #[tokio::test]
    async fn memory_cap_stops_the_result() {
        let (sink, rx) = RowSink::channel(None);
        let mut sink = sink.with_max_bytes(Some(64 * 1024));
        sink.set_columns(vec![Column::new("blob", "text")]);
        let consumer = tokio::spawn(collect_count(rx));
        let mut pushed = 0;
        for _ in 0..10_000 {
            pushed += 1;
            // ~1 KiB per row: the 64 KiB cap stops after ~60 rows.
            if sink
                .push(vec![Value::text("x".repeat(1024))])
                .await
                .is_break()
            {
                break;
            }
        }
        let summary = sink.finish(None).await;
        assert!(summary.memory_capped && summary.truncated);
        assert!(pushed < 100, "stopped early: {pushed}");
        assert_eq!(consumer.await.expect("consumer") as u64, summary.rows);
    }

    async fn collect_count(mut rx: mpsc::Receiver<ResultEvent>) -> usize {
        let mut n = 0;
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                n += r.len();
            }
        }
        n
    }

    /// A message comes after the rows pushed before it, though they were
    /// still buffered, and before the rows pushed after it.
    #[tokio::test]
    async fn messages_come_in_order_with_the_rows() {
        let (tx, mut rx) = mpsc::channel(64);
        let mut sink = RowSink::with_batch_size(tx, None, 100);
        sink.set_columns(vec![Column::new("n", "int")]);
        assert!(sink.push(row(1)).await.is_continue());
        sink.message(Message::new("NOTICE", "between")).await;
        assert!(sink.push(row(2)).await.is_continue());
        let summary = sink.finish(None).await;
        assert_eq!(summary.messages_dropped, 0);
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        assert!(matches!(&events[..], [
            ResultEvent::Columns(_),
            ResultEvent::Rows(a),
            ResultEvent::Message(m),
            ResultEvent::Rows(b),
        ] if a.len() == 1 && m.text == "between" && b.len() == 1));
    }

    /// A statement keeps the first `MAX_MESSAGES` messages and counts the
    /// rest; the rows are not stopped by them.
    #[tokio::test]
    async fn messages_past_the_limit_are_counted() {
        let (sink, rx) = RowSink::channel(None);
        let counting = tokio::spawn(async move {
            let mut rx = rx;
            let mut n = 0;
            while let Some(ev) = rx.recv().await {
                n += usize::from(matches!(ev, ResultEvent::Message(_)));
            }
            n
        });
        let mut sink = sink;
        for i in 0..MAX_MESSAGES + 250 {
            sink.message(Message::new("NOTICE", format!("{i}"))).await;
        }
        sink.messages_dropped(5);
        let summary = sink.finish(Some(1)).await;
        assert_eq!(counting.await.expect("consumer"), MAX_MESSAGES);
        assert_eq!(summary.messages_dropped, 255);
    }

    /// So does a statement whose messages are long, past `MAX_MESSAGE_BYTES`.
    #[test]
    fn long_messages_are_bounded_in_bytes() {
        let (tx, mut rx) = mpsc::channel(64);
        let mut sink = RowSink::new(tx, None).into_blocking();
        let text = "x".repeat(300 * 1024);
        let mut kept = 0;
        for _ in 0..10 {
            sink.message(Message::new("INFO", text.clone()));
            while let Ok(ev) = rx.try_recv() {
                kept += usize::from(matches!(ev, ResultEvent::Message(_)));
            }
        }
        let summary = sink.finish(None);
        assert_eq!(
            kept, 4,
            "three of 300 KiB fit in 1 MiB, and the start of a fourth"
        );
        assert_eq!(summary.messages_dropped, 6);
    }

    /// One message larger than the byte budget keeps its beginning, cut on
    /// a character boundary and marked; after it the budget is spent.
    #[test]
    fn a_message_larger_than_the_budget_is_cut() {
        let mut budget = MessageBudget::default();
        let text = "é".repeat(1_500_000); // 3,000,000 bytes
        let kept = budget
            .admit(Message::new("NOTICE", text))
            .expect("its beginning is kept");
        assert!(kept.size() <= MAX_MESSAGE_BYTES, "{}", kept.size());
        assert!(kept.size() > MAX_MESSAGE_BYTES - 64, "{}", kept.size());
        assert!(kept.text.starts_with("éé"));
        assert!(
            kept.text.ends_with("é … (cut: 2.9 MiB)"),
            "{}",
            &kept.text[kept.text.len() - 30..]
        );
        assert_eq!(budget.admit(Message::new("NOTICE", "after")), None);
        assert_eq!(budget.dropped(), 1);
        // A message that fits is kept whole; one past what is left is cut.
        let mut budget = MessageBudget::default();
        let half = "x".repeat(MAX_MESSAGE_BYTES / 2);
        assert_eq!(
            budget.admit(Message::new("", half.clone())),
            Some(Message::new("", half.clone()))
        );
        let cut = budget
            .admit(Message::new("", format!("{half}{half}")))
            .expect("cut");
        assert!(
            cut.text.ends_with(" … (cut: 1.0 MiB)"),
            "{}",
            &cut.text[cut.text.len() - 20..]
        );
    }

    #[test]
    fn blocking_sink_streams_batches() {
        let (tx, mut rx) = mpsc::channel(64);
        let mut sink = RowSink::with_batch_size(tx, None, 2).into_blocking();
        sink.set_columns(vec![Column::new("n", "int")]);
        for i in 0..5 {
            assert!(sink.push(row(i)).is_continue());
        }
        let summary = sink.finish(None);
        assert_eq!(summary.rows, 5);
        let mut batches = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            batches.push(ev);
        }
        // columns + [0,1] + [2,3] + [4]
        assert_eq!(batches.len(), 4);
    }
}
