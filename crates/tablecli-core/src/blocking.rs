//! Bridge for blocking drivers (ADR 0003).
//!
//! SQLite and DuckDB expose blocking, `!Sync` connections. An adapter for such a
//! driver implements [`BlockingConnection`] with plain synchronous code, and
//! [`spawn_blocking_connection`] runs it on a dedicated OS thread that owns the
//! connection, exposing it as an async [`Connection`]. Commands are processed
//! one at a time, in order.
//!
//! [`Connection::close`] drops the driver connection on its thread and waits
//! for that, up to [`CLOSE_TIMEOUT`]: a file database writes what it holds
//! back into the file when closed (DuckDB checkpoints its write-ahead log,
//! SQLite in WAL mode its `-wal` file), which a process that exits while the
//! thread still holds the connection never lets it do.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::oneshot;

use crate::adapter::{Canceller, Connection, TransactionFlag};
use crate::catalog::{CatalogEntry, ObjectPath};
use crate::dashboard::Dashboard;
use crate::error::{Error, Result};
use crate::sink::{BlockingRowSink, ExecSummary, RowSink};

/// A synchronous connection, run on its own thread by
/// [`spawn_blocking_connection`]. Need not be `Send`: it is created on, and
/// never leaves, the worker thread.
pub trait BlockingConnection: 'static {
    /// See [`Connection::execute`].
    fn execute(&mut self, sql: &str, sink: BlockingRowSink) -> Result<ExecSummary>;

    /// See [`Connection::children`].
    fn children(&mut self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>>;

    /// See [`Connection::ddl`].
    fn ddl(&mut self, _path: &ObjectPath) -> Result<Option<String>> {
        Ok(None)
    }

    /// See [`Connection::transaction_open`]. Asked on the worker thread
    /// after each statement; the answer is kept for the async side.
    fn transaction_open(&self) -> Option<bool> {
        None
    }

    /// A thread-safe handle that interrupts the running statement. Called once,
    /// right after opening.
    fn canceller(&self) -> Option<Canceller> {
        None
    }

    /// See [`Connection::dashboard`].
    fn dashboard(&mut self) -> Result<Option<Dashboard>> {
        Ok(None)
    }
}

enum Command {
    Execute {
        sql: String,
        sink: BlockingRowSink,
        reply: oneshot::Sender<Result<ExecSummary>>,
    },
    Children {
        path: ObjectPath,
        reply: oneshot::Sender<Result<Vec<CatalogEntry>>>,
    },
    Ddl {
        path: ObjectPath,
        reply: oneshot::Sender<Result<Option<String>>>,
    },
    Dashboard {
        reply: oneshot::Sender<Result<Option<Dashboard>>>,
    },
}

