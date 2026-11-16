//! Hiding columns of the grid: `x` hides the cursor's column, `X` lists the
//! columns to show or hide (Space toggles, `a` shows all). For a table's
//! rows the choice is remembered per connection and table in `state.db`,
//! and applied whenever that table is shown again.

use crossterm::event::{KeyCode, KeyEvent};

use crate::app::{App, Outcome, Overlay};

impl App {
    /// Where the current tab's hidden columns are remembered: its
    /// connection and table, when the result is a table's rows.
    fn hidden_key(&self) -> Option<String> {
        let src = self.result_source()?;
        Some(format!("{}/{}", self.session_key(src.session)?, src.path))
    }

    fn save_hidden(&mut self) {
        let Some(key) = self.hidden_key() else {
            return;
        };
        let names = self.tabs[self.tab].results().hidden_names();
        if let Some(db) = &self.state
            && let Err(e) = db.set_hidden_columns(&key, &names)
        {
            self.status = Some(Outcome::Error(format!("Could not remember columns: {e}")));
        }
    }

    /// Hides the remembered columns of tab `ti`'s result, if it shows a
    /// table (called when its columns arrive).
    pub(crate) fn apply_hidden(&mut self, ti: usize) {
        let tab = &self.tabs[ti];
        let Some(src) = tab
            .source
            .as_ref()
            .filter(|s| tab.results().sql.trim() == s.sql)
        else {
            return;
        };
        let Some(key) = self
            .session_key(src.session)
            .map(|k| format!("{k}/{}", src.path))
        else {
            return;
        };
        let names = self
            .state
            .as_ref()
            .and_then(|db| db.hidden_columns(&key).ok())
            .unwrap_or_default();
        if !names.is_empty() {
            self.tabs[ti].streaming().hide_named(&names);
        }
    }

    /// `x`: hide the cursor's column.
    pub(crate) fn hide_column(&mut self) {
        let r = self.tabs[self.tab].results_mut();
        let col = r.cursor_col();
        let Some(name) = r.columns().get(col).map(|c| c.name.clone()) else {
            return;
        };
        r.set_hidden(col, true);
        if r.hidden_names().contains(&name) {
            self.status = Some(Outcome::Info(format!("Hid {name} (X shows it again)")));
            self.save_hidden();
        } else {
            self.status = Some(Outcome::Error("The last column can't be hidden".into()));
        }
    }

    /// `X`: the column picker.
    pub(crate) fn open_columns(&mut self) {
        if !self.tabs[self.tab].results().has_result_set() {
            return;
        }
        self.push_overlay(Overlay::Columns { selected: 0 });
    }

    pub(crate) fn on_columns_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Columns { selected }) = &mut self.overlay else {
            return;
        };
        let r = self.tabs[self.tab].results_mut();
        let n = r.columns().len();
        match key.code {
            KeyCode::Esc | KeyCode::Enter => self.close_overlay(),
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Char(' ') => {
                let col = *selected;
                let hidden = r.column_visibility().get(col).is_some_and(|(_, h)| *h);
                r.set_hidden(col, !hidden);
                self.save_hidden();
            }
            KeyCode::Char('a') => {
                for col in 0..n {
                    r.set_hidden(col, false);
                }
                self.save_hidden();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tablecli_core::{Column, Value};

    use crate::app::{App, Focus, Overlay};

    #[test]
    fn hide_and_show_columns() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        let tab = &mut app.tabs[0];
        tab.begin_result_set(
            0,
            ["a", "b", "c"]
                .iter()
                .map(|n| Column::new(*n, "int"))
                .collect(),
        );
        tab.streaming().append(vec![
            vec![Value::Int(1), Value::Int(2), Value::Int(3)].into(),
        ]);
        app.focus = Focus::Results;
        let key = |app: &mut App, code| {
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        };
        key(&mut app, KeyCode::Char('l'));
        key(&mut app, KeyCode::Char('x'));
        let r = app.tabs[0].results();
        assert_eq!(r.hidden_names(), ["b"]);
        assert_eq!(r.cursor_col(), 2, "moved to the next visible column");
        key(&mut app, KeyCode::Char('h'));
        assert_eq!(app.tabs[0].results().cursor_col(), 0, "steps over b");
        // Copying a block leaves b out.
        let (cols, _) = {
            let r = app.tabs[0].results_mut();
            r.select_all();
            r.selected_block()
        };
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["a", "c"]
        );
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char('X'));
        assert!(matches!(app.overlay, Some(Overlay::Columns { .. })));
        key(&mut app, KeyCode::Char('a'));
        key(&mut app, KeyCode::Enter);
        assert!(app.tabs[0].results().hidden_names().is_empty());
    }

    /// Hidden columns of a table come back when the table is opened again.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn hidden_columns_are_remembered_per_table() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
        let pump = async |app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<_>| {
            while let Ok(Some(msg)) =
                tokio::time::timeout(std::time::Duration::from_millis(300), rx.recv()).await
            {
                app.on_msg(msg);
            }
        };
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        pump(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let session = app.active.expect("connected");
        app.run(vec!["create table t(a int, b int, c int)".into()]);
        pump(&mut app, &mut rx).await;
        let t = tablecli_core::ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, "main")
            .child(tablecli_core::ObjectKind::Table, "t");
        app.open_path_in_tab(session, t.clone(), "t".into());
        pump(&mut app, &mut rx).await;
        app.on_event(Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
        )));
        assert_eq!(app.tabs[app.tab].results().hidden_names(), ["a"]);
        app.open_path_in_tab(session, t, "t again".into());
        pump(&mut app, &mut rx).await;
        assert_eq!(app.tabs[app.tab].name, "t again");
        assert_eq!(app.tabs[app.tab].results().hidden_names(), ["a"]);
    }
}
