//! The catalog's actions menu (`m` or a right-click on an entry): what can
//! be done with the selected object, built from its kind and the adapter.

use crossterm::event::{KeyCode, KeyEvent};
use tablecli_core::ObjectKind;

use crate::app::{App, ConfirmAction, Overlay};

/// One action of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuAction {
    Open,
    Preview,
    CountRows,
    CopyName,
    InsertName,
    ShowDdl,
    Structure,
    Refresh,
    Drop,
    DatabaseInfo,
    IntegrityCheck,
    Vacuum,
    Diagram,
    DiagramAround,
    Dashboard,
    Maintenance,
}

impl MenuAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => "Open in a new tab",
            Self::Preview => "Preview rows",
            Self::CountRows => "Count rows",
            Self::CopyName => "Copy name",
            Self::InsertName => "Insert name in the editor",
            Self::ShowDdl => "Show definition (DDL)",
            Self::Structure => "Structure: columns, keys, indexes",
            Self::Refresh => "Refresh",
            Self::Drop => "Drop…",
            Self::DatabaseInfo => "Database info: size, pages, journal mode",
            Self::IntegrityCheck => "Integrity check",
            Self::Vacuum => "Vacuum (rebuild the file, reclaim space)…",
            Self::Diagram => "Diagram: tables and relationships (ERD)",
            Self::DiagramAround => "Diagram around this table",
            Self::Dashboard => "Dashboard: sessions, locks, activity",
            Self::Maintenance => "Maintenance…: optimize, analyze, rebuild",
        }
    }

    pub(crate) fn key(self) -> char {
        match self {
            Self::Open => 'o',
            Self::Preview => 'p',
            Self::CountRows => 'c',
            Self::CopyName => 'y',
            Self::InsertName => 'i',
            Self::ShowDdl => 's',
            Self::Structure => 't',
            Self::Refresh => 'r',
            Self::Drop => 'd',
            Self::DatabaseInfo => 'n',
            Self::IntegrityCheck => 'k',
            Self::Vacuum => 'v',
            // Never in the same menu: a diagram is `e` on every entry.
            Self::Diagram | Self::DiagramAround => 'e',
            Self::Dashboard => 'b',
            Self::Maintenance => 'a',
        }
    }
}

/// Reads a SQLite database's pragmas into a short report.
async fn sqlite_info_text(
    conn: &dyn tablecli_core::Connection,
    db: &str,
) -> Result<String, String> {
    let q = tablecli_core::Dialect::Sqlite.quote_ident(db);
    let one = async |pragma: &str| -> Result<String, String> {
        let rows = tablecli_core::collect_rows(conn, &format!("PRAGMA {q}.{pragma}"))
            .await
            .map_err(|e| e.to_string())?;
        Ok(rows
            .first()
            .and_then(|r| r.first())
            .map(ToString::to_string)
            .unwrap_or_default())
    };
    let page_size: u64 = one("page_size").await?.parse().unwrap_or(0);
    let pages: u64 = one("page_count").await?.parse().unwrap_or(0);
    let free: u64 = one("freelist_count").await?.parse().unwrap_or(0);
    let journal = one("journal_mode").await?;
    let encoding = one("encoding").await?;
    let user_version = one("user_version").await?;
    let list = tablecli_core::collect_rows(conn, "PRAGMA database_list")
        .await
        .map_err(|e| e.to_string())?;
    let file = list
        .iter()
        .find(|r| r.get(1).is_some_and(|n| n.to_string() == db))
        .and_then(|r| r.get(2))
        .map(ToString::to_string)
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "(in memory)".into());
    let on_disk = std::fs::metadata(&file).map(|m| m.len()).ok();
    let mb = |b: u64| format!("{:.1} MB", b as f64 / 1_048_576.0);
    let mut out = format!("File          {file}\n");
    if let Some(len) = on_disk {
        out.push_str(&format!("Size on disk  {}\n", mb(len)));
    }
    out.push_str(&format!(
        "Pages         {pages} × {page_size} bytes = {}\n",
        mb(pages * page_size)
    ));
    out.push_str(&format!(
        "Free pages    {free} ({}; Vacuum reclaims them)\n",
        mb(free * page_size)
    ));
    out.push_str(&format!("Journal mode  {journal}\n"));
    out.push_str(&format!("Encoding      {encoding}\n"));
    out.push_str(&format!("user_version  {user_version}"));
    Ok(out)
}

