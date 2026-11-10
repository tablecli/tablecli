//! A table's structure as a readable page (`I` in the catalog, or the
//! actions menu): columns with types and keys, indexes, foreign keys.
//! Loaded with `tablecli_core::table_info` and cached per connection and
//! table for following foreign keys and editing rows.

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
}

impl App {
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
                self.overlay = Some(Overlay::Cell {
                    title: format!("{title} — structure"),
                    text: structure_text(&info),
                    scroll: 0,
                    json: false,
                });
                self.structures.insert((session, path), info);
            }
            (Ok(None), StructureThen::Show { title }) => {
                self.status = Some(Outcome::Error(format!(
                    "No structure available for {title}"
                )));
            }
            (Err(e), StructureThen::Show { .. }) => self.status = Some(Outcome::Error(e)),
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

fn pad(text: &str, width: usize) -> String {
    let w = text.width();
    format!("{text}{}", " ".repeat(width.saturating_sub(w)))
}

/// The structure as text for the viewer.
pub(crate) fn structure_text(info: &TableInfo) -> String {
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
    let _ = writeln!(out, "Columns ({})", info.columns.len());
    for c in &info.columns {
        let mut notes = Vec::new();
        if c.primary_key {
            notes.push("primary key".to_owned());
        }
        if !c.nullable {
            notes.push("not null".to_owned());
        }
        if let Some(d) = &c.default {
            notes.push(format!("default {d}"));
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
            let kind = if i.primary {
                "primary key"
            } else if i.unique {
                "unique"
            } else {
                ""
            };
            let _ = writeln!(out, "  {}  ({})  {kind}", i.name, i.columns.join(", "));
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
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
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

    /// `TABLECLI_TEST_POSTGRES_URL`: keys across schemas.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn postgres_structure() {
        let Ok(url) = std::env::var("TABLECLI_TEST_POSTGRES_URL") else {
            return;
        };
        let adapter = crate::registry::by_id("postgres").expect("pg");
        let parsed = adapter.parse_target(&url).expect("url");
        let config =
            ConnectConfig::new(adapter.options(), parsed.values, parsed.secrets).expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        let schema = format!("tablecli_structure_{}", std::process::id());
        let setup = format!(
            "drop schema if exists {schema} cascade; create schema {schema}; \
             create table {schema}.orgs(id int primary key, code text unique); \
             create table {schema}.users(id serial primary key, org int references {schema}.orgs(id), \
             name text not null default 'anon'); \
             create index on {schema}.users(lower(name))"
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
        let (sink, _rx) = RowSink::channel(None);
        conn.execute(&format!("drop schema {schema} cascade"), sink)
            .await
            .expect("cleanup");
    }
}
