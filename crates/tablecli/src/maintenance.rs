//! Maintenance actions (milestone 28.5): the database's, listed on the
//! dashboard's Maintenance page, and a table's or a materialized view's,
//! from its catalog menu (**Maintenance…**). They are the adapter's data
//! (`tablecli_core::dashboard::Maintenance`): a name, what it does, what
//! it locks, the statement (the object's qualified, quoted name put in),
//! whether it can run inside a transaction.
//!
//! An action asks first, showing all of that, and then runs as a
//! statement of the user's **in a tab on the connection's own session**,
//! not on the dashboard's connection: it waits for its turn, can be
//! cancelled, shows its duration and what the server said, and is in the
//! history. It runs in a tab named Maintenance, reused while it is idle
//! (one more is opened when it is busy), so actions run one after another
//! don't pile up tabs, and each one's outcome stays in the history.
//!
//! None is offered in read-only mode: the list says so.

use crossterm::event::{KeyCode, KeyEvent};
use tablecli_core::dashboard::{ActionScope, Content, Maintenance};
use tablecli_core::{ObjectPath, Value};

use crate::app::{App, ConfirmAction, Focus, Msg, Outcome, Overlay, Work};
use crate::ui::catalog::SessionId;

/// An action as offered: the adapter's, and its statement for what it
/// works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) action: Maintenance,
    pub(crate) sql: String,
    /// The table or materialized view it works on, as the catalog names
    /// it; `None` for the database.
    pub(crate) object: Option<String>,
}

/// Why maintenance isn't offered on a read-only connection.
pub(crate) const READ_ONLY: &str =
    "Maintenance isn't offered in read-only mode: every action changes the database.";

/// Whether a value says yes (an `only_if` query's answer).
fn yes(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Int(i)) => *i != 0,
        Some(v) => matches!(v.to_string().as_str(), "t" | "true" | "1"),
        None => false,
    }
}