/// The `DROP` statement keyword for a kind, if tablecli offers to drop it.
fn drop_keyword(kind: ObjectKind) -> Option<&'static str> {
    match kind {
        ObjectKind::Table => Some("TABLE"),
        ObjectKind::View => Some("VIEW"),
        ObjectKind::MaterializedView => Some("MATERIALIZED VIEW"),
        ObjectKind::Dictionary => Some("DICTIONARY"),
        _ => None,
    }
}

impl App {
    /// Database info for a SQLite database (`main` or an attached one).
    pub(crate) fn sqlite_info(&mut self, session: crate::ui::catalog::SessionId, db: &str) {
        let Some(conn) = self.sessions.get(session).and_then(|s| s.conn.clone()) else {
            return;
        };
        let tx = self.tx.clone();
        let db = db.to_owned();
        tokio::spawn(async move {
            let result = sqlite_info_text(conn.as_ref(), &db).await;
            let _ = tx.send(crate::app::Msg::Ddl {
                title: format!("{db} — database info"),
                dialect: None,
                result: result.map(Some),
            });
        });
    }

    /// The actions available for the selected catalog entry.
    pub(crate) fn catalog_menu_actions(&self) -> Vec<MenuAction> {
        let Some(sel) = self.catalog.selection() else {
            return Vec::new();
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return Vec::new();
        };
        let info = session.adapter.info();
        // The application's rows: they open, and that is all.
        match crate::catalog_rows::app_row(&sel.path) {
            Some(crate::catalog_rows::AppRow::Dashboard) => {
                return vec![MenuAction::Dashboard, MenuAction::Refresh];
            }
            Some(crate::catalog_rows::AppRow::Diagram) => {
                return vec![MenuAction::Diagram, MenuAction::Refresh];
            }
            None => {}
        }
        let draws = crate::erd::draws(info);
        let relation = sel.kind.is_some_and(ObjectKind::is_relation);
        let named = !matches!(sel.kind, Some(ObjectKind::Folder) | None);
        let mut actions = Vec::new();
        if relation {
            actions.extend([MenuAction::Open, MenuAction::Preview]);
            if sel.kind != Some(ObjectKind::Collection) {
                actions.push(MenuAction::Structure);
            }
            // A table with what it references and what references it.
            if draws && sel.kind == Some(ObjectKind::Table) {
                actions.push(MenuAction::DiagramAround);
            }
            // Collections (DynamoDB) have no `count(*)`.
            if sel.kind != Some(ObjectKind::Collection) {
                actions.push(MenuAction::CountRows);
            }
        }
        if named {
            actions.extend([MenuAction::CopyName, MenuAction::InsertName]);
        }
        if named && info.capabilities.ddl {
            actions.push(MenuAction::ShowDdl);
        }
        // A table's or a materialized view's maintenance (the list says
        // when read-only offers none).
        if info.capabilities.dashboard.exists()
            && sel
                .kind
                .and_then(tablecli_core::dashboard::ActionScope::of)
                .is_some()
        {
            actions.push(MenuAction::Maintenance);
        }
        actions.push(MenuAction::Refresh);
        // The connection itself: its dashboard.
        if sel.kind.is_none() && info.capabilities.dashboard.exists() {
            actions.push(MenuAction::Dashboard);
        }
        // A diagram of what's under a connection, database or schema.
        if matches!(
            sel.kind,
            None | Some(ObjectKind::Database | ObjectKind::Schema)
        ) && draws
        {
            actions.push(MenuAction::Diagram);
        }
        // File tools on a database (or the connection itself).
        let on_database = matches!(sel.kind, None | Some(ObjectKind::Database));
        match info.dialect {
            tablecli_core::Dialect::Sqlite if on_database => {
                actions.extend([MenuAction::DatabaseInfo, MenuAction::IntegrityCheck]);
                if !(self.read_only || session.read_only_option()) {
                    actions.push(MenuAction::Vacuum);
                }
            }
            tablecli_core::Dialect::DuckDb if on_database => {
                actions.push(MenuAction::DatabaseInfo);
            }
            _ => {}
        }
        let droppable = sel.kind.and_then(drop_keyword).is_some()
            && info.dialect.qualified_name(&sel.path).is_some();
        if droppable && !(self.read_only || session.read_only_option()) {
            actions.push(MenuAction::Drop);
        }
        actions
    }

