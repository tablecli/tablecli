//! Rows that point at a row: `O` on a table's row lists the foreign keys
//! of other tables that reference this table, and opens the rows holding
//! this row's key in a new tab (`o` goes the other way, to the row a key
//! points to).

use crossterm::event::{KeyCode, KeyEvent};
use tablecli_core::{IncomingKey, ObjectPath, Value};

use crate::app::{App, Focus, Msg, Outcome, Overlay};
use crate::ui::catalog::SessionId;

/// One table to open from the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reference {
    /// `orders.customer_id`; `sales.orders.customer_id` when the table is
    /// in another schema than the row's (see [`reference_label`]).
    pub(crate) label: String,
    session: SessionId,
    path: ObjectPath,
    table: String,
    sql: String,
}

impl App {
    /// `O`: the rows of other tables that reference the selected row.
    pub(crate) fn open_referencing(&mut self) {
        let Some(src) = self.result_source().cloned() else {
            self.status = Some(Outcome::Error(
                "Referencing rows work on a table's rows (preview or open a table first)".into(),
            ));
            return;
        };
        let results = self.tabs[self.tab].results();
        let Some(row) = results.selected_row() else {
            return;
        };
        let row: Vec<(String, Value)> = results
            .columns()
            .iter()
            .zip(row.iter())
            .map(|(c, v)| (c.name.clone(), v.clone()))
            .collect();
        let Some(session) = self.sessions.get(src.session) else {
            return;
        };
        let Some(conn) = session.conn.clone() else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        // `REFERENCES t` without columns (SQLite) means t's primary key.
        if self.structure(src.session, &src.path).is_none() {
            self.load_structure(
                src.session,
                src.path.clone(),
                crate::structure::StructureThen::Cache,
            );
        }
        self.status = Some(Outcome::Info(
            "Looking for tables that reference this one…".into(),
        ));
        let tx = self.tx.clone();
        let tab = self.tabs[self.tab].id;
        tokio::spawn(async move {
            let result = tablecli_core::referencing(conn.as_ref(), dialect, &src.path)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Referencing {
                tab,
                session: src.session,
                path: src.path,
                row,
                result,
            });
        });
    }

    pub(crate) fn on_referencing(
        &mut self,
        tab: u64,
        session: SessionId,
        path: ObjectPath,
        row: Vec<(String, Value)>,
        result: Result<Vec<IncomingKey>, String>,
    ) {
        if self.tab_index(tab) != Some(self.tab) {
            return;
        }
        let keys = match result {
            Ok(k) => k,
            Err(e) => {
                self.status = Some(Outcome::Error(format!("Referencing rows: {e}")));
                return;
            }
        };
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        let dialect = s.adapter.info().dialect;
        let pk: Vec<String> = self
            .structure(session, &path)
            .map(|i| i.primary_key().into_iter().map(str::to_owned).collect())
            .unwrap_or_default();
        let value_of = |col: &str| row.iter().find(|(c, _)| c == col).map(|(_, v)| v);
        let own_schema = crate::structure::own_schema(&path);
        let mut items = Vec::new();
        for key in &keys {
            let refs: Vec<String> = if key.ref_columns.is_empty() {
                pk.clone()
            } else {
                key.ref_columns.clone()
            };
            if refs.len() != key.columns.len() {
                continue;
            }
            // This row's values of the referenced columns; NULL matches none.
            let values: Option<Vec<&Value>> = refs
                .iter()
                .map(|c| value_of(c).filter(|v| !v.is_null()))
                .collect();
            let Some(values) = values else { continue };
            let target = crate::structure::sibling_path(&path, key.schema.as_deref(), &key.table);
            let Some(name) = dialect.qualified_name(&target) else {
                continue;
            };
            // A value that can't be written as a literal here: no entry.
            let Ok(parts) = key
                .columns
                .iter()
                .zip(&values)
                .map(|(c, v)| {
                    tablecli_core::sql_literal(dialect, v)
                        .map(|lit| format!("{} = {lit}", dialect.quote_ident(c)))
                })
                .collect::<Result<Vec<_>, _>>()
            else {
                continue;
            };
            let condition = parts.join(" AND ");
            items.push(Reference {
                label: reference_label(own_schema, key),
                session,
                path: target,
                table: key.table.clone(),
                sql: format!("SELECT * FROM {name} WHERE {condition}"),
            });
        }
        self.status = None;
        match items.len() {
            0 => {
                self.status = Some(Outcome::Info(if keys.is_empty() {
                    "No table references this one".into()
                } else {
                    "This row's key is NULL: nothing references it".into()
                }));
            }
            1 => self.open_reference(items.remove(0)),
            _ => self.push_overlay(Overlay::References { items, selected: 0 }),
        }
    }

    fn open_reference(&mut self, r: Reference) {
        self.active = Some(r.session);
        self.new_tab(Some(r.table.clone()));
        self.tabs[self.tab].editor.set_text(&format!("{};", r.sql));
        self.set_source(r.session, r.path, &r.sql);
        self.run(vec![r.sql]);
        self.set_focus(Focus::Results);
    }

    pub(crate) fn on_references_key(&mut self, key: KeyEvent) {
        let Some(Overlay::References { items, selected }) = &mut self.overlay else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(items.len().saturating_sub(1));
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let Some(r) = items.get(*selected).cloned() else {
                    return;
                };
                self.close_overlay();
                self.open_reference(r);
            }
            _ => {}
        }
    }
}

