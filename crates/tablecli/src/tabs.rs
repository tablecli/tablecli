//! Tabs: each tab owns an editor, its results and its running query.
//!
//! Query messages carry the tab id, so a query keeps streaming into its own
//! tab while the user looks at another one. A tab binds to the connection it
//! last ran against; switching to it re-selects that connection.

use tablecli_store::{SavedTab, connection_key};

use crate::app::{App, ConfirmAction, Outcome, Overlay, Running};
use crate::ui::catalog::SessionId;
use crate::ui::editor::Editor;
use crate::ui::results::Results;

/// Result sets kept per tab and run. Each is bounded by the row limit and
/// the memory cap, so this bounds a tab's total.
pub(crate) const MAX_RESULT_SETS: usize = 20;

/// One tab.
/// Closed tabs kept for reopening, per session (oldest dropped first).
const MAX_CLOSED_TABS: usize = 20;

/// What reopening a closed tab brings back.
#[derive(Debug, Clone)]
pub(crate) struct ClosedTab {
    name: String,
    text: String,
    session: Option<SessionId>,
    file: Option<std::path::PathBuf>,
}

#[derive(Debug)]
pub(crate) struct Tab {
    /// Stable id (survives reordering); routes query messages.
    pub(crate) id: u64,
    pub(crate) name: String,
    /// Connection the tab runs against.
    pub(crate) session: Option<SessionId>,
    pub(crate) editor: Editor,
    /// Result sets of the latest run, one per statement that returned rows
    /// (at least one, possibly empty). See [`MAX_RESULT_SETS`].
    sets: Vec<Results>,
    /// Index into `sets` of the one shown.
    active: usize,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) running: Option<Running>,
    /// Id of the tab's latest query run; older messages are ignored.
    pub(crate) run_id: u64,
    /// The `.sql` file this tab was opened from or saved to.
    pub(crate) file: Option<std::path::PathBuf>,
    /// The table its results come from, for keys (see `structure.rs`).
    pub(crate) source: Option<crate::structure::Source>,
    /// Where to put the cursor once the running query's rows are in.
    pub(crate) restore_cursor: Option<(usize, usize)>,
    /// The next run isn't recorded in history (a browse page).
    pub(crate) quiet: bool,
    /// An ER diagram shown instead of results (`:erd`), until a run.
    pub(crate) diagram: Option<crate::erd::DiagramView>,
    /// A diagram was already redrawn (or tried) from the text's
    /// `%% tablecli :erd` line this run, so it isn't asked again.
    pub(crate) diagram_tried: bool,
    /// The results pane's message (an error, a notice) when it has no
    /// grid: first line shown, and (lines, visible lines) at the last frame.
    pub(crate) message_scroll: usize,
    pub(crate) message_size: (usize, usize),
}

impl Tab {
    fn new(
        id: u64,
        name: String,
        session: Option<SessionId>,
        theme: &crate::ui::theme::Theme,
    ) -> Self {
        Self {
            id,
            name,
            session,
            editor: Editor::new(theme),
            sets: vec![Results::default()],
            active: 0,
            outcome: None,
            running: None,
            run_id: 0,
            file: None,
            source: None,
            restore_cursor: None,
            quiet: false,
            diagram: None,
            diagram_tried: false,
            message_scroll: 0,
            message_size: (0, 0),
        }
    }

    /// The result set shown in the grid.
    pub(crate) fn results(&self) -> &Results {
        // `sets` is never empty (invariant kept by every method below).
        &self.sets[self.active]
    }

    /// Grid edits not yet applied, across the result sets.
    pub(crate) fn unapplied(&self) -> usize {
        self.sets.iter().map(|r| r.pending().count()).sum()
    }

    pub(crate) fn results_mut(&mut self) -> &mut Results {
        &mut self.sets[self.active]
    }

    /// All result sets of the latest run, and the index of the shown one.
    pub(crate) fn result_sets(&self) -> (&[Results], usize) {
        (&self.sets, self.active)
    }

