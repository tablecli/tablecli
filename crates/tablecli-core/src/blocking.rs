//! Bridge for blocking drivers (ADR 0003).
//!
//! SQLite and DuckDB expose blocking, `!Sync` connections. An adapter for such a
//! driver implements [`BlockingConnection`] with plain synchronous code, and
//! [`spawn_blocking_connection`] runs it on a dedicated OS thread that owns the
//! connection, exposing it as an async [`Connection`]. Commands are processed
//! one at a time, in order.

use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::thread;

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

/// Opens a blocking connection on a new thread with `open`, and returns it as
/// an async [`Connection`]. The thread exits when the returned connection is
/// dropped.
pub async fn spawn_blocking_connection<C, F>(name: &str, open: F) -> Result<Arc<dyn Connection>>
where
    C: BlockingConnection,
    F: FnOnce() -> Result<C> + Send + 'static,
{
    let (cmd_tx, cmd_rx) = std_mpsc::channel::<Command>();
    let (ready_tx, ready_rx) = oneshot::channel::<Result<Option<Canceller>>>();
    let transaction = Arc::new(TransactionFlag::default());
    let told = transaction.clone();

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
            // Ends when every sender (i.e. the BlockingBridge) is dropped.
            while let Ok(cmd) = cmd_rx.recv() {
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
            }
        })
        .map_err(|e| Error::Connect(format!("could not start worker thread: {e}")))?;

    let canceller = ready_rx.await.map_err(|_| Error::Closed)??;
    Ok(Arc::new(BlockingBridge {
        tx: cmd_tx,
        canceller,
        transaction,
    }))
}

struct BlockingBridge {
    tx: std_mpsc::Sender<Command>,
    canceller: Option<Canceller>,
    /// What the connection said after the last statement.
    transaction: Arc<TransactionFlag>,
}

impl BlockingBridge {
    async fn call<T>(&self, make: impl FnOnce(oneshot::Sender<Result<T>>) -> Command) -> Result<T> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx.send(make(reply_tx)).map_err(|_| Error::Closed)?;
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
