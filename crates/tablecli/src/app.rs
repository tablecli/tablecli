//! Application state and update logic (Elm-style).
//!
//! Terminal events and background-task messages ([`Msg`]) are the only inputs.
//! Handlers mutate state and may spawn tasks; tasks report back through the
//! message channel. Rendering lives in `ui` and only reads state.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use tablecli_core::{
    Adapter, Canceller, CatalogEntry, ConnectConfig, Connection, Error, ExecSummary, ObjectKind,
    ObjectPath, ParsedTarget, ResultEvent, RowSink,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::terminal;
use crate::ui::catalog::{Catalog, LoadRequest, SessionId};
use crate::ui::editor::Editor;
use crate::ui::results::Results;
use crate::ui::theme::Theme;

/// Which pane receives keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    Catalog,
    Editor,
    Results,
}

impl Focus {
    fn next(self, catalog_visible: bool) -> Self {
        match self {
            Self::Catalog => Self::Editor,
            Self::Editor => Self::Results,
            Self::Results if catalog_visible => Self::Catalog,
            Self::Results => Self::Editor,
        }
    }
}

/// An open connection.
pub(crate) struct Session {
    pub(crate) adapter: &'static dyn Adapter,
    pub(crate) conn: Arc<dyn Connection>,
    pub(crate) label: String,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("adapter", &self.adapter.info().id)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Messages from background tasks.
#[derive(Debug)]
pub(crate) enum Msg {
    Connected(Result<Session, String>),
    Query {
        run: u64,
        msg: QueryMsg,
    },
    CatalogLoaded {
        session: SessionId,
        path: ObjectPath,
        result: Result<Vec<CatalogEntry>, String>,
    },
    Ddl {
        title: String,
        result: Result<Option<String>, String>,
    },
}

#[derive(Debug)]
pub(crate) enum QueryMsg {
    Started {
        index: usize,
    },
    Event(ResultEvent),
    StatementDone {
        index: usize,
        result: Result<ExecSummary, Error>,
        elapsed: Duration,
    },
    Finished,
}

/// Modal overlays drawn above the panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Overlay {
    Help,
    Cell {
        title: String,
        text: String,
        scroll: u16,
    },
}

/// A running batch of statements.
#[derive(Debug)]
pub(crate) struct Running {
    pub(crate) started: Instant,
    pub(crate) canceller: Option<Canceller>,
    pub(crate) total: usize,
    pub(crate) current: usize,
    session: SessionId,
    /// A statement without a result set ran (DDL/DML): refresh the catalog.
    schema_changed: bool,
}

/// Outcome line shown in the results pane when there is no grid to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Info(String),
    Error(String),
}

/// Screen areas from the last render, for mouse hit-testing.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Areas {
    pub(crate) catalog: Rect,
    pub(crate) editor: Rect,
    pub(crate) results: Rect,
}

#[derive(Debug)]
pub(crate) struct App {
    tx: UnboundedSender<Msg>,
    pub(crate) theme: Theme,
    pub(crate) focus: Focus,
    pub(crate) show_catalog: bool,
    pub(crate) overlay: Option<Overlay>,
    pub(crate) sessions: Vec<Session>,
    /// Session queries run against.
    pub(crate) active: Option<SessionId>,
    pub(crate) catalog: Catalog,
    pub(crate) connecting: Option<String>,
    pub(crate) editor: Editor,
    pub(crate) results: Results,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) running: Option<Running>,
    pub(crate) status: Option<Outcome>,
    pub(crate) areas: Areas,
    limit: Option<u64>,
    run_id: u64,
    pub(crate) should_quit: bool,
}

impl App {
    pub(crate) fn new(tx: UnboundedSender<Msg>, limit: Option<u64>) -> Self {
        let theme = Theme::default();
        Self {
            tx,
            editor: Editor::new(&theme),
            theme,
            focus: Focus::Editor,
            show_catalog: true,
            overlay: None,
            sessions: Vec::new(),
            active: None,
            catalog: Catalog::default(),
            connecting: None,
            results: Results::default(),
            outcome: None,
            running: None,
            status: None,
            areas: Areas::default(),
            limit,
            run_id: 0,
            should_quit: false,
        }
    }

    /// The session queries run against.
    pub(crate) fn session(&self) -> Option<&Session> {
        self.sessions.get(self.active?)
    }

    /// Whether a periodic redraw is needed (elapsed-time counter).
    pub(crate) fn is_busy(&self) -> bool {
        self.running.is_some() || self.connecting.is_some()
    }