    /// Forgets every result set (a new run starts).
    pub(crate) fn clear_results(&mut self) {
        self.diagram = None;
        self.message_scroll = 0;
        let page = self.sets[self.active].page_size();
        self.sets = vec![Results::default()];
        self.sets[0].reset_keeping_page(page);
        self.active = 0;
    }

    /// Starts a new result set for statement `statement` and shows it. The
    /// first one reuses the empty set; past [`MAX_RESULT_SETS`] the oldest is
    /// dropped so a long script can't grow memory without bound.
    pub(crate) fn begin_result_set(
        &mut self,
        statement: usize,
        columns: Vec<tablecli_core::Column>,
    ) {
        let last = self.sets.len() - 1;
        if self.sets[last].has_result_set() {
            let page = self.sets[last].page_size();
            if self.sets.len() >= MAX_RESULT_SETS {
                self.sets.remove(0);
            }
            let mut fresh = Results::default();
            fresh.reset_keeping_page(page);
            self.sets.push(fresh);
        }
        self.active = self.sets.len() - 1;
        let set = &mut self.sets[self.active];
        set.set_columns(columns);
        set.statement = statement;
    }

    /// The set rows are streaming into: always the newest.
    pub(crate) fn streaming(&mut self) -> &mut Results {
        let last = self.sets.len() - 1;
        &mut self.sets[last]
    }

    /// Drops the newest set if it belongs to `statement` (it failed midway),
    /// keeping earlier statements' results.
    pub(crate) fn discard_partial(&mut self, statement: usize) {
        let last = self.sets.len() - 1;
        if self.sets[last].has_result_set() && self.sets[last].statement == statement {
            if self.sets.len() > 1 {
                self.sets.pop();
            } else {
                self.sets[0].reset();
            }
        }
        self.active = self.active.min(self.sets.len() - 1);
    }

    /// Whether any set of the latest run returned rows.
    pub(crate) fn any_result_set(&self) -> bool {
        self.sets.iter().any(Results::has_result_set)
    }

    /// Shows the next (`delta` 1) or previous (-1) result set; returns false
    /// when there is nowhere to go.
    pub(crate) fn switch_result(&mut self, delta: isize) -> bool {
        let n = self.sets.len() as isize;
        let next = self.active as isize + delta;
        if n < 2 || !(0..n).contains(&next) {
            return false;
        }
        self.active = next as usize;
        true
    }

    /// Shows result set `index`, if it exists.
    pub(crate) fn show_result(&mut self, index: usize) {
        if index < self.sets.len() {
            self.active = index;
        }
    }

    fn snapshot(&self, active: bool) -> SavedTab {
        let cursor = self.editor.textarea.cursor();
        SavedTab {
            name: self.name.clone(),
            sql: self.editor.text(),
            cursor: (cursor.0, cursor.1),
            active,
        }
    }
}

impl App {
    /// `state.db` key of a session.
    pub(crate) fn session_key(&self, id: SessionId) -> Option<String> {
        let s = self.sessions.get(id)?;
        Some(connection_key(
            s.profile_id.as_deref(),
            s.adapter.info().id,
            &s.values,
        ))
    }

