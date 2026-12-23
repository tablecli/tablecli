//! A table's structure as a readable page (`I` in the catalog, or the
//! actions menu): columns with types and keys, indexes, foreign keys.
//! Loaded with `tablecli_core::table_info` and cached per connection and
//! table for following foreign keys and editing rows.

mod collection;

use std::fmt::Write as _;

use tablecli_core::{ObjectPath, TableInfo};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Msg, Outcome, Overlay};
use crate::ui::catalog::SessionId;

/// What to do once a structure has loaded.
#[derive(Debug, Clone)]
pub(crate) enum StructureThen {
    /// Show it.
    Show { title: String },
    /// Only keep it (the results grid marks keys and follows them).
    Cache,
}

/// The table a tab's results were read from (a preview, an opened table,
/// a followed key), valid while the result is `sql` run on `session`.
#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub(crate) session: SessionId,
    pub(crate) path: ObjectPath,
    pub(crate) sql: String,
    /// Set when the tab browses the table on the server (`browse.rs`).
    pub(crate) browse: Option<crate::browse::Browse>,
}

impl Source {
    /// Whether `r` holds this table's rows: its SQL, run on its
    /// connection. The same text run on another connection (the catalog
    /// moved to staging) is another table's rows, not to be edited,
    /// followed or remembered as this one's.
    pub(crate) fn shows(&self, r: &crate::ui::results::Results) -> bool {
        r.session == Some(self.session) && r.sql.trim() == self.sql
    }
}

impl App {
    /// The cached structure of `path` on `session`.
    pub(crate) fn structure(&self, session: SessionId, path: &ObjectPath) -> Option<&TableInfo> {
        self.structures.get(&(session, path.clone()))
    }

    /// Remembers that the current tab is about to show rows of `path`
    /// read with `sql`, and loads the table's structure if needed.
    pub(crate) fn set_source(&mut self, session: SessionId, path: ObjectPath, sql: &str) {
        self.tabs[self.tab].source = Some(self.source_for(session, path, sql));
    }

    /// The source of rows of `path` read with `sql`, loading the table's
    /// structure if needed.
    pub(crate) fn source_for(&mut self, session: SessionId, path: ObjectPath, sql: &str) -> Source {
        if self.structure(session, &path).is_none() {
            self.load_structure(session, path.clone(), StructureThen::Cache);
        }
        Source {
            session,
            path,
            sql: sql.trim().to_owned(),
            browse: None,
        }
    }

    /// The table the shown result came from, if it still matches.
    pub(crate) fn result_source(&self) -> Option<&Source> {
        let tab = &self.tabs[self.tab];
        tab.source.as_ref().filter(|s| s.shows(tab.results()))
    }

    /// Why the shown result isn't its table's rows although its SQL is the
    /// table's: it ran on another connection.
    pub(crate) fn source_elsewhere(&self) -> Option<String> {
        let tab = &self.tabs[self.tab];
        let src = tab.source.as_ref()?;
        let shown = tab.results();
        let ran_on = shown.session.filter(|&s| s != src.session)?;
        if shown.sql.trim() != src.sql {
            return None;
        }
        let label = |id: SessionId| {
            self.sessions
                .get(id)
                .map_or_else(String::new, |s| s.label.clone())
        };
        Some(format!(
            "These rows are from \"{}\", not \"{}\" where the table was opened: \
             open the table on \"{}\" to edit them",
            label(ran_on),
            label(src.session),
            label(ran_on)
        ))
    }

    /// Header marks for the shown result: `PK` and `→ table` per column.
    pub(crate) fn column_marks(&self) -> Vec<Option<String>> {
        let Some(src) = self.result_source() else {
            return Vec::new();
        };
        let Some(info) = self.structure(src.session, &src.path) else {
            return Vec::new();
        };
        let pk = info.primary_key();
        // A field that leads an index (MongoDB): a filter or a sort on it
        // is answered from the index.
        let indexed = self
            .sessions
            .get(src.session)
            .is_some_and(|s| s.adapter.info().dialect.browser().marks_index_fields());
        let leads_index = |name: &str| {
            indexed
                && info
                    .indexes
                    .iter()
                    .any(|i| i.columns.first().is_some_and(|c| c == name))
        };
        self.tabs[self.tab]
            .results()
            .columns()
            .iter()
            .map(|c| {
                let label = crate::ui::results::type_label(&c.type_name);
                if let Some(fk) = info.foreign_key_of(&c.name) {
                    Some(key_mark(fk))
                } else if pk.contains(&c.name.as_str()) {
                    Some(format!("PK {label}"))
                } else if leads_index(&c.name) {
                    Some(format!("IX {label}"))
                } else {
                    None
                }
            })
            .collect()
    }