    pub(crate) fn open_catalog_menu(&mut self) {
        if self.catalog.selection().is_none() {
            return;
        }
        self.push_overlay(Overlay::CatalogMenu { selected: 0 });
    }

    pub(crate) fn on_catalog_menu_key(&mut self, key: KeyEvent) {
        let actions = self.catalog_menu_actions();
        let Some(Overlay::CatalogMenu { selected }) = &mut self.overlay else {
            return;
        };
        let pick = match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'm') => {
                self.close_overlay();
                return;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(actions.len().saturating_sub(1));
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                *selected = selected.saturating_sub(1);
                return;
            }
            KeyCode::Enter => actions.get(*selected).copied(),
            KeyCode::Char(c) => actions.iter().copied().find(|a| a.key() == c),
            _ => None,
        };
        if let Some(action) = pick {
            self.close_overlay();
            self.run_catalog_action(action);
        }
    }

    pub(crate) fn run_catalog_action(&mut self, action: MenuAction) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let qualified = dialect.qualified_name(&sel.path);
        self.active = Some(sel.session);
        match action {
            MenuAction::Open => self.open_selected_in_tab(),
            MenuAction::Preview => self.preview_selected(),
            MenuAction::InsertName => self.insert_selected_name(),
            MenuAction::ShowDdl => self.show_selected_ddl(),
            MenuAction::Structure => self.show_selected_structure(),
            MenuAction::Refresh => {
                if let Some(request) = self.catalog.refresh_selected() {
                    self.spawn_load(request);
                }
            }
            MenuAction::CopyName => {
                let name = match sel.kind {
                    Some(k) if k.is_relation() => {
                        qualified.unwrap_or_else(|| dialect.quote_ident(&sel.name))
                    }
                    _ => sel.name.clone(),
                };
                self.copy_text(&name, "name");
            }
            MenuAction::DatabaseInfo => {
                let db = sel
                    .path
                    .find(ObjectKind::Database)
                    .unwrap_or("main")
                    .to_owned();
                if dialect == tablecli_core::Dialect::DuckDb {
                    self.run(vec!["PRAGMA database_size".into()]);
                } else {
                    self.sqlite_info(sel.session, &db);
                }
            }
            MenuAction::IntegrityCheck => {
                let db = sel.path.find(ObjectKind::Database).unwrap_or("main");
                self.run(vec![format!(
                    "PRAGMA {}.integrity_check",
                    dialect.quote_ident(db)
                )]);
            }
            MenuAction::Vacuum => {
                let db = sel.path.find(ObjectKind::Database).unwrap_or("main");
                self.push_overlay(Overlay::Confirm {
                    message: format!(
                        "Vacuum {db} on {}?\nThe file is rebuilt to reclaim free pages; it can take a while\nand needs as much free disk space as the file.",
                        session.label
                    ),
                    action: ConfirmAction::RunSql {
                        session: sel.session,
                        sql: format!("VACUUM {}", dialect.quote_ident(db)),
                        verb: "Vacuum",
                    },
                });
            }
            MenuAction::Diagram => self.open_diagram(Vec::new()),
            MenuAction::DiagramAround => self.open_diagram_of_selection(),
            MenuAction::Dashboard => self.open_dashboard_for(sel.session),
            MenuAction::Maintenance => self.open_maintenance_for_selected(),
            MenuAction::CountRows => {
                if let Some(q) = qualified {
                    self.run(vec![format!("SELECT count(*) FROM {q}")]);
                }
            }
            MenuAction::Drop => {
                let (Some(keyword), Some(q)) = (sel.kind.and_then(drop_keyword), qualified) else {
                    return;
                };
                let what = keyword.to_ascii_lowercase();
                self.push_overlay(Overlay::Confirm {
                    message: format!(
                        "Drop {what} {q} on {}?\nIt is deleted with everything in it; this can't be undone.",
                        session.label
                    ),
                    action: ConfirmAction::RunSql {
                        session: sel.session,
                        sql: format!("DROP {keyword} {q}"),
                        verb: "Drop",
                    },
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique() {
        // Of the two diagrams, a menu holds one: a table's, or that of a
        // connection, database or schema. Both are `e`.
        assert_eq!(MenuAction::Diagram.key(), MenuAction::DiagramAround.key());
        let all = [
            MenuAction::Open,
            MenuAction::Preview,
            MenuAction::CountRows,
            MenuAction::CopyName,
            MenuAction::InsertName,
            MenuAction::ShowDdl,
            MenuAction::Structure,
            MenuAction::Refresh,
            MenuAction::Drop,
            MenuAction::DatabaseInfo,
            MenuAction::IntegrityCheck,
            MenuAction::Vacuum,
            MenuAction::Diagram,
            MenuAction::Dashboard,
            MenuAction::Maintenance,
        ];
        let mut keys: Vec<char> = all.iter().map(|a| a.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all.len());
    }

    #[test]
    fn only_tables_and_views_drop() {
        assert_eq!(drop_keyword(ObjectKind::Table), Some("TABLE"));
        assert_eq!(drop_keyword(ObjectKind::Column), None);
        assert_eq!(drop_keyword(ObjectKind::Schema), None);
    }

    /// Real SQLite file: the menu finds the table, counts its rows, and
    /// drops it only after the confirmation.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn count_and_drop_from_the_menu() {
        use crate::test_support::settle;
        use crossterm::event::KeyModifiers;
        use tablecli_core::{ConnectConfig, RowSink};

        let dir = std::env::temp_dir().join(format!(
            "tablecli-menu-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("m.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter
            .parse_target(&path.display().to_string())
            .expect("path target");
        {
            let mut values = parsed.values.clone();
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            let conn = adapter.connect(config).await.expect("connect");
            for sql in [
                "create table t(n integer)",
                "insert into t values (1), (2), (3)",
            ] {
                let (sink, _rx) = RowSink::channel(None);
                conn.execute(sql, sink).await.expect("setup");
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
        let key = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        // Walk the tree down to `t`, expanding as we go.
        app.catalog.first();
        for _ in 0..20 {
            if app.catalog.selection().is_some_and(|s| s.name == "t") {
                break;
            }
            if let Some(request) = app.catalog.expand() {
                app.spawn_load(request);
                settle(&mut app, &mut rx).await;
            }
            app.catalog.move_by(1);
        }
        assert_eq!(
            app.catalog.selection().map(|s| s.name).as_deref(),
            Some("t")
        );

        let actions = app.catalog_menu_actions();
        assert!(actions.contains(&MenuAction::CountRows) && actions.contains(&MenuAction::Drop));
        app.open_catalog_menu();
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).expect("terminal");
        term.draw(|f| crate::ui::draw(f, &mut app)).expect("draw");
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        for label in ["Count rows", "Copy name", "Drop…"] {
            assert!(screen.contains(label), "{label} missing");
        }
        app.on_overlay_key(key('c'));
        assert!(app.overlay.is_none());
        settle(&mut app, &mut rx).await;
        let rows = app.tabs[app.tab].results().shown_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].to_vec()[0].to_string(), "3");

        // Drop asks first; Esc keeps the table.
        app.open_catalog_menu();
        app.on_overlay_key(key('d'));
        assert!(
            matches!(&app.overlay, Some(Overlay::Confirm { message, .. }) if message.contains("Drop table"))
        );
        app.on_overlay_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.open_catalog_menu();
        app.on_overlay_key(key('d'));
        app.on_overlay_key(key('y'));
        // The drop and then the catalog's refresh are two pieces of
        // background work, the second started by the first's answer.
        settle(&mut app, &mut rx).await;
        let gone = !app.catalog.names(0).iter().any(|(_, n, _)| *n == "t");
        assert!(gone, "the catalog refreshes after the drop");

        // Read-only connections don't offer it.
        app.read_only = true;
        assert!(!app.catalog_menu_actions().contains(&MenuAction::Drop));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real SQLite files: info, integrity check and vacuum on the database
    /// node, and `:attach` adds a second file to the catalog.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_file_tools() {
        use crate::test_support::settle;
        use tablecli_core::{ConnectConfig, RowSink};
        let dir = std::env::temp_dir().join(format!(
            "tablecli-tools-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        for name in ["main.db", "other.db"] {
            let parsed = adapter
                .parse_target(&dir.join(name).display().to_string())
                .expect("target");
            let mut values = parsed.values.clone();
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            let conn = adapter.connect(config).await.expect("connect");
            let (sink, _rx) = RowSink::channel(None);
            conn.execute("create table t(x)", sink)
                .await
                .expect("setup");
            conn.close().await.expect("close");
        }
        let parsed = adapter
            .parse_target(&dir.join("main.db").display().to_string())
            .expect("target");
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
        if let Some(request) = app.catalog.expand() {
            app.spawn_load(request);
            settle(&mut app, &mut rx).await;
        }
        // Down to the `main` database node.
        let mut steps = 0;
        while app.catalog.selection().is_some_and(|s| s.name != "main") {
            // A catalog without the node fails here; it doesn't loop on.
            assert!(steps < 100, "no `main` node in the catalog");
            steps += 1;
            app.catalog.move_by(1);
        }
        let actions = app.catalog_menu_actions();
        for a in [
            MenuAction::DatabaseInfo,
            MenuAction::IntegrityCheck,
            MenuAction::Vacuum,
        ] {
            assert!(actions.contains(&a), "{a:?} missing: {actions:?}");
        }
        app.run_catalog_action(MenuAction::DatabaseInfo);
        settle(&mut app, &mut rx).await;
        let Some(Overlay::Cell { text, .. }) = &app.overlay else {
            panic!("info expected: {:?}", app.status);
        };
        assert!(
            text.contains("main.db") && text.contains("Journal mode"),
            "{text}"
        );
        app.dismiss_overlays();
        app.run_catalog_action(MenuAction::IntegrityCheck);
        settle(&mut app, &mut rx).await;
        assert_eq!(
            app.tabs[app.tab].results().shown_rows()[0][0].to_string(),
            "ok"
        );
        app.run_catalog_action(MenuAction::Vacuum);
        assert!(matches!(
            &app.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::RunSql { verb: "Vacuum", .. },
                ..
            })
        ));
        app.on_overlay_key(KeyEvent::new(
            KeyCode::Char('y'),
            crossterm::event::KeyModifiers::NONE,
        ));
        settle(&mut app, &mut rx).await;
        assert!(
            app.tabs[app.tab]
                .view
                .message()
                .is_some_and(|m| m.tone != crate::view::Tone::Error),
            "{:?}",
            app.tabs[app.tab].view
        );

        app.run_command(&format!(
            ":attach {} as other",
            dir.join("other.db").display()
        ));
        settle(&mut app, &mut rx).await;
        app.catalog.first();
        let mut found = false;
        for _ in 0..10 {
            found |= app.catalog.selection().is_some_and(|s| s.name == "other");
            app.catalog.move_by(1);
        }
        assert!(found, "the attached database is in the catalog");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
