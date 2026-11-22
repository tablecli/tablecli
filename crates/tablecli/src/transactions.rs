//! Transactions: Auto (each statement commits, the default) or Manual mode
//! per connection. In Manual mode a run first opens a transaction if none
//! is open; it stays open until `:commit` or `:rollback`. `BEGIN`, `COMMIT`
//! and `ROLLBACK` typed by hand are tracked too, so the indicator is right
//! in both modes.

use tablecli_core::transaction_effect;

use crate::app::{App, Outcome};
use crate::ui::catalog::SessionId;

/// Transaction state of one connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct TxState {
    /// Manual mode: statements run inside a transaction tablecli opens.
    pub(crate) manual: bool,
    /// A transaction is open on the connection.
    pub(crate) open: bool,
}

/// Whether `sql` is, or holds, a statement of the user's that may end a
/// transaction: a `COMMIT` or `ROLLBACK` anywhere in it (a SQL Server
/// batch, `ROLLBACK TRANSACTION name` that the words alone don't tell from
/// a savepoint's), or one that starts with `END`, `ABORT`, `RELEASE` or
/// MySQL's `XA`. When the server ends a transaction after one, the user
/// did, and nothing more is said.
fn may_end_transaction(sql: &str, dialect: tablecli_core::Dialect) -> bool {
    use tablecli_core::TokenKind;
    let words: Vec<String> = tablecli_core::tokenize(sql, dialect)
        .into_iter()
        .filter(|t| matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier))
        .filter_map(|t| sql.get(t.range).map(str::to_ascii_lowercase))
        .collect();
    words
        .first()
        .is_some_and(|w| matches!(w.as_str(), "end" | "abort" | "release" | "xa"))
        || words
            .iter()
            .any(|w| matches!(w.as_str(), "commit" | "rollback"))
}

impl App {
    pub(crate) fn tx_state(&self, id: SessionId) -> TxState {
        self.transactions.get(&id).copied().unwrap_or_default()
    }

    pub(crate) fn supports_transactions(&self, id: SessionId) -> bool {
        self.sessions
            .get(id)
            .is_some_and(|s| s.adapter.info().capabilities.transactions)
    }

    /// Whether a run on `id` of `statements` should open a transaction first.
    pub(crate) fn needs_begin(&self, id: SessionId, statements: &[String]) -> bool {
        let tx = self.tx_state(id);
        tx.manual
            && !tx.open
            && self.supports_transactions(id)
            && statements
                .first()
                .is_none_or(|s| transaction_effect(s).is_none())
    }

    /// Records the effect of a finished statement on `id`. `server` is
    /// what the connection said right after it (`None`: it can't tell):
    /// believed over the statement's words, which decide otherwise (one
    /// that ran opens or ends a transaction by what it is). One that found
    /// the session lost with a transaction open leaves none open.
    ///
    /// A transaction that ended without a statement of the user's that
    /// ends one (DDL in MySQL, a cancel in SQLite, an error with
    /// `XACT_ABORT` in SQL Server) is to be said in the status line:
    /// returns the words for it.
    pub(crate) fn track_transaction(
        &mut self,
        id: SessionId,
        sql: &str,
        result: &Result<tablecli_core::ExecSummary, tablecli_core::Error>,
        server: Option<bool>,
    ) -> Option<String> {
        let said = transaction_effect(sql);
        let open = match result {
            Err(tablecli_core::Error::TransactionLost(_)) => {
                // Says so itself.
                self.transactions.entry(id).or_default().open = false;
                return None;
            }
            Ok(_) => server.or(said),
            Err(_) => server,
        };
        let open = open?;
        let dialect = self
            .sessions
            .get(id)
            .map_or(tablecli_core::Dialect::Ansi, |s| s.adapter.info().dialect);
        let tx = self.transactions.entry(id).or_default();
        let ended = tx.open && !open && !may_end_transaction(sql, dialect);
        tx.open = open;
        if !ended {
            return None;
        }
        let manual = tx.manual;
        let name = self
            .sessions
            .get(id)
            .map_or("The server", |s| s.adapter.info().name);
        Some(format!(
            "The transaction is no longer open: {name} ended it without a COMMIT or \
             ROLLBACK (DDL commits it; a cancel or an error can roll it back). {}",
            if manual {
                "The next run opens a new one"
            } else {
                "Statements commit on their own again"
            }
        ))
    }

