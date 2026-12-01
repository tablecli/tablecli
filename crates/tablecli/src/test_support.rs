//! Test-only helpers that hand an [`App`] its messages until the
//! background work a test started is done.
//!
//! Every piece of background work in the app is a task that holds a clone
//! of the app's message sender ([`App::tx`]) until it has sent its last
//! message; the only sender that outlives a task is the app's own. So the
//! receiver knows when no task is left: [`settle`] waits for exactly that,
//! with no fixed pause. [`pump_until`] is for a test that looks at the app
//! while work is meant to be still running, and [`pump_for`] for one whose
//! subject is the passing of time ("nothing happens within…").

use crate::app::{App, Msg};
use std::future::Future;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

/// How long any one wait may take before the test fails.
const LIMIT: Duration = Duration::from_secs(30);

/// How often [`settle`] looks at the count of senders while the queue is
/// empty: `recv` doesn't wake when a task merely drops its sender.
const POLL: Duration = Duration::from_millis(2);

/// Handles messages until no background task is left and the queue is
/// empty. Panics after 30 s, saying how many senders are still alive.
///
/// The app's own sender is expected to stay; a test that keeps clones of
/// its own uses [`settle_keeping`].
pub(crate) async fn settle(app: &mut App, rx: &mut UnboundedReceiver<Msg>) {
    settle_keeping(app, rx, 0).await;
}

/// [`settle`] for a test that holds `kept` clones of the sender itself,
/// besides the app's own: they are not background work.
pub(crate) async fn settle_keeping(app: &mut App, rx: &mut UnboundedReceiver<Msg>, kept: usize) {
    settle_inbox(rx, |msg| app.on_msg(msg), 1 + kept, LIMIT).await;
}

/// Handles messages until `done(app)` holds; panics with `what` after
/// 30 s. For a test that looks at the app while work is still running (a
/// query left running to cancel it, a connection attempt that hangs).
///
/// `done` is asked again after every message and at least every few
/// milliseconds, so it may also look at things outside the app (what a
/// test connection was sent).
pub(crate) async fn pump_until(
    app: &mut App,
    rx: &mut UnboundedReceiver<Msg>,
    what: &str,
    done: impl Fn(&App) -> bool,
) {
    let deadline = Instant::now() + LIMIT;
    while !done(app) {
        assert!(
            Instant::now() < deadline,
            "timed out after {LIMIT:?} waiting for {what}; status: {:?}",
            app.status
        );
        if let Ok(Some(msg)) = tokio::time::timeout(POLL, rx.recv()).await {
            app.on_msg(msg);
        }
    }
}

/// Handles messages for `duration`, however many come. Only where the
/// passing of time is what the test is about; say why at the call.
pub(crate) async fn pump_for(app: &mut App, rx: &mut UnboundedReceiver<Msg>, duration: Duration) {
    let end = Instant::now() + duration;
    while let Ok(Some(msg)) =
        tokio::time::timeout(end.saturating_duration_since(Instant::now()), rx.recv()).await
    {
        app.on_msg(msg);
    }
}

/// The receiving end of a channel, as [`settle_inbox`] sees it.
trait Inbox {
    type Item;
    /// A message already queued, if any.
    fn take(&mut self) -> Option<Self::Item>;
    /// How many senders are alive.
    fn senders(&self) -> usize;
    /// The next message, if one comes within `within`.
    fn wait(&mut self, within: Duration) -> impl Future<Output = Option<Self::Item>>;
}

impl<T> Inbox for UnboundedReceiver<T> {
    type Item = T;

    fn take(&mut self) -> Option<T> {
        self.try_recv().ok()
    }

    fn senders(&self) -> usize {
        self.sender_strong_count()
    }

    async fn wait(&mut self, within: Duration) -> Option<T> {
        tokio::time::timeout(within, self.recv())
            .await
            .ok()
            .flatten()
    }
}

