//! Transactions: Auto (each statement commits, the default) or Manual mode
//! per connection. In Manual mode a run first opens a transaction if none
//! is open; it stays open until `:commit` or `:rollback`. `BEGIN`, `COMMIT`
//! and `ROLLBACK` typed by hand are tracked too, so the indicator is right
//! in both modes.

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

/// What a statement does to the transaction: opens it (`Some(true)`),
/// ends it (`Some(false)`) or neither.
pub(crate) fn transaction_effect(sql: &str) -> Option<bool> {
    let lower = sql.trim_start().to_ascii_lowercase();
    let mut words = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty());
    let first = words.next()?;
    let second = words.next();
    match first {
        "begin" => Some(true),
        "start" if second == Some("transaction") => Some(true),
        // `ROLLBACK TO SAVEPOINT x` keeps the transaction open.
        "rollback" | "abort" if second == Some("to") => None,
        "commit" | "rollback" | "end" | "abort" => Some(false),
        _ => None,
    }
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

    /// Records the effect of a statement that ran successfully on `id`.
    pub(crate) fn track_transaction(&mut self, id: SessionId, sql: &str) {
        if let Some(open) = transaction_effect(sql) {
            self.transactions.entry(id).or_default().open = open;
        }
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
    use super::transaction_effect;

    #[test]
    fn classifies_transaction_statements() {
        assert_eq!(transaction_effect("BEGIN"), Some(true));
        assert_eq!(
            transaction_effect("  start transaction read only"),
            Some(true)
        );
        assert_eq!(transaction_effect("commit"), Some(false));
        assert_eq!(transaction_effect("ROLLBACK"), Some(false));
        assert_eq!(transaction_effect("rollback to savepoint a"), None);
        assert_eq!(transaction_effect("end"), Some(false));
        assert_eq!(transaction_effect("select 1"), None);
        assert_eq!(transaction_effect("start replica"), None);
    }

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
}