    /// `o` in results: opens the row the selected foreign key points to, in
    /// a new tab.
    pub(crate) fn follow_foreign_key(&mut self) {
        let Some(src) = self.result_source().cloned() else {
            self.status = Some(Outcome::Error(
                "Follow keys from a table's rows (preview or open a table first)".into(),
            ));
            return;
        };
        let Some(info) = self.structure(src.session, &src.path) else {
            self.status = Some(Outcome::Info("Loading the table's keys…".into()));
            self.load_structure(src.session, src.path, StructureThen::Cache);
            return;
        };
        let results = self.tabs[self.tab].results();
        let Some(column) = results.selected_column().map(|c| c.name.clone()) else {
            return;
        };
        let Some(fk) = info.foreign_key_of(&column).cloned() else {
            self.status = Some(Outcome::Error(format!("{column} isn't a foreign key")));
            return;
        };
        let Some(row) = results.selected_row() else {
            return;
        };
        // Every column of the key, by name, from the selected row.
        let mut values = Vec::new();
        for (col, ref_col) in fk.columns.iter().zip(&fk.ref_columns) {
            let Some(i) = results.columns().iter().position(|c| c.name == *col) else {
                self.status = Some(Outcome::Error(format!("{col} isn't in the result")));
                return;
            };
            let value = row.get(i).cloned().unwrap_or(tablecli_core::Value::Null);
            if value.is_null() {
                self.status = Some(Outcome::Info(format!("{col} is NULL: no row to open")));
                return;
            }
            values.push((ref_col.clone(), value));
        }
        if values.is_empty() {
            return;
        }
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let target = sibling_path(&src.path, fk.ref_schema.as_deref(), &fk.ref_table);
        let Some(name) = dialect.qualified_name(&target) else {
            return;
        };
        let condition = match values
            .iter()
            .map(|(c, v)| {
                tablecli_core::sql_literal(dialect, v)
                    .map(|lit| format!("{} = {lit}", dialect.quote_ident(c)))
            })
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(parts) => parts.join(" AND "),
            Err(e) => {
                self.status = Some(Outcome::Error(format!("Row not opened: {e}")));
                return;
            }
        };
        let sql = format!("SELECT * FROM {name} WHERE {condition}");
        self.active = Some(src.session);
        self.new_tab(Some(fk.ref_table.clone()));
        self.tabs[self.tab].editor.set_text(&format!("{sql};"));
        self.set_source(src.session, target, &sql);
        self.run(vec![sql]);
        self.set_focus(crate::app::Focus::Results);
    }

    /// Loads the structure of `path` on `session` in the background.
    pub(crate) fn load_structure(
        &mut self,
        session: SessionId,
        path: ObjectPath,
        then: StructureThen,
    ) {
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        let Some(conn) = s.conn.clone() else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let dialect = s.adapter.info().dialect;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = tablecli_core::table_info(conn.as_ref(), dialect, &path)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Structure {
                session,
                path,
                result,
                then,
            });
        });
    }

    pub(crate) fn on_structure(
        &mut self,
        session: SessionId,
        path: ObjectPath,
        result: Result<Option<TableInfo>, String>,
        then: StructureThen,
    ) {
        match (result, then) {
            (Ok(Some(info)), StructureThen::Show { title }) => {
                let kind = path.relation().map(|r| r.kind);
                // A data file's facts are about the file.
                let heading = if kind == Some(tablecli_core::ObjectKind::File) {
                    "File"
                } else {
                    "Properties"
                };
                let mut text = structure_text_with(&info, heading);
                // Where to see the same as boxes and lines: the tables it
                // references and those referencing it, where tables have
                // foreign keys.
                let table = kind == Some(tablecli_core::ObjectKind::Table);
                let draws = self.sessions.get(session).is_some_and(|s| {
                    let info = s.adapter.info();
                    crate::erd::draws(info) && info.dialect.has_foreign_keys()
                });
                if table && draws {
                    text.push_str(
                        "\n\nDiagram: a in the catalog (or Diagram around this table in its \
                         actions menu, m) draws this table with the tables it references and \
                         those referencing it.",
                    );
                }
                self.overlay = Some(Overlay::Cell {
                    title: format!("{title} — structure"),
                    text,
                    scroll: 0,
                    kind: crate::app::CellKind::Text,
                    tree: None,
                });
                self.structures.insert((session, path), info);
            }
            (Ok(None), StructureThen::Show { title }) => {
                self.status = Some(Outcome::Error(format!(
                    "No structure available for {title}"
                )));
            }
            (Ok(Some(info)), StructureThen::Cache) => {
                self.structures.insert((session, path), info);
            }
            (Err(e), StructureThen::Show { .. }) => self.status = Some(Outcome::Error(e)),
            // Background loads fail quietly: the grid just can't follow keys.
            (_, StructureThen::Cache) => {}
        }
    }

    /// `I` / the actions menu: the selected table's structure.
    pub(crate) fn show_selected_structure(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        if !sel.kind.is_some_and(tablecli_core::ObjectKind::is_relation) {
            self.status = Some(Outcome::Error("Select a table or view".into()));
            return;
        }
        self.load_structure(
            sel.session,
            sel.path,
            StructureThen::Show { title: sel.name },
        );
    }
}