/// Hands every message to `handle` until at most `idle` senders are alive
/// and the queue is empty; panics after `limit`.
async fn settle_inbox<I: Inbox>(
    inbox: &mut I,
    mut handle: impl FnMut(I::Item),
    idle: usize,
    limit: Duration,
) {
    let deadline = Instant::now() + limit;
    loop {
        while let Some(msg) = inbox.take() {
            handle(msg);
        }
        let alive = inbox.senders();
        if alive <= idle {
            // The count first, then the queue once more: a task sends its
            // last message before it drops its sender, so that message
            // can have come in since the queue was last empty.
            match inbox.take() {
                Some(msg) => {
                    handle(msg);
                    continue;
                }
                None => return,
            }
        }
        assert!(
            Instant::now() < deadline,
            "background work still running after {limit:?}: \
             {alive} senders alive, {idle} expected once it is done"
        );
        if let Some(msg) = inbox.wait(POLL).await {
            handle(msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Outcome;
    use std::collections::VecDeque;
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

    /// Longer than the 300 ms of quiet tests used to take for "done".
    const SLOW: Duration = Duration::from_millis(400);

    #[tokio::test]
    async fn waits_for_a_task_that_answers_after_a_pause() {
        let (tx, mut rx) = unbounded_channel::<u32>();
        let task = tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SLOW).await;
            let _ = task.send(7);
        });
        let mut got = Vec::new();
        settle_inbox(&mut rx, |n| got.push(n), 1, LIMIT).await;
        assert_eq!(got, [7]);
        drop(tx);
    }

    /// Each answer starts the next task, as a catalog load that is
    /// followed by a refresh: the chain is followed to its end.
    #[tokio::test]
    async fn follows_a_chain_of_tasks_to_its_end() {
        fn start(tx: &UnboundedSender<u32>, n: u32) {
            let task = tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let _ = task.send(n);
            });
        }
        let (tx, mut rx) = unbounded_channel::<u32>();
        start(&tx, 1);
        let mut got = Vec::new();
        settle_inbox(
            &mut rx,
            |n| {
                got.push(n);
                if n < 4 {
                    start(&tx, n + 1);
                }
            },
            1,
            LIMIT,
        )
        .await;
        assert_eq!(got, [1, 2, 3, 4]);
    }

    #[tokio::test]
    #[should_panic(expected = "background work still running after 50ms: 2 senders alive")]
    async fn a_task_that_never_ends_fails_with_the_count() {
        let (tx, mut rx) = unbounded_channel::<u32>();
        let task = tx.clone();
        tokio::spawn(async move {
            std::future::pending::<()>().await;
            drop(task);
        });
        settle_inbox(&mut rx, |_| {}, 1, Duration::from_millis(50)).await;
        drop(tx);
    }

    /// An inbox where the last task sends its message and drops its
    /// sender at the worst moment: right after the queue was found empty,
    /// before the count is read.
    struct Racy {
        queue: VecDeque<u32>,
        senders: std::cell::Cell<usize>,
        last: std::cell::Cell<Option<u32>>,
        late: std::cell::RefCell<VecDeque<u32>>,
    }

    impl Inbox for Racy {
        type Item = u32;

        fn take(&mut self) -> Option<u32> {
            let late = self.late.get_mut().pop_front();
            late.or_else(|| self.queue.pop_front())
        }

        fn senders(&self) -> usize {
            if let Some(n) = self.last.take() {
                self.late.borrow_mut().push_back(n);
                self.senders.set(self.senders.get() - 1);
            }
            self.senders.get()
        }

        async fn wait(&mut self, _: Duration) -> Option<u32> {
            self.take()
        }
    }

    #[tokio::test]
    async fn reads_the_count_before_the_queue() {
        let mut inbox = Racy {
            queue: VecDeque::from([1]),
            senders: std::cell::Cell::new(2),
            last: std::cell::Cell::new(Some(2)),
            late: std::cell::RefCell::new(VecDeque::new()),
        };
        let mut got = Vec::new();
        settle_inbox(&mut inbox, |n| got.push(n), 1, LIMIT).await;
        assert_eq!(got, [1, 2], "the message sent just before the drop");
    }

    fn app() -> (App, UnboundedReceiver<Msg>) {
        let (tx, rx) = unbounded_channel();
        let app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        (app, rx)
    }

    /// A task of the app's: holds a clone of its sender, sends `text` as
    /// the status after `pause`, then ends.
    fn later(app: &App, pause: Duration, text: &'static str) {
        let tx = app.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(pause).await;
            let _ = tx.send(Msg::Status(Outcome::Info(text.into())));
        });
    }

    fn status(app: &App) -> Option<&str> {
        match &app.status {
            Some(Outcome::Info(s)) => Some(s),
            _ => None,
        }
    }

    #[tokio::test]
    async fn settle_hands_the_app_what_its_tasks_send() {
        let (mut app, mut rx) = app();
        later(&app, SLOW, "done");
        settle(&mut app, &mut rx).await;
        assert_eq!(status(&app), Some("done"));
    }

    #[tokio::test]
    async fn settle_keeping_leaves_the_tests_own_senders_out() {
        let (mut app, mut rx) = app();
        let mine = app.tx.clone();
        later(&app, SLOW, "done");
        settle_keeping(&mut app, &mut rx, 1).await;
        assert_eq!(status(&app), Some("done"));
        drop(mine);
    }

    #[tokio::test]
    async fn pump_until_returns_while_work_still_runs() {
        let (mut app, mut rx) = app();
        let tx = app.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Msg::Status(Outcome::Info("started".into())));
            std::future::pending::<()>().await;
        });
        pump_until(&mut app, &mut rx, "the start", |a| {
            status(a) == Some("started")
        })
        .await;
        assert_eq!(rx.sender_strong_count(), 2, "the task still runs");
    }

    /// The condition can depend on something no message announces.
    #[tokio::test]
    async fn pump_until_asks_again_without_a_message() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (mut app, mut rx) = app();
        let flag = Arc::new(AtomicBool::new(false));
        let set = flag.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            set.store(true, Ordering::SeqCst);
        });
        pump_until(&mut app, &mut rx, "the flag", |_| {
            flag.load(Ordering::SeqCst)
        })
        .await;
    }

    #[tokio::test]
    async fn pump_for_handles_messages_for_the_whole_time() {
        let (mut app, mut rx) = app();
        later(&app, Duration::from_millis(20), "first");
        later(&app, Duration::from_millis(50), "second");
        let start = Instant::now();
        pump_for(&mut app, &mut rx, Duration::from_millis(500)).await;
        assert!(start.elapsed() >= Duration::from_millis(500));
        assert_eq!(status(&app), Some("second"));
    }
}