    /// Restores the tabs saved for a session that just connected (once per
    /// run). Without saved tabs, unbound tabs adopt the session.
    pub(crate) fn restore_tabs(&mut self, id: SessionId) {
        let Some(key) = self.session_key(id) else {
            return;
        };
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        if s.tabs_restored {
            return;
        }
        s.tabs_restored = true;
        let saved = self
            .state
            .as_ref()
            .and_then(|db| db.load_tabs(&key).ok())
            .unwrap_or_default();
        if saved.is_empty() {
            for t in self.tabs.iter_mut().filter(|t| t.session.is_none()) {
                t.session = Some(id);
            }
            return;
        }
        // Replace a pristine placeholder tab rather than keeping it around.
        let placeholder = self.tabs.len() == 1
            && self.tabs[0].running.is_none()
            && self.tabs[0].editor.text().is_empty()
            && self.tabs[0].session.is_none_or(|s| s == id);
        if placeholder {
            self.tabs.clear();
        }
        let start = self.tabs.len();
        let mut active = start;
        for (i, st) in saved.iter().enumerate() {
            self.next_tab_id += 1;
            let mut tab = Tab::new(self.next_tab_id, st.name.clone(), Some(id), &self.theme);
            tab.editor.textarea.set_tab_length(self.tab_width);
            tab.editor.set_text(&st.sql);
            tab.editor
                .textarea
                .move_cursor(ratatui_textarea::CursorMove::Jump(
                    u16::try_from(st.cursor.0).unwrap_or(u16::MAX),
                    u16::try_from(st.cursor.1).unwrap_or(u16::MAX),
                ));
            if st.active {
                active = start + i;
            }
            self.tabs.push(tab);
        }
        self.saved_tabs.insert(key, saved);
        self.select_tab(active);
        self.status = Some(Outcome::Info(format!(
            "Restored {} tab{}",
            self.tabs.len() - start,
            if self.tabs.len() - start == 1 {
                ""
            } else {
                "s"
            }
        )));
    }

