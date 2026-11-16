//! `:erd` (or `e` in the catalog's actions menu on a database or schema):
//! the foreign keys of the selected database or schema as a Mermaid
//! diagram, opened in a new tab (`:w` saves it) and copied.

use tablecli_core::{ObjectKind, ObjectPath};

use crate::app::{App, Msg, Outcome};
use crate::ui::catalog::SessionId;

impl App {
    /// Draws the database or schema around the catalog's selection.
    pub(crate) fn open_diagram(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            self.status = Some(Outcome::Error(
                "Select a database, schema or table in the catalog first".into(),
            ));
            return;
        };
        let Some(parent) = diagram_parent(&sel.path, sel.kind) else {
            self.status = Some(Outcome::Error(
                "Select a database, schema or table in the catalog first".into(),
            ));
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        let Some(conn) = session.conn.clone() else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let dialect = session.adapter.info().dialect;
        let title = parent
            .last()
            .map_or_else(|| session.label.clone(), |s| s.name.clone());
        self.status = Some(Outcome::Info(format!("Reading the tables of {title}…")));
        let tx = self.tx.clone();
        let id = sel.session;
        tokio::spawn(async move {
            let result = tablecli_core::erd::diagram(conn.as_ref(), dialect, &parent)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Diagram {
                session: id,
                title,
                result,
            });
        });
    }

    pub(crate) fn on_diagram(
        &mut self,
        session: SessionId,
        title: String,
        result: Result<tablecli_core::erd::Diagram, String>,
    ) {
        let diagram = match result {
            Ok(d) => d,
            Err(e) => {
                self.status = Some(Outcome::Error(format!("Diagram: {e}")));
                return;
            }
        };
        let skipped = diagram.skipped;
        let text = diagram.mermaid();
        if diagram.tables.is_empty() {
            self.status = Some(Outcome::Info(format!("No tables in {title}")));
            return;
        }
        self.active = Some(session);
        self.new_tab(Some(format!("{title} diagram")));
        self.tabs[self.tab].editor.set_text(&text);
        self.copy(&text, "the Mermaid diagram");
        if skipped > 0 {
            self.status = Some(Outcome::Info(format!(
                "Diagram of the first {} tables ({skipped} more left out); copied",
                tablecli_core::erd::MAX_TABLES
            )));
        }
    }
}

/// What to draw for a selection: a database or schema itself, the parent
/// of a table or folder.
fn diagram_parent(path: &ObjectPath, kind: Option<ObjectKind>) -> Option<ObjectPath> {
    match kind {
        // The connection itself, a database or a schema: as is.
        None | Some(ObjectKind::Database | ObjectKind::Schema) => Some(path.clone()),
        _ => {
            // Up to the nearest schema or database.
            let segments = path.segments();
            let i = segments
                .iter()
                .rposition(|s| matches!(s.kind, ObjectKind::Schema | ObjectKind::Database))?;
            let mut out = ObjectPath::root();
            for s in &segments[..=i] {
                out = out.child(s.kind, &s.name);
            }
            Some(out)
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use std::time::Duration;

    use crate::app::{App, Msg};

    /// `:erd` on a SQLite file: a new tab with both tables and the key.
    #[tokio::test]
    async fn diagram_of_a_database() {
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
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        pump(&mut app, &mut rx).await;
        app.dismiss_overlays();
        app.run(vec![
            "create table customers(id integer primary key, name text)".into(),
            "create table orders(id integer primary key, customer integer not null references customers(id))".into(),
        ]);
        pump(&mut app, &mut rx).await;
        // Select the connection in the catalog, then :erd.
        app.catalog.first();
        app.run_command(":erd");
        pump(&mut app, &mut rx).await;
        let text = app.tabs[app.tab].editor.text();
        assert!(text.starts_with("erDiagram"), "{text}\n{:?}", app.status);
        assert!(text.contains("    customers {"), "{text}");
        assert!(text.contains("INTEGER customer FK"), "{text}");
        assert!(
            text.contains("customers ||--o{ orders : \"customer\""),
            "{text}"
        );
    }
}