impl App {
    /// Why session `id` offers no maintenance: read-only.
    pub(crate) fn maintenance_refused(&self, id: SessionId) -> Option<&'static str> {
        let read_only =
            self.read_only || self.sessions.get(id).is_some_and(|s| s.read_only_option());
        read_only.then_some(READ_ONLY)
    }

    /// The dashboard's Maintenance page: its actions on the database, to
    /// pick one (`m`, `Enter`, a click on one).
    pub(crate) fn dashboard_maintenance(&mut self, pick: Option<usize>) {
        let Some(d) = self.tabs[self.tab].dashboard_shown() else {
            return;
        };
        let session = d.session;
        let entries = crate::ui::dashboard::database_actions(d)
            .into_iter()
            .map(|action| Entry {
                sql: action.statement.clone(),
                action,
                object: None,
            })
            .collect::<Vec<_>>();
        let on = self
            .sessions
            .get(session)
            .map(|s| s.label.clone())
            .unwrap_or_default();
        let why = self.maintenance_refused(session).map(str::to_owned);
        let entries = if why.is_some() { Vec::new() } else { entries };
        self.push_overlay(Overlay::Maintenance {
            session,
            on,
            entries,
            selected: 0,
            why: why.or_else(|| Some("No maintenance for this database".into())),
        });
        if let Some(i) = pick {
            self.pick_maintenance(i);
        }
    }

    /// **Maintenance…** on the selected table or materialized view.
    pub(crate) fn open_maintenance_for_selected(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        self.open_maintenance_for(sel.session, sel.path);
    }

    /// The actions for the table or materialized view at `path`: listed
    /// once read (from the dashboard's pages when it has them, else asked
    /// of the connection), each offered only where its condition holds.
    pub(crate) fn open_maintenance_for(&mut self, session: SessionId, path: ObjectPath) {
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        let dialect = s.adapter.info().dialect;
        let on = dialect
            .qualified_name(&path)
            .unwrap_or_else(|| path.last().map(|p| p.name.clone()).unwrap_or_default());
        let Some(scope) = path.last().and_then(|p| ActionScope::of(p.kind)) else {
            return;
        };
        let object = path.last().map(|p| p.name.clone());
        if let Some(why) = self.maintenance_refused(session) {
            self.push_overlay(Overlay::Maintenance {
                session,
                on,
                entries: Vec::new(),
                selected: 0,
                why: Some(why.to_owned()),
            });
            return;
        }
        let Some(conn) = s.conn.clone() else {
            self.status = Some(Outcome::Error(format!("{} is not connected", s.label)));
            return;
        };
        let known = self
            .tabs
            .iter()
            .filter_map(|t| t.dashboard.as_deref())
            .find(|d| d.session == session)
            .and_then(crate::dashboard::Dashboard::actions);
        let tx = self.tx.clone();
        self.status = Some(Outcome::Info(format!("Reading the maintenance of {on}…")));
        tokio::spawn(async move {
            let result = async {
                let actions = match known {
                    Some(a) => a,
                    None => conn
                        .dashboard()
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|d| {
                            d.pages
                                .into_iter()
                                .filter_map(|p| match p.content {
                                    Content::Actions(a) => Some(a),
                                    _ => None,
                                })
                                .flatten()
                                .collect()
                        })
                        .unwrap_or_default(),
                };
                let mut out = Vec::new();
                for action in actions.into_iter().filter(|a| a.scope == scope) {
                    if let Some(cond) = &action.only_if {
                        let sql = action.for_object(cond, dialect, &path)?;
                        let ok = tablecli_core::collect_rows(conn.as_ref(), &sql)
                            .await
                            .is_ok_and(|rows| yes(rows.first().and_then(|r| r.first())));
                        if !ok {
                            continue;
                        }
                    }
                    let sql = action.for_object(&action.statement, dialect, &path)?;
                    out.push(Entry {
                        action,
                        sql,
                        object: object.clone(),
                    });
                }
                Ok(out)
            }
            .await;
            let _ = tx.send(Msg::Maintenance {
                session,
                on,
                result,
            });
        });
    }

    pub(crate) fn on_maintenance_listed(
        &mut self,
        session: SessionId,
        on: String,
        result: Result<Vec<Entry>, String>,
    ) {
        match result {
            Ok(entries) => {
                self.status = None;
                let why = Some(format!("No maintenance for {on}"));
                self.push_overlay(Overlay::Maintenance {
                    session,
                    on,
                    entries,
                    selected: 0,
                    why,
                });
            }
            Err(e) => self.status = Some(Outcome::Error(format!("Maintenance of {on}: {e}"))),
        }
    }

    pub(crate) fn on_maintenance_key(&mut self, key: KeyEvent) {
        let Some(Overlay::Maintenance {
            entries, selected, ..
        }) = &mut self.overlay
        else {
            return;
        };
        let n = entries.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_overlay(),
            KeyCode::Down | KeyCode::Char('j') => {
                *selected = (*selected + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let i = *selected;
                self.pick_maintenance(i);
            }
            KeyCode::Char(c @ '1'..='9') => self.pick_maintenance(c as usize - '1' as usize),
            _ => {}
        }
    }

    /// Entry `i` of the open list: says why it can't run, or asks first.
    pub(crate) fn pick_maintenance(&mut self, i: usize) {
        let Some(Overlay::Maintenance {
            session, entries, ..
        }) = &self.overlay
        else {
            return;
        };
        let session = *session;
        let Some(entry) = entries.get(i).cloned() else {
            return;
        };
        self.close_overlay();
        if let Some(why) = self.maintenance_refused(session) {
            self.status = Some(Outcome::Error(why.into()));
            return;
        }
        if entry.action.outside_transaction && self.tx_state(session).open {
            self.status = Some(Outcome::Error(format!(
                "Not run: {} can't run inside a transaction, and one is open on this \
                 connection. Commit or roll back first (:commit, :rollback)",
                entry.action.name
            )));
            return;
        }
        let Some(s) = self.sessions.get(session) else {
            return;
        };
        let a = &entry.action;
        // Wrapped: the dialog cuts what is wider than the screen.
        let w = |t: &str| crate::ui::dashboard::wrap(t, 70).join("\n");
        let mut message = format!(
            "{}{} on {}?\n{}\n{}\n\n  {}",
            a.name,
            entry
                .object
                .as_deref()
                .map(|o| format!(" “{o}”"))
                .unwrap_or_default(),
            s.label,
            w(&a.about),
            w(&format!("Locks: {}", a.locks)),
            crate::messages::harmless(&entry.sql)
        );
        if a.outside_transaction {
            message.push_str("\n\nIt runs outside a transaction: it can't be rolled back.");
        }
        if let Some(why) = crate::protect::needs_confirmation(
            &s.values,
            s.adapter.info().dialect,
            std::slice::from_ref(&entry.sql),
        ) {
            message.push_str(&format!("\n\nThis connection asks before writes:\n{why}"));
        }
        self.push_overlay(Overlay::Confirm {
            message: crate::messages::harmless(&message),
            action: ConfirmAction::Maintenance {
                session,
                entry: Box::new(entry),
            },
        });
    }

    /// Runs a confirmed action in a Maintenance tab on `session`: the one
    /// open if it is idle, else a new one.
    pub(crate) fn run_maintenance(&mut self, session: SessionId, entry: &Entry) {
        let idle = self
            .tabs
            .iter()
            .position(|t| t.maintenance && t.session == Some(session) && t.running.is_none());
        let ti = match idle {
            Some(ti) => ti,
            None => {
                let ti = self.new_tab(Some("Maintenance".into()));
                self.tabs[ti].maintenance = true;
                ti
            }
        };
        self.tabs[ti].session = Some(session);
        self.select_tab(ti);
        self.tabs[ti].editor.set_text(&entry.sql);
        self.set_focus(Focus::Results);
        let statements = vec![entry.sql.clone()];
        self.run_work(if entry.action.outside_transaction {
            Work::Outside(statements)
        } else {
            Work::Statements(statements)
        });
    }
}