    /// Writes the tabs of every session restored this run, for the
    /// connections whose tabs changed since the last write.
    pub(crate) fn persist_tabs(&mut self) {
        let Some(db) = &self.state else {
            return;
        };
        let ids: Vec<SessionId> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.tabs_restored && !s.removed)
            .map(|(i, _)| i)
            .collect();
        for id in ids {
            let Some(key) = self.session_key(id) else {
                continue;
            };
            let tabs: Vec<SavedTab> = self
                .tabs
                .iter()
                .enumerate()
                .filter(|(_, t)| t.session == Some(id))
                .map(|(i, t)| t.snapshot(i == self.tab))
                .collect();
            if self.saved_tabs.get(&key) == Some(&tabs) {
                continue;
            }
            match db.save_tabs(&key, &tabs) {
                Ok(()) => {
                    self.saved_tabs.insert(key, tabs);
                }
                Err(e) => self.status = Some(Outcome::Error(format!("Could not save tabs: {e}"))),
            }
        }
    }

    /// Creates a tab bound to the active connection and switches to it.
    pub(crate) fn new_tab(&mut self, name: Option<String>) -> usize {
        self.next_tab_id += 1;
        let id = self.next_tab_id;
        let name = name.unwrap_or_else(|| format!("Query {id}"));
        let mut tab = Tab::new(id, name, self.active, &self.theme);
        tab.editor.textarea.set_tab_length(self.tab_width);
        self.tabs.push(tab);
        self.select_tab(self.tabs.len() - 1);
        // A new tab is for writing a query: start typing in it.
        if self.tabs.len() > 1 {
            self.set_focus(crate::app::Focus::Editor);
        }
        self.tabs.len() - 1
    }

    /// `U` / `:reopen`: brings back the last closed tab (its text, name,
    /// connection and file; not its results).
    pub(crate) fn reopen_tab(&mut self) {
        let Some(closed) = self.closed_tabs.pop() else {
            self.status = Some(crate::app::Outcome::Info("No closed tab to reopen".into()));
            return;
        };
        // An empty tab in the way (the one left after closing the last) is
        // replaced.
        let blank = self.tabs.len() == 1
            && self.tabs[0].editor.text().trim().is_empty()
            && !self.tabs[0].results().has_result_set();
        if blank {
            self.tabs.clear();
        }
        let i = self.new_tab(Some(closed.name.clone()));
        let tab = &mut self.tabs[i];
        tab.editor.set_text(&closed.text);
        tab.file = closed.file;
        if closed
            .session
            .is_some_and(|s| self.sessions.get(s).is_some_and(|s| !s.removed))
        {
            tab.session = closed.session;
            self.select_tab(i);
        }
        self.status = Some(crate::app::Outcome::Info(format!(
            "Reopened “{}” ({} more closed)",
            closed.name,
            self.closed_tabs.len()
        )));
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
        let unapplied = tab.unapplied();
        if tab.editor.text().trim().is_empty() && unapplied == 0 {
            self.close_tab(index);
        } else {
            let lost = match unapplied {
                0 => "Its query text is discarded.".to_owned(),
                n => format!("{} not applied will be lost.", changes(n)),
            };
            self.push_overlay(Overlay::Confirm {
                message: format!("Close \"{}\"? {lost}", tab.name),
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
        // Kept for `U` (reopen); empty tabs aren't worth reopening.
        let text = tab.editor.text();
        if !text.trim().is_empty() {
            self.closed_tabs.push(ClosedTab {
                name: tab.name.clone(),
                text,
                session: tab.session,
                file: tab.file.clone(),
            });
            if self.closed_tabs.len() > MAX_CLOSED_TABS {
                self.closed_tabs.remove(0);
            }
        }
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

/// "1 change" / "3 changes".
pub(crate) fn changes(n: usize) -> String {
    if n == 1 {
        "1 change".into()
    } else {
        format!("{n} changes")
    }
}

impl Tab {
    /// The results pane shows a message (no grid, no diagram).
    pub(crate) fn shows_message(&self) -> bool {
        self.diagram.is_none() && !self.results().has_result_set()
    }

    /// Scrolls the message by `dy` lines (kept inside it).
    pub(crate) fn scroll_message(&mut self, dy: isize) {
        let (lines, view) = self.message_size;
        let max = lines.saturating_sub(view);
        self.message_scroll = self.message_scroll.saturating_add_signed(dy).min(max);
    }
}

impl App {
    /// `'` or `:tabs`: every tab in a list, filtered as you type.
    pub(crate) fn open_tab_list(&mut self) {
        self.push_overlay(Overlay::TabList {
            query: String::new(),
            selected: self.tab,
        });
    }

    /// Tabs matching `query` (fuzzy, on `number:name`), best first; all,
    /// in order, when it's empty. Each is (index, label).
    pub(crate) fn tab_list(&self, query: &str) -> Vec<(usize, String)> {
        let mut hits: Vec<(i64, usize, String)> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let label = format!("{}:{}", i + 1, t.name);
                let score = if query.is_empty() {
                    Some(0)
                } else {
                    crate::fuzzy::score(query, &label)
                };
                score.map(|s| (s, i, label))
            })
            .collect();
        if !query.is_empty() {
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        hits.into_iter().map(|(_, i, l)| (i, l)).collect()
    }

    pub(crate) fn on_tab_list_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};
        let hits = match &self.overlay {
            Some(Overlay::TabList { query, .. }) => self.tab_list(query),
            _ => return,
        };
        let Some(Overlay::TabList { query, selected }) = &mut self.overlay else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let last = hits.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Down => *selected = (*selected + 1).min(last),
            KeyCode::Char('n') if ctrl => *selected = (*selected + 1).min(last),
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Char('p') if ctrl => *selected = selected.saturating_sub(1),
            KeyCode::PageDown => *selected = (*selected + 10).min(last),
            KeyCode::PageUp => *selected = selected.saturating_sub(10),
            KeyCode::Enter => {
                let pick = hits.get(*selected).map(|h| h.0);
                self.close_overlay();
                if let Some(i) = pick {
                    self.select_tab(i);
                }
            }
            _ => {
                if crate::keys::edit_line(query, &key) {
                    *selected = 0;
                }
            }
        }
    }

    pub(crate) fn click_tab_list(&mut self, i: usize) {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        if let Some(Overlay::TabList { selected, .. }) = &mut self.overlay {
            *selected = i;
        }
        self.on_tab_list_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
}
