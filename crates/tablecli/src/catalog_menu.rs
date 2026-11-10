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
        }
    }
}

/// The `DROP` statement keyword for a kind, if tablecli offers to drop it.
fn drop_keyword(kind: ObjectKind) -> Option<&'static str> {
    match kind {
        ObjectKind::Table => Some("TABLE"),
        ObjectKind::View => Some("VIEW"),
        ObjectKind::MaterializedView => Some("MATERIALIZED VIEW"),
        _ => None,
    }
}

impl App {
    /// The actions available for the selected catalog entry.
    pub(crate) fn catalog_menu_actions(&self) -> Vec<MenuAction> {
        let Some(sel) = self.catalog.selection() else {
            return Vec::new();
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return Vec::new();
        };
        let info = session.adapter.info();
        let relation = sel.kind.is_some_and(ObjectKind::is_relation);
        let named = !matches!(sel.kind, Some(ObjectKind::Folder) | None);
        let mut actions = Vec::new();
        if relation {
            actions.extend([MenuAction::Open, MenuAction::Preview]);
            if sel.kind != Some(ObjectKind::Collection) {
                actions.push(MenuAction::Structure);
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
        actions.push(MenuAction::Refresh);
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
        use crossterm::event::KeyModifiers;
        use std::time::Duration;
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
        async fn pump(
            app: &mut App,
            rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::app::Msg>,
        ) {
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
        // Walk the tree down to `t`, expanding as we go.
        app.catalog.first();
        for _ in 0..20 {
            if app.catalog.selection().is_some_and(|s| s.name == "t") {
                break;
            }
            if let Some(request) = app.catalog.expand() {
                app.spawn_load(request);
                pump(&mut app, &mut rx).await;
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
        pump(&mut app, &mut rx).await;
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
        pump(&mut app, &mut rx).await;
        assert!(
            !app.catalog.names(0).iter().any(|(_, n, _)| *n == "t"),
            "the catalog refreshes after the drop"
        );

        // Read-only connections don't offer it.
        app.read_only = true;
        assert!(!app.catalog_menu_actions().contains(&MenuAction::Drop));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