/// How long [`Connection::close`] of a blocking connection waits for its
/// thread to drop the driver connection (a statement still running is
/// cancelled first). Closing an idle file database takes milliseconds;
/// the bound is for a statement that ignores the cancel, or a very large
/// write-ahead log, which is then left for the next open to replay (no
/// data is lost). The same as a plugin host gives a plugin to close.
pub const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// Opens a blocking connection on a new thread with `open`, and returns it as
/// an async [`Connection`]. The thread exits when the returned connection is
/// closed or dropped: [`Connection::close`] waits for it to drop the driver
/// connection, a drop doesn't.
pub async fn spawn_blocking_connection<C, F>(name: &str, open: F) -> Result<Arc<dyn Connection>>
where
    C: BlockingConnection,
    F: FnOnce() -> Result<C> + Send + 'static,
{
    let (cmd_tx, cmd_rx) = std_mpsc::channel::<Command>();
    let (ready_tx, ready_rx) = oneshot::channel::<Result<Option<Canceller>>>();
    let transaction = Arc::new(TransactionFlag::default());
    let told = transaction.clone();
    let busy = Arc::new(AtomicBool::new(false));
    let working = busy.clone();
    let closing = Arc::new(AtomicBool::new(false));
    let shut = closing.clone();
    let (closed_tx, closed_rx) = oneshot::channel::<()>();

    thread::Builder::new()
        .name(format!("tablecli-{name}"))
        .spawn(move || {
            let mut conn = match open() {
                Ok(conn) => {
                    let _ = ready_tx.send(Ok(conn.canceller()));
                    conn
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
            };
            // Ends when every sender (i.e. the BlockingBridge's) is gone:
            // closed or dropped.
            while let Ok(cmd) = cmd_rx.recv() {
                if shut.load(Ordering::SeqCst) {
                    // Queued before `close`: dropped, its caller told
                    // `Error::Closed`.
                    continue;
                }
                working.store(true, Ordering::SeqCst);
                match cmd {
                    Command::Execute { sql, sink, reply } => {
                        let result = conn.execute(&sql, sink);
                        // Before the reply, so it is there when the
                        // statement's caller asks.
                        told.set(conn.transaction_open());
                        let _ = reply.send(result);
                    }
                    Command::Children { path, reply } => {
                        let _ = reply.send(conn.children(&path));
                    }
                    Command::Ddl { path, reply } => {
                        let _ = reply.send(conn.ddl(&path));
                    }
                    Command::Dashboard { reply } => {
                        let _ = reply.send(conn.dashboard());
                    }
                }
                working.store(false, Ordering::SeqCst);
            }
            // Here the driver writes back what it holds; `close` waits.
            drop(conn);
            let _ = closed_tx.send(());
        })
        .map_err(|e| Error::Connect(format!("could not start worker thread: {e}")))?;

    let canceller = ready_rx.await.map_err(|_| Error::Closed)??;
    Ok(Arc::new(BlockingBridge {
        tx: Mutex::new(Some(cmd_tx)),
        closed: Mutex::new(Some(closed_rx)),
        busy,
        closing,
        canceller,
        transaction,
    }))
}

struct BlockingBridge {
    /// `None` once closed: the thread then ends after what it is doing.
    tx: Mutex<Option<std_mpsc::Sender<Command>>>,
    /// Told when the thread has dropped the driver connection; taken by
    /// the first `close`.
    closed: Mutex<Option<oneshot::Receiver<()>>>,
    /// The thread is running a command.
    busy: Arc<AtomicBool>,
    /// Set by `close`: commands still queued are not run.
    closing: Arc<AtomicBool>,
    canceller: Option<Canceller>,
    /// What the connection said after the last statement.
    transaction: Arc<TransactionFlag>,
}

/// Locks a mutex; a poisoned lock (a panicking task) still holds valid data.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl BlockingBridge {
    async fn call<T>(&self, make: impl FnOnce(oneshot::Sender<Result<T>>) -> Command) -> Result<T> {
        let (reply_tx, reply_rx) = oneshot::channel();
        lock(&self.tx)
            .as_ref()
            .ok_or(Error::Closed)?
            .send(make(reply_tx))
            .map_err(|_| Error::Closed)?;
        reply_rx.await.map_err(|_| Error::Closed)?
    }
}