/// How `key` is listed: its table and columns, the table named with its
/// schema (or database, on MySQL) when that isn't `own_schema`, the one of
/// the row's table. Two tables of one name in two schemas then read
/// differently: `orders.customer_id` and `sales.orders.customer_id`.
fn reference_label(own_schema: Option<&str>, key: &IncomingKey) -> String {
    let columns = key.columns.join(", ");
    match key.schema.as_deref() {
        Some(schema) if Some(schema) != own_schema => {
            format!("{schema}.{}.{columns}", key.table)
        }
        _ => format!("{}.{columns}", key.table),
    }
}

#[cfg(test)]
mod label_tests {
    use tablecli_core::IncomingKey;

    #[test]
    fn an_entry_names_the_schema_only_when_it_differs() {
        let key = |schema: Option<&str>| IncomingKey {
            schema: schema.map(str::to_owned),
            table: "orders".into(),
            columns: vec!["sku".into(), "region".into()],
            ref_columns: vec!["sku".into(), "region".into()],
        };
        let label = |own, schema| super::reference_label(own, &key(schema));
        assert_eq!(label(Some("crm"), Some("crm")), "orders.sku, region");
        assert_eq!(
            label(Some("crm"), Some("sales")),
            "sales.orders.sku, region"
        );
        // SQLite names no schema.
        assert_eq!(label(None, None), "orders.sku, region");
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use crate::test_support::settle;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tablecli_core::{ConnectConfig, ObjectKind, ObjectPath, RowSink};

    use crate::app::{App, Overlay};

    /// customers ← orders, invoices: `O` on a customer lists both and opens
    /// that customer's orders.
    #[tokio::test]
    async fn opens_rows_that_reference_a_row() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-refs-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("r.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&file.display().to_string())
            .expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let conn = adapter
            .connect(
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config"),
            )
            .await
            .expect("connect");
        for sql in [
            "create table customers(id integer primary key, name text)",
            "create table orders(id integer primary key, customer integer references customers(id))",
            "create table invoices(id integer primary key, cust integer references customers)",
            "insert into customers values (1, 'ada'), (2, 'bob')",
            "insert into orders values (10, 1), (11, 1), (12, 2)",
            "insert into invoices values (100, 1)",
        ] {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let key = |app: &mut App, code| {
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        };
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let session = app.active.expect("connected");
        let customers = ObjectPath::root()
            .child(ObjectKind::Database, "main")
            .child(ObjectKind::Table, "customers");
        app.open_path_in_tab(session, customers, "customers".into());
        settle(&mut app, &mut rx).await;
        key(&mut app, KeyCode::Char('O'));
        settle(&mut app, &mut rx).await;
        let Some(Overlay::References { items, .. }) = &app.overlay else {
            panic!("a list: {:?} {:?}", app.overlay, app.status);
        };
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["invoices.cust", "orders.customer"]);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs[app.tab].name, "orders");
        assert_eq!(
            app.tabs[app.tab].results().row_count(),
            2,
            "{:?}",
            app.status
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