/// A key column's mark in the header: `→ customers`, or `→ crm.customers`
/// when the key goes to another schema (database, on MySQL) than the
/// table's own, where a `customers` may sit beside the table too.
fn key_mark(fk: &tablecli_core::ForeignKey) -> String {
    match &fk.ref_schema {
        Some(schema) => format!("→ {schema}.{}", fk.ref_table),
        None => format!("→ {}", fk.ref_table),
    }
}

/// The schema of the table at `path` as catalog queries name it: its
/// schema, or on MySQL (whose databases are its schemas) its database.
/// The segment [`sibling_path`] replaces.
pub(crate) fn own_schema(path: &ObjectPath) -> Option<&str> {
    use tablecli_core::ObjectKind;
    path.find(ObjectKind::Schema)
        .or_else(|| path.find(ObjectKind::Database))
}

/// The path of table `table` (in `schema` when it differs) next to the
/// table at `from`: same connection and database, the schema replaced.
pub(crate) fn sibling_path(from: &ObjectPath, schema: Option<&str>, table: &str) -> ObjectPath {
    use tablecli_core::ObjectKind;
    let mut out = ObjectPath::root();
    for seg in from.segments() {
        if seg.kind.is_relation() {
            break;
        }
        let name = match (seg.kind, schema) {
            // MySQL calls its databases schemas; Postgres and DuckDB name the
            // schema. Either way the key's schema replaces the nearest one.
            (ObjectKind::Schema, Some(s)) => s.to_owned(),
            (ObjectKind::Database, Some(s)) if from.find(ObjectKind::Schema).is_none() => {
                s.to_owned()
            }
            _ => seg.name.clone(),
        };
        out = out.child(seg.kind, name);
    }
    out.child(ObjectKind::Table, table)
}

fn pad(text: &str, width: usize) -> String {
    let w = text.width();
    format!("{text}{}", " ".repeat(width.saturating_sub(w)))
}

/// The structure as text for the viewer, its facts under "Properties".
#[cfg(test)]
pub(crate) fn structure_text(info: &TableInfo) -> String {
    structure_text_with(info, "Properties")
}

