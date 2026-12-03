//! Hiding and reordering columns of the grid: `x` hides the cursor's
//! column, `X` lists the columns in display order (Space shows or hides,
//! `a` shows all, `K`/`J` or Shift+↑/↓ move one, `R` restores the order).
//! For a table's rows both are remembered per connection and table in
//! `state.db`, and applied whenever that table is shown again.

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
        let Some(src) = tab.source.as_ref().filter(|s| s.shows(tab.results())) else {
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
        let order = self
            .state
            .as_ref()
            .and_then(|db| db.column_order(&key).ok())
            .unwrap_or_default();
        if !order.is_empty() {
            self.tabs[ti].streaming().set_order_named(&order);
        }
    }

    fn save_order(&mut self) {
        let Some(key) = self.hidden_key() else {
            return;
        };
        let names = self.tabs[self.tab]
            .results()
            .custom_order()
            .unwrap_or_default();
        if let Some(db) = &self.state
            && let Err(e) = db.set_column_order(&key, &names)
        {
            self.status = Some(Outcome::Error(format!("Could not remember columns: {e}")));
        }
    }

    /// `F`: sizes the cursor's column to its widest value, or gives it back
    /// to the automatic width.
    pub(crate) fn fit_column(&mut self) {
        let r = self.tabs[self.tab].results_mut();
        let Some(name) = r.selected_column().map(|c| c.name.clone()) else {
            return;
        };
        let message = if r.fit_column() {
            format!("{name} fits its widest value (F again: automatic width)")
        } else {
            format!("{name} has its automatic width again")
        };
        self.status = Some(Outcome::Info(message));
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
        let shift = key
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT);
        let r = self.tabs[self.tab].results_mut();
        let n = r.columns().len();
        match key.code {
            KeyCode::Esc | KeyCode::Enter => self.close_overlay(),
            KeyCode::Down | KeyCode::Char('j') if !shift => {
                *selected = (*selected + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') if !shift => *selected = selected.saturating_sub(1),
            KeyCode::Char(' ') => {
                let pos = *selected;
                let hidden = r.column_visibility().get(pos).is_some_and(|(_, h)| *h);
                r.set_hidden(r.column_at(pos), !hidden);
                self.save_hidden();
            }
            // Move the selected column up (left) or down (right).
            KeyCode::Char('K') | KeyCode::Up => {
                *selected = r.move_column(*selected, -1);
                self.save_order();
            }
            KeyCode::Char('J') | KeyCode::Down => {
                *selected = r.move_column(*selected, 1);
                self.save_order();
            }
            KeyCode::Char('R') => {
                r.set_order_named(&[]);
                self.save_order();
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

        // Reorder: move c to the front, then a one place right.
        key(&mut app, KeyCode::Char('X'));
        for _ in 0..2 {
            key(&mut app, KeyCode::Char('j'));
        }
        key(&mut app, KeyCode::Char('K'));
        key(&mut app, KeyCode::Char('K'));
        let names = |app: &App| {
            app.tabs[0]
                .results()
                .column_visibility()
                .into_iter()
                .map(|(n, _)| n)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&app), ["c", "a", "b"]);
        app.on_event(Event::Key(KeyEvent::new(
            KeyCode::Down,
            KeyModifiers::SHIFT,
        )));
        assert_eq!(names(&app), ["a", "c", "b"], "Shift+Down moves it back");
        key(&mut app, KeyCode::Enter);
        // The grid follows: moving right from the first column visits c,
        // and a copied block is in display order.
        let r = app.tabs[0].results_mut();
        r.first_col();
        assert_eq!(r.cursor_col(), 0, "a first");
        r.move_by(0, 1);
        assert_eq!(r.cursor_col(), 2, "then c");
        r.select_all();
        let (cols, rows) = r.selected_block();
        assert_eq!(
            cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["a", "c", "b"]
        );
        assert_eq!(&*rows[0], &[Value::Int(1), Value::Int(3), Value::Int(2)]);
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char('X'));
        key(&mut app, KeyCode::Char('R'));
        assert_eq!(names(&app), ["a", "b", "c"], "R restores the order");
    }

    /// Hidden columns of a table come back when the table is opened again.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn hidden_columns_are_remembered_per_table() {
        use crate::test_support::settle;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        let session = app.active.expect("connected");
        app.run(vec!["create table t(a int, b int, c int)".into()]);
        settle(&mut app, &mut rx).await;
        let t = tablecli_core::ObjectPath::root()
            .child(tablecli_core::ObjectKind::Database, "main")
            .child(tablecli_core::ObjectKind::Table, "t");
        app.open_path_in_tab(session, t.clone(), "t".into());
        settle(&mut app, &mut rx).await;
        app.on_event(Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
        )));
        assert_eq!(app.tabs[app.tab].results().hidden_names(), ["a"]);
        // And an order: c first.
        app.open_columns();
        if let Some(Overlay::Columns { selected }) = &mut app.overlay {
            *selected = 2;
        }
        for _ in 0..2 {
            app.on_event(Event::Key(KeyEvent::new(
                KeyCode::Char('K'),
                KeyModifiers::SHIFT,
            )));
        }
        app.close_overlay();
        app.open_path_in_tab(session, t, "t again".into());
        settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs[app.tab].name, "t again");
        let r = app.tabs[app.tab].results();
        assert_eq!(r.hidden_names(), ["a"]);
        assert_eq!(
            r.custom_order(),
            Some(vec!["c".into(), "a".into(), "b".into()])
        );
    }
}