    pub(crate) fn transaction_begun(&mut self, id: SessionId) {
        self.transactions.entry(id).or_default().open = true;
    }

    /// `M`: switches the active connection between Auto and Manual commit.
    pub(crate) fn toggle_transaction_mode(&mut self) {
        let Some(id) = self.active else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        if !self.supports_transactions(id) {
            let name = self.sessions[id].adapter.info().name;
            self.status = Some(Outcome::Error(format!(
                "{name} connections have no transactions in tablecli"
            )));
            return;
        }
        let tx = self.transactions.entry(id).or_default();
        if tx.open {
            self.status = Some(Outcome::Error(
                "A transaction is open: :commit or :rollback first".into(),
            ));
            return;
        }
        tx.manual = !tx.manual;
        self.status = Some(Outcome::Info(
            if tx.manual {
                "Manual commit: changes stay in a transaction until :commit (or :rollback)"
            } else {
                "Auto-commit: each statement commits on its own"
            }
            .into(),
        ));
    }

    /// `:commit` / `:rollback`: ends the open transaction of the active
    /// connection, as an ordinary statement (so it shows in history).
    pub(crate) fn end_transaction(&mut self, commit: bool) {
        let open = self.active.is_some_and(|id| self.tx_state(id).open);
        if !open {
            self.status = Some(Outcome::Info("No open transaction".into()));
            return;
        }
        self.run(vec![if commit { "COMMIT" } else { "ROLLBACK" }.into()]);
    }

    /// Labels of connections with an open transaction (for the quit prompt).
    pub(crate) fn open_transactions(&self) -> Vec<String> {
        let mut labels: Vec<String> = self
            .transactions
            .iter()
            .filter(|(id, tx)| tx.open && self.sessions.get(**id).is_some_and(|s| s.conn.is_some()))
            .map(|(id, _)| self.sessions[*id].label.clone())
            .collect();
        labels.sort();
        labels
    }

    /// The quit confirmation, warning about open transactions.
    pub(crate) fn quit_message(&self) -> String {
        let mut message = String::from("Quit tablecli?");
        let open = self.open_transactions();
        if !open.is_empty() {
            message.push_str(&format!(
                "\nUncommitted changes on {} will be rolled back.",
                open.join(", ")
            ));
        }
        let unapplied: usize = self.tabs.iter().map(crate::tabs::Tab::unapplied).sum();
        if unapplied > 0 {
            message.push_str(&format!(
                "\n{} in the grid not applied will be lost.",
                crate::tabs::changes(unapplied)
            ));
        }
        message
    }
}

#[cfg(test)]
mod tests {
    /// Manual mode on a real SQLite file: changes stay invisible to another
    /// connection until `:commit`, and `:rollback` discards them.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn manual_mode_commits_and_rolls_back() {
        use crate::app::{App, Msg};
        use std::time::Duration;
        use tablecli_core::{ConnectConfig, RowSink};