    // ----- connecting ---------------------------------------------------------

    /// Connects in the background; the result arrives as [`Msg::Connected`].
    pub(crate) fn connect(&mut self, adapter: &'static dyn Adapter, target: ParsedTarget) {
        let label = adapter.describe(&target.values);
        self.connecting = Some(label.clone());
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = async {
                let config = ConnectConfig::new(adapter.options(), target.values, target.secrets)?;
                adapter.connect(config).await
            }
            .await
            .map(|conn| Session {
                adapter,
                conn,
                label,
            })
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Connected(result));
        });
    }

    // ----- messages -----------------------------------------------------------

    pub(crate) fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Connected(result) => {
                self.connecting = None;
                match result {
                    Ok(session) => {
                        self.status = Some(Outcome::Info(format!(
                            "Connected to {} ({})",
                            session.label,
                            session.adapter.info().name
                        )));
                        let id = self.sessions.len();
                        let request = self.catalog.add_session(
                            id,
                            session.label.clone(),
                            session.adapter.info().id.to_owned(),
                        );
                        self.sessions.push(session);
                        self.active = Some(id);
                        self.spawn_load(request);
                    }
                    Err(e) => self.status = Some(Outcome::Error(e)),
                }
            }
            Msg::Query { run, msg } if run == self.run_id => self.on_query_msg(msg),
            Msg::Query { .. } => {} // stale message from a previous run
            Msg::CatalogLoaded {
                session,
                path,
                result,
            } => {
                for request in self.catalog.loaded(session, &path, result) {
                    self.spawn_load(request);
                }
            }
            Msg::Ddl { title, result } => match result {
                Ok(Some(text)) => {
                    self.overlay = Some(Overlay::Cell {
                        title,
                        text,
                        scroll: 0,
                    });
                }
                Ok(None) => {
                    self.status = Some(Outcome::Error(format!(
                        "No definition available for {title}"
                    )));
                }
                Err(e) => self.status = Some(Outcome::Error(e)),
            },
        }
    }

    /// Loads catalog children in the background.
    fn spawn_load(&self, request: LoadRequest) {
        let Some(session) = self.sessions.get(request.session) else {
            return;
        };
        let conn = session.conn.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = conn
                .children(&request.path)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::CatalogLoaded {
                session: request.session,
                path: request.path,
                result,
            });
        });
    }

    fn on_query_msg(&mut self, msg: QueryMsg) {
        match msg {
            QueryMsg::Started { index } => {
                if let Some(r) = &mut self.running {
                    r.current = index;
                }
            }
            QueryMsg::Event(ResultEvent::Columns(cols)) => {
                self.outcome = None;
                self.results.set_columns(cols);
            }
            QueryMsg::Event(ResultEvent::Rows(rows)) => self.results.append(rows),
            QueryMsg::StatementDone {
                index,
                result,
                elapsed,
            } => match result {
                Ok(summary) => {
                    if !summary.has_result_set
                        && let Some(r) = &mut self.running
                    {
                        r.schema_changed = true;
                    }
                    if summary.has_result_set {
                        self.results.summary = Some(summary);
                        self.results.elapsed = Some(elapsed);
                    } else if !self.results.has_result_set() {
                        let total = self.running.as_ref().map_or(1, |r| r.total);
                        let what = match summary.rows_affected {
                            Some(n) => format!("{n} row{} affected", plural(n)),
                            None => "OK".to_owned(),
                        };
                        let prefix = if total > 1 {
                            format!("Statement {}/{total}: ", index + 1)
                        } else {
                            String::new()
                        };
                        self.outcome = Some(Outcome::Info(format!(
                            "{prefix}{what} · {}",
                            fmt_duration(elapsed)
                        )));
                    }
                }
                Err(e) => {
                    let total = self.running.as_ref().map_or(1, |r| r.total);
                    let prefix = if total > 1 {
                        format!("Statement {}/{total} failed: ", index + 1)
                    } else {
                        String::new()
                    };
                    self.results.reset();
                    self.outcome = Some(Outcome::Error(format!("{prefix}{e}")));
                }
            },
            QueryMsg::Finished => {
                if let Some(r) = self.running.take()
                    && r.schema_changed
                {
                    for request in self.catalog.refresh_session(r.session) {
                        self.spawn_load(request);
                    }
                }
            }
        }
    }

    // ----- terminal events ----------------------------------------------------

    pub(crate) fn on_event(&mut self, event: Event) {
        match event {
            // Windows reports both press and release; act on press only.
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            Event::Paste(text) if self.focus == Focus::Editor && self.overlay.is_none() => {
                self.editor.insert(&text.replace("\r\n", "\n"));
            }
            Event::Mouse(mouse) => self.on_mouse(mouse),
            _ => {}
        }
    }

    fn on_mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        let pos = ratatui::layout::Position::new(mouse.column, mouse.row);
        let hit = if self.areas.editor.contains(pos) {
            Some(Focus::Editor)
        } else if self.areas.results.contains(pos) {
            Some(Focus::Results)
        } else if self.show_catalog && self.areas.catalog.contains(pos) {
            Some(Focus::Catalog)
        } else {
            None
        };
        match mouse.kind {
            MouseEventKind::Down(_) => {
                if let Some(f) = hit {
                    self.focus = f;
                }
            }
            MouseEventKind::ScrollDown if hit == Some(Focus::Results) => self.results.move_by(3, 0),
            MouseEventKind::ScrollUp if hit == Some(Focus::Results) => self.results.move_by(-3, 0),
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        // Overlays capture everything.
        if self.overlay.is_some() {
            self.on_overlay_key(key);
            return;
        }

        // Global keys.
        match key.code {
            KeyCode::Char('q') if ctrl => {
                self.should_quit = true;
                return;
            }
            KeyCode::F(1) => {
                self.overlay = Some(Overlay::Help);
                return;
            }
            KeyCode::F(2) => return self.set_focus(Focus::Catalog),
            KeyCode::F(3) => return self.set_focus(Focus::Editor),
            KeyCode::F(4) => return self.set_focus(Focus::Results),
            KeyCode::Char('1') if alt => return self.set_focus(Focus::Catalog),
            KeyCode::Char('2') if alt => return self.set_focus(Focus::Editor),
            KeyCode::Char('3') if alt => return self.set_focus(Focus::Results),
            KeyCode::BackTab => {
                self.focus = self.focus.next(self.show_catalog);
                return;
            }
            KeyCode::Char('b') if ctrl => {
                self.show_catalog = !self.show_catalog;
                if !self.show_catalog && self.focus == Focus::Catalog {
                    self.focus = Focus::Editor;
                }
                return;
            }
            KeyCode::Enter if ctrl || alt => return self.run_selection(),
            KeyCode::Char('j') if ctrl => return self.run_selection(),
            KeyCode::Char('r') if ctrl => return self.run_selection(),
            KeyCode::F(5) => return self.run_selection(),
            KeyCode::F(6) => return self.run_all(),
            KeyCode::Esc | KeyCode::Char('c')
                if self.running.is_some() && (ctrl || key.code == KeyCode::Esc) =>
            {
                return self.cancel();
            }
            _ => {}
        }

        match self.focus {
            Focus::Editor => {
                self.editor.input(key);
            }
            Focus::Results => self.on_results_key(key),
            Focus::Catalog => self.on_catalog_key(key),
        }
    }

    fn set_focus(&mut self, focus: Focus) {
        if focus == Focus::Catalog {
            self.show_catalog = true;
        }
        self.focus = focus;
    }

    fn on_overlay_key(&mut self, key: KeyEvent) {
        match (&mut self.overlay, key.code) {
            (_, KeyCode::Esc | KeyCode::Char('q') | KeyCode::F(1) | KeyCode::Enter) => {
                self.overlay = None;
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::Down | KeyCode::Char('j')) => {
                *scroll = scroll.saturating_add(1);
            }
            (Some(Overlay::Cell { scroll, .. }), KeyCode::Up | KeyCode::Char('k')) => {
                *scroll = scroll.saturating_sub(1);
            }
            (Some(Overlay::Cell { text, .. }), KeyCode::Char('y')) => {
                let text = text.clone();
                self.copy(&text, "value");
            }
            _ => {}
        }
    }

    fn on_results_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let r = &mut self.results;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => r.move_by(1, 0),
            KeyCode::Up | KeyCode::Char('k') => r.move_by(-1, 0),
            KeyCode::Right | KeyCode::Char('l') => r.move_by(0, 1),
            KeyCode::Left | KeyCode::Char('h') => r.move_by(0, -1),
            KeyCode::PageDown => r.page_down(),
            KeyCode::Char('d') if ctrl => r.page_down(),
            KeyCode::PageUp => r.page_up(),
            KeyCode::Char('u') if ctrl => r.page_up(),
            KeyCode::Home | KeyCode::Char('g') => r.first_row(),
            KeyCode::End | KeyCode::Char('G') => r.last_row(),
            KeyCode::Char('0' | '^') => r.first_col(),
            KeyCode::Char('$') => r.last_col(),
            KeyCode::Tab => self.focus = self.focus.next(self.show_catalog),
            KeyCode::Char('?') => self.overlay = Some(Overlay::Help),
            KeyCode::Enter | KeyCode::Char('v') => {
                if let (Some(v), Some(c)) = (r.selected_value(), r.selected_column()) {
                    self.overlay = Some(Overlay::Cell {
                        title: c.name.clone(),
                        text: v.to_string(),
                        scroll: 0,
                    });
                }
            }
            KeyCode::Char('y') => {
                if let Some(v) = r.selected_value() {
                    let text = v.to_string();
                    self.copy(&text, "cell");
                }
            }
            KeyCode::Char('Y') => {
                if let Some(text) = r.selected_row_tsv() {
                    self.copy(&text, "row");
                }
            }
            _ => {}
        }
    }

    fn on_catalog_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let c = &mut self.catalog;
        let request = match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                c.move_by(1);
                None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                c.move_by(-1);
                None
            }
            KeyCode::PageDown => {
                c.page_down();
                None
            }
            KeyCode::Char('d') if ctrl => {
                c.page_down();
                None
            }
            KeyCode::PageUp => {
                c.page_up();
                None
            }
            KeyCode::Char('u') if ctrl => {
                c.page_up();
                None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                c.first();
                None
            }
            KeyCode::End | KeyCode::Char('G') => {
                c.last();
                None
            }
            KeyCode::Right | KeyCode::Char('l') => c.expand(),
            KeyCode::Left | KeyCode::Char('h') => {
                c.collapse();
                None
            }
            KeyCode::Enter | KeyCode::Char(' ') => c.toggle(),
            KeyCode::Char('r') => c.refresh_selected(),
            KeyCode::Char('p') => {
                self.preview_selected();
                None
            }
            KeyCode::Char('i') => {
                self.insert_selected_name();
                None
            }
            KeyCode::Char('s') => {
                self.show_selected_ddl();
                None
            }
            KeyCode::Tab => {
                self.focus = self.focus.next(self.show_catalog);
                None
            }
            KeyCode::Char('?') => {
                self.overlay = Some(Overlay::Help);
                None
            }
            _ => None,
        };
        if let Some(request) = request {
            self.spawn_load(request);
        }
        // Queries run against the session the user is browsing.
        if let Some(sel) = self.catalog.selection() {
            self.active = Some(sel.session);
        }
        if let Some(e) = self.catalog.selected_error() {
            self.status = Some(Outcome::Error(e.to_owned()));
        }
    }

    /// Runs `SELECT * … LIMIT` for the selected relation.
    fn preview_selected(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        let limit = self.limit.unwrap_or(1000).min(1000);
        match session.adapter.preview_sql(&sel.path, limit) {
            Some(sql) => {
                self.active = Some(sel.session);
                self.run(vec![sql]);
            }
            None => self.status = Some(Outcome::Error("Select a table or view to preview".into())),
        }
    }

    /// Inserts the selected object's name at the editor cursor: qualified and
    /// quoted for relations, the bare (quoted if needed) name otherwise.
    fn insert_selected_name(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        let dialect = session.adapter.info().dialect;
        let text = match sel.kind {
            Some(k) if k.is_relation() => dialect
                .qualified_name(&sel.path)
                .unwrap_or_else(|| dialect.quote_ident(&sel.name)),
            Some(ObjectKind::Folder) | None => return,
            Some(_) if is_plain_identifier(&sel.name) => sel.name.clone(),
            Some(_) => dialect.quote_ident(&sel.name),
        };
        self.editor.insert(&text);
        self.focus = Focus::Editor;
    }

    /// Fetches and shows the selected object's definition.
    fn show_selected_ddl(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return;
        };
        let Some(session) = self.sessions.get(sel.session) else {
            return;
        };
        if !session.adapter.info().capabilities.ddl {
            self.status = Some(Outcome::Error(format!(
                "{} does not provide definitions",
                session.adapter.info().name
            )));
            return;
        }
        let conn = session.conn.clone();
        let tx = self.tx.clone();
        let title = sel.name.clone();
        tokio::spawn(async move {
            let result = conn.ddl(&sel.path).await.map_err(|e| e.to_string());
            let _ = tx.send(Msg::Ddl { title, result });
        });
    }

    fn copy(&mut self, text: &str, what: &str) {
        self.status = Some(match terminal::copy_to_clipboard(text) {
            Ok(()) => Outcome::Info(format!("Copied {what} to clipboard")),
            Err(e) => Outcome::Error(format!("Copy failed: {e}")),
        });
    }

    // ----- running queries ----------------------------------------------------

    fn run_selection(&mut self) {
        let Some(dialect) = self.session().map(|s| s.adapter.info().dialect) else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let statements = self.editor.statements_to_run(dialect);
        self.run(statements);
    }

    fn run_all(&mut self) {
        let Some(dialect) = self.session().map(|s| s.adapter.info().dialect) else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let statements = self.editor.all_statements(dialect);
        self.run(statements);
    }

    /// Runs `statements` in order on the active session, stopping at the first
    /// error. The results pane shows the last result set.
    pub(crate) fn run(&mut self, statements: Vec<String>) {
        if self.running.is_some() {
            self.status = Some(Outcome::Error(
                "A query is already running (Esc cancels)".into(),
            ));
            return;
        }
        let (Some(session_id), Some(session)) = (self.active, self.session()) else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        if statements.is_empty() {
            self.status = Some(Outcome::Error("Nothing to run".into()));
            return;
        }
        let conn = session.conn.clone();
        self.run_id += 1;
        self.results.reset();
        self.outcome = None;
        self.status = None;
        self.running = Some(Running {
            started: Instant::now(),
            canceller: conn.canceller(),
            total: statements.len(),
            current: 0,
            session: session_id,
            schema_changed: false,
        });
        tokio::spawn(run_statements(
            conn,
            statements,
            self.limit,
            self.tx.clone(),
            self.run_id,
        ));
    }

    fn cancel(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        match running.canceller.clone() {
            Some(canceller) => {
                self.status = Some(Outcome::Info("Cancelling…".into()));
                tokio::spawn(async move {
                    let _ = canceller.cancel().await;
                });
            }
            None => {
                self.status = Some(Outcome::Error(
                    "This adapter cannot cancel running queries".into(),
                ));
            }
        }
    }
}