#[async_trait]
impl Connection for BlockingBridge {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary> {
        let sql = sql.to_owned();
        let sink = sink.into_blocking();
        self.call(|reply| Command::Execute { sql, sink, reply })
            .await
    }

    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let path = parent.clone();
        self.call(|reply| Command::Children { path, reply }).await
    }

    async fn ddl(&self, path: &ObjectPath) -> Result<Option<String>> {
        let path = path.clone();
        self.call(|reply| Command::Ddl { path, reply }).await
    }

    fn transaction_open(&self) -> Option<bool> {
        self.transaction.get()
    }

    async fn dashboard(&self) -> Result<Option<Dashboard>> {
        self.call(|reply| Command::Dashboard { reply }).await
    }

    fn canceller(&self) -> Option<Canceller> {
        self.canceller.clone()
    }

    /// Ends the thread and waits, up to [`CLOSE_TIMEOUT`], until it has
    /// dropped the driver connection. A statement still running is
    /// cancelled first; commands queued behind it are answered with
    /// [`Error::Closed`]. Closing again, or using the connection after,
    /// gives [`Error::Closed`] or nothing to do.
    async fn close(&self) -> Result<()> {
        let Some(closed) = lock(&self.closed).take() else {
            return Ok(());
        };
        self.closing.store(true, Ordering::SeqCst);
        drop(lock(&self.tx).take());
        if self.busy.load(Ordering::SeqCst)
            && let Some(c) = &self.canceller
        {
            let _ = c.cancel().await;
        }
        match tokio::time::timeout(CLOSE_TIMEOUT, closed).await {
            // Received, or the thread ended without saying (it panicked).
            Ok(_) => Ok(()),
            Err(_) => Err(Error::Query(format!(
                "the connection did not close within {}s",
                CLOSE_TIMEOUT.as_secs()
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use crate::catalog::ObjectKind;
    use crate::sink::ResultEvent;
    use crate::value::{Column, Value};

    /// Deliberately `!Send` (Rc) to prove the connection never leaves its thread.
    struct Fake {
        calls: Rc<Cell<u32>>,
    }

    impl BlockingConnection for Fake {
        fn execute(&mut self, sql: &str, mut sink: BlockingRowSink) -> Result<ExecSummary> {
            self.calls.set(self.calls.get() + 1);
            if sql == "fail" {
                return Err(Error::query("boom"));
            }
            sink.set_columns(vec![Column::new("n", "int")]);
            for i in 0..1000 {
                if sink.push(vec![Value::Int(i)]).is_break() {
                    break;
                }
            }
            Ok(sink.finish(None))
        }

        fn children(&mut self, _parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
            Ok(vec![CatalogEntry::leaf(
                ObjectKind::Table,
                format!("t{}", self.calls.get()),
            )])
        }
    }

    #[tokio::test]
    async fn runs_commands_on_worker_thread() {
        let conn = spawn_blocking_connection("test", || {
            Ok(Fake {
                calls: Rc::new(Cell::new(0)),
            })
        })
        .await
        .expect("open");

        let (sink, mut rx) = RowSink::channel(Some(10));
        let collector = tokio::spawn(async move {
            let mut rows = 0;
            while let Some(ev) = rx.recv().await {
                if let ResultEvent::Rows(r) = ev {
                    rows += r.len();
                }
            }
            rows
        });
        let summary = conn.execute("select", sink).await.expect("execute");
        assert!(summary.truncated);
        assert_eq!(collector.await.expect("collector"), 10);

        let err = conn
            .execute("fail", RowSink::channel(None).0)
            .await
            .expect_err("fails");
        assert_eq!(err.to_string(), "boom");

        let children = conn.children(&ObjectPath::root()).await.expect("children");
        assert_eq!(children[0].name, "t2", "state persists across calls");
        assert!(conn.ddl(&ObjectPath::root()).await.expect("ddl").is_none());
        assert!(conn.dashboard().await.expect("dashboard").is_none());
    }

    /// Says a transaction is open after `begin` until `end`, failed or not.
    struct Tracked {
        open: bool,
    }

    impl BlockingConnection for Tracked {
        fn execute(&mut self, sql: &str, sink: BlockingRowSink) -> Result<ExecSummary> {
            match sql {
                "begin" => self.open = true,
                "end" => {
                    self.open = false;
                    return Err(Error::query("ended, and failed"));
                }
                _ => {}
            }
            Ok(sink.finish(None))
        }

        fn children(&mut self, _parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
            Ok(Vec::new())
        }

        fn transaction_open(&self) -> Option<bool> {
            Some(self.open)
        }

        /// A page saying whether a transaction is open: answered on the
        /// worker thread, with the connection's state.
        fn dashboard(&mut self) -> Result<Option<Dashboard>> {
            let open = if self.open { "open" } else { "closed" };
            Ok(Some(Dashboard {
                pages: vec![crate::dashboard::Page::note("T", "T", "t", open)],
            }))
        }
    }

    /// A blocking connection's dashboard reaches the async side.
    #[tokio::test]
    async fn the_dashboard_is_asked_on_the_worker_thread() {
        let conn = spawn_blocking_connection("test", || Ok(Tracked { open: false }))
            .await
            .expect("open");
        conn.execute("begin", RowSink::channel(None).0)
            .await
            .expect("begin");
        let d = conn.dashboard().await.expect("asked").expect("a dashboard");
        assert_eq!(
            d.pages[0].content,
            crate::dashboard::Content::Note("open".into())
        );
    }

    /// What the connection says after a statement is there as soon as the
    /// statement returns; unknown before the first and by default.
    #[tokio::test]
    async fn the_transaction_state_follows_each_statement() {
        let conn = spawn_blocking_connection("test", || Ok(Tracked { open: false }))
            .await
            .expect("open");
        assert_eq!(conn.transaction_open(), None);
        conn.execute("begin", RowSink::channel(None).0)
            .await
            .expect("begin");
        assert_eq!(conn.transaction_open(), Some(true));
        conn.execute("select", RowSink::channel(None).0)
            .await
            .expect("select");
        assert_eq!(conn.transaction_open(), Some(true));
        conn.execute("end", RowSink::channel(None).0)
            .await
            .expect_err("fails");
        assert_eq!(conn.transaction_open(), Some(false));

        let fake = spawn_blocking_connection("test", || {
            Ok(Fake {
                calls: Rc::new(Cell::new(0)),
            })
        })
        .await
        .expect("open");
        fake.execute("select", RowSink::channel(Some(1)).0)
            .await
            .expect("select");
        assert_eq!(fake.transaction_open(), None, "doesn't say");
    }

    /// Says when it was dropped, a little after being asked to (as a
    /// database writing its log back would).
    struct Closes {
        dropped: Arc<AtomicBool>,
        /// Set by its canceller; a statement `wait` runs until it is.
        stop: Arc<AtomicBool>,
    }

    impl Drop for Closes {
        fn drop(&mut self) {
            thread::sleep(Duration::from_millis(100));
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    impl BlockingConnection for Closes {
        fn execute(&mut self, sql: &str, sink: BlockingRowSink) -> Result<ExecSummary> {
            if sql == "wait" {
                while !self.stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(5));
                }
                return Err(Error::Cancelled);
            }
            Ok(sink.finish(None))
        }

        fn children(&mut self, _parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
            Ok(Vec::new())
        }

        fn canceller(&self) -> Option<Canceller> {
            let stop = self.stop.clone();
            Some(Canceller::from_fn(move || {
                stop.store(true, Ordering::SeqCst)
            }))
        }
    }

    async fn closes() -> (Arc<dyn Connection>, Arc<AtomicBool>) {
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = dropped.clone();
        let conn = spawn_blocking_connection("test", move || {
            Ok(Closes {
                dropped: flag,
                stop: Arc::new(AtomicBool::new(false)),
            })
        })
        .await
        .expect("open");
        (conn, dropped)
    }

    /// `close` returns once the thread has dropped the driver connection;
    /// after it, the connection answers `Closed` instead of panicking or
    /// hanging, and closing again is nothing to do.
    #[tokio::test]
    async fn close_drops_the_connection_and_waits() {
        let (conn, dropped) = closes().await;
        conn.execute("select", RowSink::channel(None).0)
            .await
            .expect("runs");
        conn.close().await.expect("closes");
        assert!(
            dropped.load(Ordering::SeqCst),
            "dropped before close returned"
        );

        let err = conn
            .execute("select", RowSink::channel(None).0)
            .await
            .expect_err("closed");
        assert!(matches!(err, Error::Closed), "{err:?}");
        let err = conn
            .children(&ObjectPath::root())
            .await
            .expect_err("closed");
        assert!(matches!(err, Error::Closed), "{err:?}");
        conn.close().await.expect("closing again");
    }

    /// A statement still running when the connection is closed is
    /// cancelled, so closing doesn't wait for it to end by itself.
    #[tokio::test]
    async fn close_cancels_a_running_statement() {
        let (conn, dropped) = closes().await;
        let running = {
            let conn = conn.clone();
            tokio::spawn(async move { conn.execute("wait", RowSink::channel(None).0).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = std::time::Instant::now();
        conn.close().await.expect("closes");
        assert!(started.elapsed() < CLOSE_TIMEOUT, "{:?}", started.elapsed());
        assert!(dropped.load(Ordering::SeqCst));
        let err = running.await.expect("joined").expect_err("cancelled");
        assert!(matches!(err, Error::Cancelled), "{err:?}");
    }

    /// Dropped without `close`, the thread still ends and drops it.
    #[tokio::test]
    async fn a_drop_without_close_ends_the_thread() {
        let (conn, dropped) = closes().await;
        drop(conn);
        for _ in 0..200 {
            if dropped.load(Ordering::SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the connection was not dropped");
    }

    #[tokio::test]
    async fn open_errors_propagate() {
        let res =
            spawn_blocking_connection::<Fake, _>("test", || Err(Error::connect("nope"))).await;
        assert_eq!(
            res.err().map(|e| e.to_string()).as_deref(),
            Some("connection failed: nope")
        );
    }
}
