//! Saved queries: `:save name` keeps the editor's text under a name in
//! `state.db`; `L` lists them (type to filter), Enter opens one in a new
//! tab, `Ctrl+D` deletes (after asking). Unlike history, they are named and
//! kept until deleted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tablecli_store::SavedQuery;

use crate::app::{App, ConfirmAction, Focus, Outcome, Overlay};

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl App {
    /// `:save name`: the editor's text (an existing name is replaced).
    pub(crate) fn save_query(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.status = Some(Outcome::Error("Name it: :save monthly report".into()));
            return;
        }
        let sql = self.tabs[self.tab].editor.text();
        if sql.trim().is_empty() {
            self.status = Some(Outcome::Error("The editor is empty".into()));
            return;
        }
        // In a project, queries are files to share: .tablecli/queries/.
        if let Some(project) = &self.project {
            self.status = Some(match crate::project::save_query(&project.dir, name, &sql) {
                Ok(path) => Outcome::Info(format!(
                    "Saved as {} (L lists saved queries)",
                    path.strip_prefix(project.dir.parent().unwrap_or(&project.dir))
                        .unwrap_or(&path)
                        .display()
                )),
                Err(e) => Outcome::Error(format!("Could not save: {e}")),
            });
            return;
        }
        let Some(db) = &self.state else {
            self.status = Some(Outcome::Error(
                "Saving needs state.db, which is unavailable".into(),
            ));
            return;
        };
        let session = self.tabs[self.tab]
            .session
            .or(self.active)
            .and_then(|id| self.sessions.get(id));
        let query = SavedQuery {
            name: name.to_owned(),
            sql: sql.trim_end().to_owned(),
            adapter: session.map(|s| s.adapter.info().id.to_owned()),
            connection: session.map(|s| s.label.clone()),
            saved_at: now(),
        };
        self.status = Some(match db.save_query(&query) {
            Ok(()) => Outcome::Info(format!("Saved as “{name}” (L lists saved queries)")),
            Err(e) => Outcome::Error(format!("Could not save: {e}")),
        });
    }

    fn saved_matches(&mut self, filter: &str) -> Vec<SavedQuery> {
        // The project's files first, then the user's own.
        let mut items = self
            .project
            .as_ref()
            .map(|p| crate::project::queries(&p.dir, filter))
            .unwrap_or_default();
        let Some(db) = &self.state else {
            return items;
        };
        match db.saved_queries(filter) {
            Ok(own) => items.extend(own),
            Err(e) => self.status = Some(Outcome::Error(format!("Saved queries: {e}"))),
        }
        items
    }

    /// `L`: the saved queries.
    pub(crate) fn open_saved(&mut self) {
        let items = self.saved_matches("");
        self.push_overlay(Overlay::Saved {
            items,
            filter: String::new(),
            selected: 0,
        });
    }

    pub(crate) fn on_saved_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Saved {
            items,
            filter,
            selected,
        }) = &mut self.overlay
        else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Down => *selected = (*selected + 1).min(items.len().saturating_sub(1)),
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let Some(q) = items.get(*selected).cloned() else {
                    return;
                };
                self.dismiss_overlays();
                self.new_tab(Some(q.name.clone()));
                self.tabs[self.tab].editor.set_text(&q.sql);
                self.set_focus(Focus::Editor);
            }
            KeyCode::Char('d') if ctrl => {
                if let Some(q) = items.get(*selected) {
                    let name = q.name.clone();
                    self.push_overlay(Overlay::Confirm {
                        message: format!("Delete the saved query “{name}”?"),
                        action: ConfirmAction::DeleteSavedQuery(name),
                    });
                }
            }
            _ => {
                if crate::keys::edit_line(filter, &key) {
                    let f = filter.clone();
                    let new_items = self.saved_matches(&f);
                    if let Some(Overlay::Saved {
                        items, selected, ..
                    }) = &mut self.overlay
                    {
                        *items = new_items;
                        *selected = 0;
                    }
                }
            }
        }
    }

    pub(crate) fn delete_saved_query(&mut self, name: &str) {
        let in_project = self
            .project
            .as_ref()
            .map(|p| crate::project::delete_query(&p.dir, name));
        if let Some(result) = &in_project {
            match result {
                Ok(true) => {
                    self.status = Some(Outcome::Info(format!("Deleted “{name}”")));
                    self.refresh_saved_list();
                    return;
                }
                Ok(false) => {}
                Err(e) => {
                    self.status = Some(Outcome::Error(format!("Could not delete: {e}")));
                    return;
                }
            }
        }
        let Some(db) = &self.state else {
            return;
        };
        self.status = Some(match db.delete_saved_query(name) {
            Ok(()) => Outcome::Info(format!("Deleted “{name}”")),
            Err(e) => Outcome::Error(format!("Could not delete: {e}")),
        });
        self.refresh_saved_list();
    }

    /// Reloads the saved-query list underneath, if it is open.
    fn refresh_saved_list(&mut self) {
        let filter = match &self.overlay {
            Some(Overlay::Saved { filter, .. }) => Some(filter.clone()),
            _ => None,
        };
        if let Some(f) = filter {
            let new_items = self.saved_matches(&f);
            if let Some(Overlay::Saved {
                items, selected, ..
            }) = &mut self.overlay
            {
                *selected = (*selected).min(new_items.len().saturating_sub(1));
                *items = new_items;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    use crate::app::{App, Overlay};

    #[test]
    fn save_list_open_and_delete() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
        app.dismiss_overlays();
        app.tabs[0].editor.set_text("select * from orders");
        app.run_command(":save monthly orders");
        app.tabs[0].editor.set_text("select 1");
        app.run_command(":save ping");
        let key = |app: &mut App, code: KeyCode, mods: KeyModifiers| {
            app.on_event(Event::Key(KeyEvent::new(code, mods)));
        };
        app.open_saved();
        let Some(Overlay::Saved { items, .. }) = &app.overlay else {
            panic!("list expected");
        };
        assert_eq!(items.len(), 2);
        // Filter, then open in a new tab.
        for c in "month".chars() {
            key(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
        }
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[app.tab].name, "monthly orders");
        assert_eq!(app.tabs[app.tab].editor.text(), "select * from orders");
        // Ctrl+D asks, y deletes.
        app.open_saved();
        key(&mut app, KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert!(matches!(app.overlay, Some(Overlay::Confirm { .. })));
        key(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
        let Some(Overlay::Saved { items, .. }) = &app.overlay else {
            panic!("list again: {:?}", app.overlay);
        };
        assert_eq!(
            items.iter().map(|q| q.name.as_str()).collect::<Vec<_>>(),
            ["ping"]
        );
    }
}
