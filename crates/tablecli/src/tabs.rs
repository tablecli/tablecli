//! Tabs: each tab owns an editor, its results and its running query.
//!
//! Query messages carry the tab id, so a query keeps streaming into its own
//! tab while the user looks at another one. A tab binds to the connection it
//! last ran against; switching to it re-selects that connection.

use crate::app::{App, ConfirmAction, Outcome, Overlay, Running};
use crate::ui::catalog::SessionId;
use crate::ui::editor::Editor;
use crate::ui::results::Results;

/// One tab.
#[derive(Debug)]
pub(crate) struct Tab {
    /// Stable id (survives reordering); routes query messages.
    pub(crate) id: u64,
    pub(crate) name: String,
    /// Connection the tab runs against.
    pub(crate) session: Option<SessionId>,
    pub(crate) editor: Editor,
    pub(crate) results: Results,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) running: Option<Running>,
    /// Id of the tab's latest query run; older messages are ignored.
    pub(crate) run_id: u64,
}

impl App {
    /// Creates a tab bound to the active connection and switches to it.
    pub(crate) fn new_tab(&mut self, name: Option<String>) -> usize {
        self.next_tab_id += 1;
        let id = self.next_tab_id;
        let name = name.unwrap_or_else(|| format!("Query {id}"));
        let tab = Tab {
            id,
            name,
            session: self.active,
            editor: Editor::new(&self.theme),
            results: Results::default(),
            outcome: None,
            running: None,
            run_id: 0,
        };
        self.tabs.push(tab);
        self.select_tab(self.tabs.len() - 1);
        // A new tab is for writing a query: start typing in it.
        if self.tabs.len() > 1 {
            self.set_focus(crate::app::Focus::Editor);
        }
        self.tabs.len() - 1
    }

    /// Switches to tab `index` (clamped) and its connection.
    pub(crate) fn select_tab(&mut self, index: usize) {
        if self.tabs.is_empty() {
            return;
        }
        self.tab = index.min(self.tabs.len() - 1);
        if let Some(session) = self.tabs[self.tab].session
            && self.sessions.get(session).is_some_and(|s| !s.removed)
        {
            self.active = Some(session);
            self.catalog.select_session(session);
        }
    }

    pub(crate) fn next_tab(&mut self) {
        let n = self.tabs.len();
        self.select_tab((self.tab + 1) % n);
    }

    pub(crate) fn prev_tab(&mut self) {
        let n = self.tabs.len();
        self.select_tab((self.tab + n - 1) % n);
    }

    /// Asks before closing a tab that holds text; closes empty ones at once.
    pub(crate) fn request_close_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.editor.text().trim().is_empty() {
            self.close_tab(index);
        } else {
            self.overlay = Some(Overlay::Confirm {
                message: format!("Close \"{}\"? Its query text is discarded.", tab.name),
                action: ConfirmAction::CloseTab(tab.id),
            });
        }
    }

    /// Closes the tab with `id`. There is always at least one tab.
    pub(crate) fn close_tab_id(&mut self, id: u64) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.close_tab(i);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        // Stop a query that would otherwise stream into nowhere.
        if let Some(c) = tab.running.and_then(|r| r.canceller) {
            tokio::spawn(async move {
                let _ = c.cancel().await;
            });
        }
        if self.tabs.is_empty() {
            self.new_tab(None);
        } else {
            let next = if index <= self.tab {
                self.tab.saturating_sub(1)
            } else {
                self.tab
            };
            self.select_tab(next);
        }
    }

    /// Index of the tab with `id`.
    pub(crate) fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
}