        let dir = std::env::temp_dir().join(format!(
            "tablecli-tx-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("tx.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("target");
        let other = {
            let mut values = parsed.values.clone();
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            let conn = adapter.connect(config).await.expect("connect");
            let (sink, _rx) = RowSink::channel(None);
            conn.execute("create table t(n integer)", sink)
                .await
                .expect("setup");
            conn
        };
        // Rows of `t` as another connection sees them.
        let count = async || {
            let (sink, mut rx) = RowSink::channel(None);
            other
                .execute("select count(*) from t", sink)
                .await
                .expect("count");
            let mut n = String::new();
            while let Some(ev) = rx.recv().await {
                if let tablecli_core::ResultEvent::Rows(rows) = ev {
                    n = rows[0].to_vec()[0].to_string();
                }
            }
            n
        };

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        async fn pump(app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>) {
            while let Ok(Some(msg)) =
                tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
            {
                app.on_msg(msg);
            }
        }
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        pump(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let id = app.active.expect("active");

        app.toggle_transaction_mode();
        assert!(app.tx_state(id).manual);
        app.run(vec!["insert into t values (1)".into()]);
        pump(&mut app, &mut rx).await;
        assert!(app.tx_state(id).open, "{:?}", app.status);
        assert_eq!(count().await, "0", "not visible before the commit");
        assert!(app.quit_message().contains("rolled back"));
        // Can't leave Manual mode with a transaction open.
        app.toggle_transaction_mode();
        assert!(app.tx_state(id).manual);

        app.end_transaction(false);
        pump(&mut app, &mut rx).await;
        assert!(!app.tx_state(id).open);
        assert_eq!(count().await, "0", "rolled back");

        app.run(vec!["insert into t values (2)".into()]);
        pump(&mut app, &mut rx).await;
        app.end_transaction(true);
        pump(&mut app, &mut rx).await;
        assert!(!app.tx_state(id).open);
        assert_eq!(count().await, "1", "committed");
        assert_eq!(app.quit_message(), "Quit tablecli?");

        // Auto mode tracks a BEGIN typed by hand.
        app.toggle_transaction_mode();
        app.run(vec!["begin".into()]);
        pump(&mut app, &mut rx).await;
        assert!(app.tx_state(id).open);
        app.run(vec!["commit".into()]);
        pump(&mut app, &mut rx).await;
        assert!(!app.tx_state(id).open);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Postgres session ended by the server inside a Manual-mode
    /// transaction: the next run fails saying so, the open mark is reset,
    /// and the run after opens a new transaction on the new session.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn a_lost_session_ends_the_open_transaction() {
        use crate::app::{App, Msg};
        use std::time::Duration;
        use tablecli_core::{ResultEvent, RowSink, Value};

        let Some((db, other)) = crate::testdb::postgres().await else {
            return;
        };
        let rows = async |sql: &str| {
            let (sink, mut rx) = RowSink::channel(None);
            other.execute(sql, sink).await.expect(sql);
            let mut out = Vec::new();
            while let Some(ev) = rx.recv().await {
                if let ResultEvent::Rows(rows) = ev {
                    out.extend(rows.into_iter().map(Vec::from));
                }
            }
            out
        };
        let table = format!("tablecli_lost_tx_{}", std::process::id());
        rows(&format!("DROP TABLE IF EXISTS {table}")).await;
        rows(&format!("CREATE TABLE {table} (n int)")).await;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        async fn pump(app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>) {
            while let Ok(Some(msg)) =
                tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
            {
                app.on_msg(msg);
            }
        }
        let adapter = crate::registry::by_id("postgres").expect("postgres");
        let parsed = adapter.parse_target(&db.url).expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        pump(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let id = app.active.expect("active");

        app.toggle_transaction_mode();
        app.run(vec![
            format!("insert into {table} values (1)"),
            "select pg_backend_pid()".into(),
        ]);
        pump(&mut app, &mut rx).await;
        assert!(app.tx_state(id).open, "{:?}", app.status);
        let pid = rows(
            "select pid from pg_stat_activity where application_name = 'tablecli' \
                        and state like 'idle in transaction%'",
        )
        .await;
        let [row] = pid.as_slice() else {
            panic!("one session in a transaction: {pid:?}");
        };
        let pid = row[0].to_string();
        rows(&format!("select pg_terminate_backend({pid})")).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !rows(&format!("select 1 from pg_stat_activity where pid = {pid}"))
            .await
            .is_empty()
        {
            assert!(std::time::Instant::now() < deadline, "session still there");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;

        app.run(vec![format!("insert into {table} values (2)")]);
        pump(&mut app, &mut rx).await;
        let ti = app.tab;
        let shown = app.tabs[ti].view.message().map(|m| m.text.clone());
        assert!(
            shown
                .as_deref()
                .is_some_and(|m| m.contains("session was lost")),
            "{shown:?} {:?}",
            app.status
        );
        assert!(!app.tx_state(id).open, "the mark is reset");
        assert!(app.open_transactions().is_empty());
        assert!(rows(&format!("select n from {table}")).await.is_empty());

        // The next run opens a new transaction on the new session.
        app.run(vec![format!("insert into {table} values (3)")]);
        pump(&mut app, &mut rx).await;
        assert!(app.tx_state(id).open, "{:?}", app.status);
        app.end_transaction(true);
        pump(&mut app, &mut rx).await;
        assert!(!app.tx_state(id).open);
        assert_eq!(
            rows(&format!("select n from {table}")).await,
            vec![vec![Value::Int(3)]]
        );
        rows(&format!("DROP TABLE {table}")).await;
    }

    /// What counts as the user's own end of a transaction.
    #[test]
    fn statements_that_may_end_a_transaction() {
        use tablecli_core::Dialect;
        for (sql, dialect) in [
            ("COMMIT", Dialect::Postgres),
            ("rollback", Dialect::MySql),
            ("ROLLBACK TRANSACTION t1", Dialect::SqlServer),
            ("insert into t values (1); commit", Dialect::SqlServer),
            (
                "BEGIN TRY COMMIT END TRY BEGIN CATCH ROLLBACK END CATCH",
                Dialect::SqlServer,
            ),
            ("end", Dialect::Postgres),
            ("abort", Dialect::Postgres),
            ("RELEASE SAVEPOINT a", Dialect::Sqlite),
            ("XA COMMIT 'x'", Dialect::MySql),
        ] {
            assert!(super::may_end_transaction(sql, dialect), "{sql}");
        }
        for (sql, dialect) in [
            ("create table t (n int)", Dialect::MySql),
            ("insert into t select 'commit'", Dialect::MySql),
            ("select 1 -- rollback", Dialect::Postgres),
            ("BEGIN SELECT 1 END", Dialect::SqlServer),
            ("insert into \"commit\" values (1)", Dialect::Sqlite),
            ("", Dialect::Ansi),
        ] {
            assert!(!super::may_end_transaction(sql, dialect), "{sql}");
        }
    }

    use crate::app::{App, Msg, Outcome};
    use crate::ui::catalog::SessionId;
    use std::sync::Arc;
    use std::time::Duration;
    use tablecli_core::{Connection, ResultEvent, RowSink, Value};

    /// An `App` connected to `target` through the adapter `adapter`, as a
    /// user would be after opening it.
    struct Harness {
        app: App,
        rx: tokio::sync::mpsc::UnboundedReceiver<Msg>,
        id: SessionId,
    }

    impl Harness {
        async fn open(adapter: &str, target: &str) -> Self {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let app = App::new(
                tx,
                None,
                None,
                Arc::new(tablecli_store::MemoryStore::default()),
            );
            let mut h = Self {
                app,
                rx,
                id: SessionId::default(),
            };
            let adapter = crate::registry::by_id(adapter).expect("adapter built in");
            let parsed = adapter.parse_target(target).expect("target");
            h.app
                .init_connections(Some(crate::connections::StartTarget::Adhoc(
                    adapter, parsed,
                )));
            h.pump().await;
            h.app.dismiss_overlays();
            h.id = h.app.active.expect("active");
            h
        }

        /// Handles messages until none came for a while.
        async fn pump(&mut self) {
            while let Ok(Some(msg)) =
                tokio::time::timeout(Duration::from_millis(300), self.rx.recv()).await
            {
                self.app.on_msg(msg);
            }
        }

        async fn run(&mut self, statements: &[&str]) {
            self.app
                .run(statements.iter().map(|s| (*s).to_owned()).collect());
            self.pump().await;
        }

        fn open_mark(&self) -> bool {
            self.app.tx_state(self.id).open
        }

        /// The status line's text, if it shows an error.
        fn warning(&self) -> Option<&str> {
            match &self.app.status {
                Some(Outcome::Error(e)) => Some(e),
                _ => None,
            }
        }

        /// What the results pane says (an error or "OK").
        fn shown(&self) -> Option<String> {
            self.app.tabs[self.app.tab]
                .view
                .message()
                .map(|m| m.text.clone())
        }
    }

    /// The rows `sql` returns on `conn`.
    async fn rows(conn: &Arc<dyn Connection>, sql: &str) -> Vec<Vec<Value>> {
        let (sink, mut rx) = RowSink::channel(None);
        conn.execute(sql, sink).await.expect(sql);
        let mut out = Vec::new();
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                out.extend(r.into_iter().map(Vec::from));
            }
        }
        out
    }

    /// A statement the server ended the transaction for, with no COMMIT or
    /// ROLLBACK of the user's: the mark is cleared and the status line says
    /// so.
    fn ended_by_server(h: &Harness) {
        assert!(!h.open_mark(), "{:?} {:?}", h.app.status, h.shown());
        let said = h.warning().unwrap_or_default();
        assert!(
            said.contains("no longer open"),
            "{:?} {:?}",
            h.app.status,
            h.shown()
        );
    }

    /// SQLite: a cancelled INSERT inside a transaction rolls the whole
    /// transaction back. The mark follows, the status line says so, and in
    /// Manual mode the next run opens a new transaction.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_a_cancel_that_rolls_back_clears_the_mark() {
        use tablecli_core::ConnectConfig;
        let dir = std::env::temp_dir().join(format!(
            "tablecli-tx-cancel-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("tx.db").display().to_string();
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let other = {
            let mut values = adapter.parse_target(&path).expect("target").values;
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            adapter.connect(config).await.expect("connect")
        };
        rows(&other, "create table t(n integer)").await;
        let mut h = Harness::open("sqlite", &path).await;
        h.app.toggle_transaction_mode();
        h.run(&["insert into t values (1)"]).await;
        assert!(h.open_mark(), "{:?}", h.app.status);

        // Runs for minutes unless cancelled.
        h.app.run(vec![
            "insert into t with recursive c(x) as (select 1 union all select x + 1 from c) \
             select x from c limit 1000000000"
                .into(),
        ]);
        h.pump().await;
        h.app.cancel();
        h.pump().await;
        ended_by_server(&h);
        assert_eq!(
            rows(&other, "select count(*) from t").await,
            vec![vec![Value::Int(0)]]
        );

        // Manual mode: the next run is inside a new transaction.
        h.run(&["insert into t values (2)"]).await;
        assert!(h.open_mark(), "{:?}", h.app.status);
        assert_eq!(
            rows(&other, "select count(*) from t").await,
            vec![vec![Value::Int(0)]],
            "not committed: a transaction was opened"
        );
        h.app.end_transaction(false);
        h.pump().await;
        assert!(!h.open_mark());

        // A COMMIT in the same run as the statements before it: each
        // statement's state is the one right after it, so the INSERT isn't
        // taken for the end of the transaction.
        h.app.status = None;
        h.run(&[
            "insert into t values (3)",
            "insert into t values (4)",
            "commit",
        ])
        .await;
        assert!(!h.open_mark());
        assert!(h.warning().is_none(), "{:?}", h.app.status);
        assert_eq!(
            rows(&other, "select count(*) from t").await,
            vec![vec![Value::Int(2)]]
        );
        // Auto mode: a savepoint outside a transaction opens one, which
        // the words don't say; its release ends it.
        h.app.toggle_transaction_mode();
        h.run(&["savepoint a"]).await;
        assert!(h.open_mark(), "{:?}", h.shown());
        h.run(&["release a"]).await;
        assert!(!h.open_mark());
        assert!(h.warning().is_none(), "{:?}", h.app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// SQLite: a statement that fails and takes the transaction with it (a
    /// trigger raising `ROLLBACK`), after a result set of the same run. The
    /// statement's own error goes to the status line too, and must not
    /// replace the word that the transaction ended.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn the_end_of_a_transaction_is_said_with_the_statements_own_error() {
        use tablecli_core::ConnectConfig;
        let dir = std::env::temp_dir().join(format!(
            "tablecli-tx-said-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("tx.db").display().to_string();
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let other = {
            let mut values = adapter.parse_target(&path).expect("target").values;
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            adapter.connect(config).await.expect("connect")
        };
        rows(&other, "create table t(n integer)").await;
        rows(
            &other,
            "create trigger no_negatives before insert on t when new.n < 0 \
             begin select raise(rollback, 'negative'); end",
        )
        .await;
        let mut h = Harness::open("sqlite", &path).await;
        h.run(&[
            "begin",
            "insert into t values (1)",
            "select n from t",
            "insert into t values (-1)",
        ])
        .await;
        assert!(!h.open_mark(), "{:?}", h.app.status);
        let said = h.warning().unwrap_or_default();
        assert!(said.contains("no longer open"), "{:?}", h.app.status);
        assert!(said.contains("negative"), "{:?}", h.app.status);
        assert_eq!(
            rows(&other, "select count(*) from t").await,
            vec![vec![Value::Int(0)]],
            "the first insert went with the transaction"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MySQL: DDL commits the open transaction. The mark follows, and
    /// `:rollback` then says there is nothing to roll back.
    #[cfg(feature = "mysql")]
    #[tokio::test]
    async fn mysql_ddl_that_commits_clears_the_mark() {
        let Some((db, other)) = crate::testdb::mysql().await else {
            return;
        };
        let schema = format!("tablecli_tx_ddl_{}", std::process::id());
        rows(&other, &format!("DROP DATABASE IF EXISTS {schema}")).await;
        rows(&other, &format!("CREATE DATABASE {schema}")).await;
        rows(&other, &format!("CREATE TABLE {schema}.t (n INT)")).await;
        let mut h = Harness::open("mysql", &db.url).await;
        h.app.toggle_transaction_mode();
        h.run(&[&format!("INSERT INTO {schema}.t VALUES (1)")])
            .await;
        assert!(h.open_mark(), "{:?}", h.app.status);
        h.run(&[&format!("CREATE TABLE {schema}.u (n INT)")]).await;
        ended_by_server(&h);
        assert_eq!(
            rows(&other, &format!("SELECT n FROM {schema}.t")).await,
            vec![vec![Value::Int(1)]],
            "the DDL committed the insert"
        );
        h.app.end_transaction(false);
        assert!(
            matches!(&h.app.status, Some(Outcome::Info(m)) if m == "No open transaction"),
            "{:?}",
            h.app.status
        );

        // Manual mode opens a new transaction for the next run.
        h.run(&[&format!("INSERT INTO {schema}.t VALUES (2)")])
            .await;
        assert!(h.open_mark(), "{:?}", h.app.status);
        h.app.end_transaction(false);
        h.pump().await;
        assert!(!h.open_mark());
        assert_eq!(
            rows(&other, &format!("SELECT n FROM {schema}.t")).await,
            vec![vec![Value::Int(1)]],
            "rolled back"
        );
        rows(&other, &format!("DROP DATABASE {schema}")).await;
    }

    /// SQL Server: `BEGIN TRY` and `BEGIN … END` open no transaction, a
    /// nested `BEGIN TRANSACTION` keeps one open after the first `COMMIT`,
    /// `ROLLBACK TRANSACTION name` with the transaction's name ends it, and
    /// an error with `XACT_ABORT ON` ends it too.
    #[cfg(feature = "sqlserver")]
    #[tokio::test]
    async fn sqlserver_the_mark_follows_the_trancount() {
        let Some((db, other)) = crate::testdb::sqlserver().await else {
            return;
        };
        let t = format!("tempdb.dbo.tablecli_tx_{}", std::process::id());
        rows(&other, &format!("DROP TABLE IF EXISTS {t}")).await;
        rows(&other, &format!("CREATE TABLE {t} (n INT PRIMARY KEY)")).await;
        let mut h = Harness::open("sqlserver", &db.url).await;

        h.run(&["BEGIN TRY SELECT 1 END TRY BEGIN CATCH SELECT 2 END CATCH"])
            .await;
        assert!(!h.open_mark(), "BEGIN TRY: {:?}", h.shown());
        h.run(&["BEGIN SELECT 1 END"]).await;
        assert!(!h.open_mark(), "BEGIN … END: {:?}", h.shown());

        h.run(&["BEGIN TRANSACTION", "BEGIN TRANSACTION", "COMMIT"])
            .await;
        assert!(h.open_mark(), "one of two is still open: {:?}", h.shown());
        h.run(&["COMMIT"]).await;
        assert!(!h.open_mark(), "{:?}", h.shown());

        h.run(&[
            "BEGIN TRANSACTION t1",
            &format!("INSERT INTO {t} VALUES (1)"),
        ])
        .await;
        assert!(h.open_mark(), "{:?}", h.shown());
        h.run(&["ROLLBACK TRANSACTION t1"]).await;
        assert!(
            !h.open_mark(),
            "the transaction's own name: {:?}",
            h.shown()
        );
        assert!(
            h.warning().is_none(),
            "the user ended it: {:?}",
            h.app.status
        );
        h.run(&[
            "BEGIN TRANSACTION",
            "SAVE TRANSACTION sp1",
            &format!("INSERT INTO {t} VALUES (1)"),
        ])
        .await;
        h.run(&["ROLLBACK TRANSACTION sp1"]).await;
        assert!(h.open_mark(), "a savepoint's name: {:?}", h.shown());
        h.run(&["ROLLBACK"]).await;
        assert!(!h.open_mark());

        h.run(&["SET XACT_ABORT ON"]).await;
        h.app.toggle_transaction_mode();
        h.run(&[&format!("INSERT INTO {t} VALUES (1)")]).await;
        assert!(h.open_mark(), "{:?}", h.app.status);
        h.run(&[&format!("INSERT INTO {t} VALUES (1)")]).await;
        ended_by_server(&h);
        assert!(
            rows(&other, &format!("SELECT n FROM {t}")).await.is_empty(),
            "rolled back"
        );
        // Manual mode opens a new transaction for the next run.
        h.run(&[&format!("INSERT INTO {t} VALUES (2)")]).await;
        assert!(h.open_mark(), "{:?}", h.app.status);
        h.app.end_transaction(true);
        h.pump().await;
        assert!(!h.open_mark());
        assert_eq!(
            rows(&other, &format!("SELECT n FROM {t}")).await,
            vec![vec![Value::Int(2)]]
        );
        rows(&other, &format!("DROP TABLE {t}")).await;
    }

    /// MySQL: a session ended by the server inside a Manual-mode
    /// transaction. The next run fails saying so, the mark is cleared, and
    /// the run after opens a new transaction on a new session (26.1).
    #[cfg(feature = "mysql")]
    #[tokio::test]
    async fn mysql_a_lost_session_ends_the_open_transaction() {
        let Some((db, other)) = crate::testdb::mysql().await else {
            return;
        };
        let schema = format!("tablecli_tx_lost_{}", std::process::id());
        rows(&other, &format!("DROP DATABASE IF EXISTS {schema}")).await;
        rows(&other, &format!("CREATE DATABASE {schema}")).await;
        rows(&other, &format!("CREATE TABLE {schema}.t (n INT)")).await;
        // Its own default database tells its sessions from other tests'.
        let url = db.url.replacen("/mysql?", &format!("/{schema}?"), 1);
        assert_ne!(url, db.url, "the test URL names the mysql database");
        let mut h = Harness::open("mysql", &url).await;
        h.app.toggle_transaction_mode();
        h.run(&[&format!("INSERT INTO {schema}.t VALUES (1)")])
            .await;
        assert!(h.open_mark(), "{:?}", h.app.status);
        let ids = rows(
            &other,
            &format!(
                "SELECT trx_mysql_thread_id FROM information_schema.INNODB_TRX \
                 WHERE trx_mysql_thread_id IN \
                 (SELECT ID FROM information_schema.PROCESSLIST WHERE DB = '{schema}')"
            ),
        )
        .await;
        let [row] = ids.as_slice() else {
            panic!("one session in a transaction: {ids:?}");
        };
        rows(&other, &format!("KILL {}", row[0])).await;
        tokio::time::sleep(Duration::from_millis(300)).await;

        h.run(&[&format!("INSERT INTO {schema}.t VALUES (2)")])
            .await;
        let shown = h.shown().unwrap_or_default();
        assert!(shown.contains("session was lost"), "{shown}");
        assert!(!h.open_mark(), "the mark is cleared");
        assert!(h.app.open_transactions().is_empty());
        assert!(
            rows(&other, &format!("SELECT n FROM {schema}.t"))
                .await
                .is_empty(),
            "nothing of the transaction"
        );

        h.run(&[&format!("INSERT INTO {schema}.t VALUES (3)")])
            .await;
        assert!(h.open_mark(), "a new transaction: {:?}", h.shown());
        h.app.end_transaction(true);
        h.pump().await;
        assert!(!h.open_mark());
        assert_eq!(
            rows(&other, &format!("SELECT n FROM {schema}.t")).await,
            vec![vec![Value::Int(3)]]
        );
        rows(&other, &format!("DROP DATABASE {schema}")).await;
    }
}