/// The structure as text, its facts ([`TableInfo::properties`]) under
/// `heading`.
pub(crate) fn structure_text_with(info: &TableInfo, heading: &str) -> String {
    if collection::is_collection(info) {
        return collection::text(info);
    }
    let mut out = String::new();
    let name_w = info
        .columns
        .iter()
        .map(|c| c.name.width())
        .max()
        .unwrap_or(4)
        .max(4);
    let type_w = info
        .columns
        .iter()
        .map(|c| c.type_name.width())
        .max()
        .unwrap_or(4)
        .clamp(4, 30);
    // A MongoDB collection has indexes and no columns (its fields come
    // from a sample of documents, plan 34.5): no empty list for them.
    if !info.columns.is_empty() || info.indexes.is_empty() {
        let _ = writeln!(out, "Columns ({})", info.columns.len());
    }
    for c in &info.columns {
        let mut notes = Vec::new();
        if c.primary_key {
            notes.push("primary key".to_owned());
        }
        if !c.nullable {
            notes.push("not null".to_owned());
        }
        if let Some(d) = c.default_note() {
            notes.push(d);
        }
        if let Some(fk) = info.foreign_key_of(&c.name) {
            let i = fk.columns.iter().position(|x| *x == c.name).unwrap_or(0);
            let target = fk
                .ref_columns
                .get(i)
                .map_or(String::new(), |r| format!(".{r}"));
            let schema = fk
                .ref_schema
                .as_ref()
                .map_or(String::new(), |s| format!("{s}."));
            notes.push(format!("→ {schema}{}{target}", fk.ref_table));
        }
        if let Some((_, comment)) = info.comments.iter().find(|(n, _)| *n == c.name) {
            notes.push(format!("— {comment}"));
        }
        let _ = writeln!(
            out,
            "  {}  {}  {}",
            pad(&c.name, name_w),
            pad(&c.type_name, type_w),
            notes.join(", ")
        );
    }
    if info.rowid && info.primary_key().is_empty() {
        let _ = writeln!(out, "  (rows are identified by rowid)");
    }
    if !info.indexes.is_empty() {
        let _ = writeln!(out, "\nIndexes ({})", info.indexes.len());
        for i in &info.indexes {
            let mut notes = Vec::new();
            if i.primary {
                notes.push(if i.unique {
                    "primary key".to_owned()
                } else {
                    "primary key, not unique".to_owned()
                });
            } else if i.unique {
                notes.push("unique".to_owned());
            }
            notes.extend(i.spec_note().map(str::to_owned));
            if let Some(size) = i.size {
                notes.push(crate::ui::dashboard::bytes(size as f64));
            }
            let _ = writeln!(
                out,
                "  {}  ({})  {}",
                i.name,
                i.columns.join(", "),
                notes.join(", ")
            );
        }
    }
    if !info.foreign_keys.is_empty() {
        let _ = writeln!(out, "\nForeign keys ({})", info.foreign_keys.len());
        for fk in &info.foreign_keys {
            let schema = fk
                .ref_schema
                .as_ref()
                .map_or(String::new(), |s| format!("{s}."));
            let name = fk.name.as_ref().map_or(String::new(), |n| format!("  {n}"));
            let _ = writeln!(
                out,
                "  ({}) → {schema}{}({}){name}",
                fk.columns.join(", "),
                fk.ref_table,
                fk.ref_columns.join(", ")
            );
        }
    }
    if !info.checks.is_empty() {
        let _ = writeln!(out, "\nChecks ({})", info.checks.len());
        for (name, def) in &info.checks {
            let _ = writeln!(out, "  {name}  {def}");
        }
    }
    if !info.properties.is_empty() {
        let _ = writeln!(out, "\n{heading}");
        let w = info
            .properties
            .iter()
            .map(|(k, _)| k.width())
            .max()
            .unwrap_or(0);
        for (k, v) in &info.properties {
            // A value of several lines (a query) keeps its lines, under
            // the first.
            let mut lines = v.lines();
            let _ = writeln!(out, "  {}  {}", pad(k, w), lines.next().unwrap_or(""));
            for line in lines {
                let _ = writeln!(out, "  {}  {line}", " ".repeat(w));
            }
        }
    }
    if !info.unread.is_empty() {
        let _ = writeln!(out, "\nNot read");
        for line in &info.unread {
            let _ = writeln!(out, "  {line}");
        }
    }
    if !info.triggers.is_empty() {
        let _ = writeln!(out, "\nTriggers ({})", info.triggers.len());
        for (name, def) in &info.triggers {
            let def: String = def.split_whitespace().collect::<Vec<_>>().join(" ");
            let _ = writeln!(out, "  {name}  {def}");
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_key_mark_names_the_schema_only_when_it_differs() {
        let fk = |schema: Option<&str>| tablecli_core::ForeignKey {
            name: None,
            columns: vec!["customer_id".into()],
            ref_schema: schema.map(str::to_owned),
            ref_table: "customers".into(),
            ref_columns: vec!["id".into()],
        };
        assert_eq!(key_mark(&fk(None)), "→ customers");
        assert_eq!(key_mark(&fk(Some("crm"))), "→ crm.customers");
    }

    #[test]
    fn a_collection_shows_its_indexes_without_an_empty_column_list() {
        let info = tablecli_core::TableInfo {
            indexes: vec![tablecli_core::IndexInfo {
                name: "_id_".into(),
                columns: vec!["_id".into()],
                unique: true,
                primary: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = structure_text(&info);
        assert!(
            text.starts_with("\nIndexes (1)\n  _id_  (_id)  primary key"),
            "{text}"
        );
        assert!(structure_text(&tablecli_core::TableInfo::default()).starts_with("Columns (0)"));
    }

    #[test]
    fn a_file_shows_its_facts() {
        let info = tablecli_core::TableInfo {
            columns: vec![tablecli_core::ColumnInfo {
                name: "id".into(),
                type_name: "bigint".into(),
                nullable: true,
                default: None,
                primary_key: false,
            }],
            properties: vec![
                ("Format".into(), "parquet".into()),
                ("Row groups".into(), "4".into()),
            ],
            ..Default::default()
        };
        let text = structure_text_with(&info, "File");
        assert!(
            text.contains("\nFile\n  Format      parquet\n  Row groups  4"),
            "{text}"
        );
    }

    use super::*;
    use std::time::Duration;
    use tablecli_core::{ConnectConfig, RowSink};

    /// Real SQLite file: columns, keys, indexes and foreign keys come back
    /// and read well.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_structure() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-structure-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("s.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        for sql in [
            "create table orgs(id integer primary key, name text not null unique)",
            "create table users(id integer, org_id integer references orgs, \
             email text default 'x', primary key (id))",
            "create index users_email on users(email)",
            "create table pairs(a int, b int, primary key (b, a)) without rowid",
        ] {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        let users = ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, "main")
            .child(tablecli_core::ObjectKind::Table, "users");
        let info = tokio::time::timeout(
            Duration::from_secs(5),
            tablecli_core::table_info(conn.as_ref(), tablecli_core::Dialect::Sqlite, &users),
        )
        .await
        .expect("in time")
        .expect("query")
        .expect("a table");
        assert_eq!(info.primary_key(), ["id"]);
        assert!(info.rowid);
        let fk = info.foreign_key_of("org_id").expect("fk");
        assert_eq!(
            (fk.ref_table.as_str(), fk.ref_columns.as_slice()),
            ("orgs", &["id".to_owned()][..])
        );
        assert!(
            info.indexes
                .iter()
                .any(|i| i.name == "users_email" && !i.unique)
        );
        let text = structure_text(&info);
        assert!(
            text.contains("org_id") && text.contains("→ orgs.id"),
            "{text}"
        );
        assert!(text.contains("default 'x'"), "{text}");

        let pairs = ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, "main")
            .child(tablecli_core::ObjectKind::Table, "pairs");
        let info = tablecli_core::table_info(conn.as_ref(), tablecli_core::Dialect::Sqlite, &pairs)
            .await
            .expect("query")
            .expect("a table");
        assert_eq!(
            info.primary_key(),
            ["b", "a"],
            "key order, not column order"
        );
        assert!(!info.rowid, "WITHOUT ROWID");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real SQLite file through the app: open `users`, the header marks
    /// the key, `o` on `org_id` opens the referenced `orgs` row.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn follows_a_foreign_key() {
        use crate::app::App;
        use crate::test_support::settle;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let dir = std::env::temp_dir().join(format!(
            "tablecli-fk-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("fk.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("target");
        {
            let mut values = parsed.values.clone();
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            let conn = adapter.connect(config).await.expect("connect");
            for sql in [
                "create table orgs(id integer primary key, name text)",
                "create table users(id integer primary key, org_id integer references orgs(id))",
                "insert into orgs values (1, 'one'), (2, 'two')",
                "insert into users values (10, 2), (11, null)",
            ] {
                let (sink, _rx) = RowSink::channel(None);
                conn.execute(sql, sink).await.expect(sql);
            }
            conn.close().await.expect("close");
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        app.catalog.first();
        for _ in 0..20 {
            if app.catalog.selection().is_some_and(|s| s.name == "users") {
                break;
            }
            if let Some(request) = app.catalog.expand() {
                app.spawn_load(request);
                settle(&mut app, &mut rx).await;
            }
            app.catalog.move_by(1);
        }
        app.open_selected_in_tab();
        settle(&mut app, &mut rx).await;
        let marks = app.column_marks();
        assert!(
            marks[0].as_deref().is_some_and(|m| m.starts_with("PK ")),
            "{marks:?}"
        );
        assert_eq!(marks[1].as_deref(), Some("→ orgs"));
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        app.on_event(crossterm::event::Event::Key(key('l')));
        app.on_event(crossterm::event::Event::Key(key('o')));
        settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs[app.tab].name, "orgs");
        let rows = app.tabs[app.tab].results().shown_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][1].to_string(), "two");
        // From there, keys still work: orgs.id is its primary key.
        assert!(
            app.column_marks()[0]
                .as_deref()
                .is_some_and(|m| m.starts_with("PK "))
        );
        // A NULL key opens nothing.
        app.tab -= 1;
        app.on_event(crossterm::event::Event::Key(key('j')));
        let tabs = app.tabs.len();
        app.on_event(crossterm::event::Event::Key(key('o')));
        assert_eq!(app.tabs.len(), tabs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a test Postgres (`crate::testdb`): keys across schemas.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn postgres_structure() {
        let Some((_db, conn)) = crate::testdb::postgres().await else {
            return;
        };
        let schema = format!("tablecli_structure_{}", std::process::id());
        let setup = format!(
            "drop schema if exists {schema} cascade; create schema {schema}; \
             create table {schema}.orgs(id int primary key, code text unique); \
             create table {schema}.users(id serial primary key, org int references {schema}.orgs(id), \
             name text not null default 'anon' check (length(name) > 0)); \
             create index on {schema}.users(lower(name)); \
             comment on column {schema}.users.name is 'Display name'"
        );
        for sql in setup.split("; ") {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        let users = ObjectPath::root()
            .child(tablecli_core::ObjectKind::Schema, &schema)
            .child(tablecli_core::ObjectKind::Table, "users");
        let info =
            tablecli_core::table_info(conn.as_ref(), tablecli_core::Dialect::Postgres, &users)
                .await
                .expect("query")
                .expect("a table");
        assert_eq!(info.primary_key(), ["id"]);
        let fk = info.foreign_key_of("org").expect("fk");
        assert_eq!(fk.ref_table, "orgs");
        assert_eq!(fk.ref_schema, None, "same schema");
        assert_eq!(fk.ref_columns, ["id"]);
        let name = info
            .columns
            .iter()
            .find(|c| c.name == "name")
            .expect("name");
        assert!(!name.nullable && name.default.as_deref() == Some("'anon'::text"));
        assert!(
            info.indexes.iter().any(|i| i.columns == ["lower(name)"]),
            "{:?}",
            info.indexes
        );
        assert!(
            info.comments
                .contains(&("name".to_owned(), "Display name".to_owned())),
            "{:?}",
            info.comments
        );
        assert!(
            info.checks.iter().any(|(_, d)| d.contains("length(name)")),
            "{:?}",
            info.checks
        );
        assert!(structure_text(&info).contains("— Display name"));
        // Who points at orgs: users.org.
        let orgs = ObjectPath::root()
            .child(tablecli_core::ObjectKind::Schema, &schema)
            .child(tablecli_core::ObjectKind::Table, "orgs");
        let incoming =
            tablecli_core::referencing(conn.as_ref(), tablecli_core::Dialect::Postgres, &orgs)
                .await
                .expect("incoming");
        assert_eq!(incoming.len(), 1, "{incoming:?}");
        assert_eq!(
            (
                incoming[0].table.as_str(),
                incoming[0].columns.clone(),
                incoming[0].ref_columns.clone()
            ),
            ("users", vec!["org".to_owned()], vec!["id".to_owned()])
        );
        let (sink, _rx) = RowSink::channel(None);
        conn.execute(&format!("drop schema {schema} cascade"), sink)
            .await
            .expect("cleanup");
    }

    /// A test MySQL (`crate::testdb`): keys, defaults and indexes.
    #[cfg(feature = "mysql")]
    #[tokio::test]
    async fn mysql_structure() {
        let Some((_db, conn)) = crate::testdb::mysql().await else {
            return;
        };
        let db = format!("tablecli_structure_{}", std::process::id());
        for sql in [
            format!("drop database if exists {db}"),
            format!("create database {db}"),
            format!("create table {db}.orgs(id int primary key, code varchar(20) unique)"),
            format!(
                "create table {db}.users(id int auto_increment primary key, org int, \
                 name varchar(50) not null default 'anon' comment 'Display name', \
                 foreign key (org) references {db}.orgs(id), index by_name (name, org))"
            ),
        ] {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(&sql, sink).await.expect(&sql);
        }
        let users = ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, &db)
            .child(tablecli_core::ObjectKind::Table, "users");
        let info = tablecli_core::table_info(conn.as_ref(), tablecli_core::Dialect::MySql, &users)
            .await
            .expect("query")
            .expect("a table");
        assert_eq!(info.primary_key(), ["id"]);
        let fk = info.foreign_key_of("org").expect("fk");
        assert_eq!(fk.ref_table, "orgs");
        assert_eq!(fk.ref_columns, ["id"]);
        let name = info
            .columns
            .iter()
            .find(|c| c.name == "name")
            .expect("name");
        assert!(!name.nullable, "{name:?}");
        assert!(
            name.default.as_deref().is_some_and(|d| d.contains("anon")),
            "{name:?}"
        );
        assert!(
            info.indexes
                .iter()
                .any(|i| i.name == "by_name" && i.columns == ["name", "org"] && !i.unique),
            "{:?}",
            info.indexes
        );
        assert!(
            info.comments
                .contains(&("name".to_owned(), "Display name".to_owned())),
            "{:?}",
            info.comments
        );
        let orgs = ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, &db)
            .child(tablecli_core::ObjectKind::Table, "orgs");
        let incoming =
            tablecli_core::referencing(conn.as_ref(), tablecli_core::Dialect::MySql, &orgs)
                .await
                .expect("incoming");
        assert_eq!(incoming.len(), 1, "{incoming:?}");
        assert_eq!(incoming[0].table, "users");
        assert_eq!(incoming[0].columns, ["org"]);
        let (sink, _rx) = RowSink::channel(None);
        conn.execute(&format!("drop database {db}"), sink)
            .await
            .expect("cleanup");
    }
}

/// A definition as shown: tables, views and indexes formatted like the
/// editor's `F` does (databases print them in their own layouts, some on
/// one line); routines and triggers kept as stored, since their bodies are
/// written by hand.
pub(crate) fn tidy_ddl(ddl: &str, dialect: tablecli_core::Dialect) -> String {
    let words: Vec<String> = tablecli_core::tokenize(ddl, dialect)
        .into_iter()
        .filter(|t| t.kind == tablecli_core::TokenKind::Keyword)
        .take(6)
        .map(|t| ddl[t.range].to_ascii_uppercase())
        .collect();
    let object = words.iter().find(|w| {
        !matches!(
            w.as_str(),
            "CREATE"
                | "OR"
                | "REPLACE"
                | "TEMP"
                | "TEMPORARY"
                | "UNLOGGED"
                | "GLOBAL"
                | "LOCAL"
                | "UNIQUE"
                | "MATERIALIZED"
        )
    });
    let formattable = words.first().is_some_and(|w| w == "CREATE")
        && matches!(object.map(String::as_str), Some("TABLE" | "VIEW" | "INDEX"));
    if formattable {
        tablecli_core::format_sql(ddl, dialect)
    } else {
        ddl.to_owned()
    }
}

#[cfg(test)]
mod tidy_tests {
    use tablecli_core::Dialect;

    #[test]
    fn tables_and_views_are_formatted_routines_kept() {
        let table = super::tidy_ddl("CREATE TABLE t (a int, b text);", Dialect::Postgres);
        assert_eq!(table, "CREATE TABLE t (\n    a int,\n    b text\n);");
        let view = super::tidy_ddl(
            "create or replace view v as select a from t",
            Dialect::Postgres,
        );
        assert!(
            view.contains("AS\nSELECT\n    a\nFROM t") || view.contains("SELECT a\nFROM t"),
            "{view}"
        );
        let f = "CREATE FUNCTION f() RETURNS int AS $$ select 1; $$ LANGUAGE sql";
        assert_eq!(super::tidy_ddl(f, Dialect::Postgres), f);
    }
}