/// Background task: executes statements one by one, forwarding result events.
async fn run_statements(
    conn: Arc<dyn Connection>,
    statements: Vec<String>,
    limit: Option<u64>,
    tx: UnboundedSender<Msg>,
    run: u64,
) {
    let send = |msg: QueryMsg| tx.send(Msg::Query { run, msg }).is_ok();
    for (index, sql) in statements.iter().enumerate() {
        if !send(QueryMsg::Started { index }) {
            return;
        }
        let started = Instant::now();
        let (sink, mut rx) = RowSink::channel(limit);
        let exec = conn.execute(sql, sink);
        tokio::pin!(exec);
        let result = loop {
            tokio::select! {
                biased;
                Some(event) = rx.recv() => { send(QueryMsg::Event(event)); }
                result = &mut exec => break result,
            }
        };
        // The sink is gone now; drain what it sent last.
        while let Some(event) = rx.recv().await {
            send(QueryMsg::Event(event));
        }
        let failed = result.is_err();
        send(QueryMsg::StatementDone {
            index,
            result,
            elapsed: started.elapsed(),
        });
        if failed {
            break;
        }
    }
    send(QueryMsg::Finished);
}

/// `true` when `name` can be used unquoted in SQL (conservative).
fn is_plain_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `850 ms`, `1.23 s`, `2m 05s`.
pub(crate) fn fmt_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.2} s", d.as_secs_f64())
    } else {
        format!("{}m {:02}s", ms / 60_000, (ms / 1000) % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_format_compactly() {
        assert_eq!(fmt_duration(Duration::from_millis(5)), "5 ms");
        assert_eq!(fmt_duration(Duration::from_millis(1234)), "1.23 s");
        assert_eq!(fmt_duration(Duration::from_secs(125)), "2m 05s");
    }

    #[test]
    fn plain_identifiers() {
        assert!(is_plain_identifier("user_id2"));
        assert!(!is_plain_identifier("UserId"));
        assert!(!is_plain_identifier("2fa"));
        assert!(!is_plain_identifier("order by"));
    }

    #[test]
    fn focus_cycles_skipping_hidden_catalog() {
        assert_eq!(Focus::Results.next(true), Focus::Catalog);
        assert_eq!(Focus::Results.next(false), Focus::Editor);
    }
}
