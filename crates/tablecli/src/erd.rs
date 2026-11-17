//! `:erd` (or `e` in the catalog's actions menu on a database or schema):
//! the tables of the selected database or schema and their foreign keys,
//! drawn in a new tab's results pane (boxes and lines, scrollable, `/`
//! finds a table), with the Mermaid text in its editor (`:w` saves it, `y`
//! in the drawing copies it).

pub(crate) mod draw;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::erd::{Diagram, Pick};
use tablecli_core::{ObjectKind, ObjectPath};

use crate::app::{App, Focus, Msg, Outcome, Overlay};
use crate::ui::catalog::SessionId;

/// A diagram read and laid out, ready to show.
#[derive(Debug)]
pub(crate) struct Loaded {
    pub(crate) diagram: Diagram,
    pub(crate) drawing: draw::Drawing,
    /// The `%% tablecli :erd` line saying what was drawn.
    pub(crate) header: String,
}

/// The drawing shown in a tab's results pane, and where it's scrolled.
#[derive(Debug, Default)]
pub(crate) struct DiagramView {
    pub(crate) drawing: draw::Drawing,
    pub(crate) mermaid: String,
    pub(crate) tables: usize,
    pub(crate) links: usize,
    pub(crate) skipped: usize,
    /// Top-left of the visible part: (column, row).
    pub(crate) scroll: (usize, usize),
    /// Size of the visible part at the last frame: (columns, rows).
    pub(crate) view: (usize, usize),
    /// The table found with `/`, outlined.
    pub(crate) found: Option<usize>,
    /// The connection the diagram was read from, and each table's path and
    /// name (by index), to open a table from it.
    pub(crate) session: Option<SessionId>,
    pub(crate) paths: Vec<(ObjectPath, String)>,
}

impl DiagramView {
    fn max_scroll(&self) -> (usize, usize) {
        (
            self.drawing.width.saturating_sub(self.view.0),
            self.drawing.height().saturating_sub(self.view.1),
        )
    }

    /// Keeps the scroll inside the drawing (after a resize too).
    pub(crate) fn clamp(&mut self) {
        let (mx, my) = self.max_scroll();
        self.scroll = (self.scroll.0.min(mx), self.scroll.1.min(my));
    }

    pub(crate) fn scroll_by(&mut self, dx: isize, dy: isize) {
        self.scroll = (
            self.scroll.0.saturating_add_signed(dx),
            self.scroll.1.saturating_add_signed(dy),
        );
        self.clamp();
    }

    /// Scrolls so table `table`'s box is in the middle (or as near as the
    /// edges allow) and outlines it.
    pub(crate) fn center_on(&mut self, table: usize) {
        let Some(b) = self.drawing.boxes.iter().find(|b| b.table == table) else {
            return;
        };
        let cx = (b.x + b.width / 2).saturating_sub(self.view.0 / 2);
        let cy = if b.height >= self.view.1 {
            b.y
        } else {
            (b.y + b.height / 2).saturating_sub(self.view.1 / 2)
        };
        self.scroll = (cx, cy);
        self.clamp();
        self.found = Some(table);
    }

    /// Table labels matching `query` (fuzzy), best first; all, in order,
    /// when it's empty.
    pub(crate) fn find(&self, query: &str) -> Vec<(usize, String)> {
        let mut hits: Vec<(i64, usize, String)> = self
            .drawing
            .boxes
            .iter()
            .filter_map(|b| {
                let score = if query.is_empty() {
                    Some(0)
                } else {
                    crate::fuzzy::score(query, &b.label)
                };
                score.map(|s| (s, b.table, b.label.clone()))
            })
            .collect();
        if query.is_empty() {
            hits.sort_by(|a, b| a.2.cmp(&b.2));
        } else {
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
        }
        hits.into_iter().map(|(_, t, l)| (t, l)).collect()
    }
}

/// Start of the line the Mermaid text carries after `erDiagram`, saying
/// what was drawn, so a restored tab (or a saved `.mmd` file) can be
/// redrawn from the database: `%% tablecli :erd @schema:public orders+`.
const HEADER: &str = "%% tablecli :erd";

/// `name` with `%` and spaces escaped, to stay one word.
fn escape(name: &str) -> String {
    name.replace('%', "%25").replace(' ', "%20")
}

fn unescape(word: &str) -> String {
    word.replace("%20", " ").replace("%25", "%")
}

/// The header line for a diagram of `parent` (a database or schema path)
/// limited to `picks`.
fn header(parent: &ObjectPath, picks: &[Pick]) -> String {
    let mut line = HEADER.to_owned();
    for s in parent.segments() {
        let kind = match s.kind {
            ObjectKind::Schema => "schema",
            _ => "database",
        };
        line.push_str(&format!(" @{kind}:{}", escape(&s.name)));
    }
    for p in picks {
        line.push(' ');
        line.push_str(&p.name);
        if p.neighbours {
            line.push('+');
        }
    }
    line
}

/// The parent and picks of a header line; `None` if it isn't one.
fn parse_header(line: &str) -> Option<(ObjectPath, Vec<Pick>)> {
    let rest = line.trim().strip_prefix(HEADER)?;
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let mut parent = ObjectPath::root();
    let mut names = Vec::new();
    for word in rest.split_whitespace() {
        match word.strip_prefix('@').and_then(|w| w.split_once(':')) {
            Some(("schema", name)) => parent = parent.child(ObjectKind::Schema, unescape(name)),
            Some(("database", name)) => {
                parent = parent.child(ObjectKind::Database, unescape(name));
            }
            Some(_) => return None,
            None => names.push(word),
        }
    }
    Some((parent, Pick::parse(&names.join(" "))))
}

/// `mermaid` (which starts with `erDiagram`) with the header line after
/// its first line.
fn with_header(mermaid: &str, header: &str) -> String {
    match mermaid.split_once('\n') {
        Some((first, rest)) => format!("{first}\n    {header}\n{rest}"),
        None => format!("{mermaid}\n    {header}"),
    }
}

impl App {
    /// Draws the database or schema around the catalog's selection.
    /// `picks`: only these tables (and their neighbours for `name+`);
    /// empty for all of them.
    pub(crate) fn open_diagram(&mut self, picks: Vec<Pick>) {
        let Some(sel) = self.catalog.selection() else {
            self.status = Some(Outcome::Error(
                "Select a database, schema or table in the catalog first".into(),
            ));
            return;
        };
        let Some(parent) = diagram_parent(&sel.path, sel.kind) else {
            self.status = Some(Outcome::Error(
                "Select a database, schema or table in the catalog first".into(),
            ));
            return;
        };
        let session = sel.session;
        self.request_diagram(session, parent, picks, None);
    }

    /// Reads and lays out the diagram in the background; it arrives as
    /// [`Msg::Diagram`], for a new tab or to redraw tab `tab` (by id).
    fn request_diagram(
        &mut self,
        id: SessionId,
        parent: ObjectPath,
        picks: Vec<Pick>,
        tab: Option<u64>,
    ) {
        let Some(session) = self.sessions.get(id) else {
            return;
        };
        let Some(conn) = session.conn.clone() else {
            self.status = Some(Outcome::Error("Not connected".into()));
            return;
        };
        let dialect = session.adapter.info().dialect;
        let title = if picks.is_empty() {
            parent
                .last()
                .map_or_else(|| session.label.clone(), |s| s.name.clone())
        } else {
            picks
                .iter()
                .map(|p| format!("{}{}", p.name, if p.neighbours { "+" } else { "" }))
                .collect::<Vec<_>>()
                .join(" ")
        };
        self.status = Some(Outcome::Info(format!("Reading the tables of {title}…")));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = tablecli_core::erd::diagram(conn.as_ref(), dialect, &parent, &picks)
                .await
                .map(|diagram| {
                    // About 10 ms for the 300-table maximum.
                    let drawing = draw::draw(&diagram);
                    let header = header(&parent, &picks);
                    Box::new(Loaded {
                        diagram,
                        drawing,
                        header,
                    })
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Diagram {
                session: id,
                title,
                tab,
                result,
            });
        });
    }

    /// The current tab holds a diagram's Mermaid text (with its
    /// `%% tablecli :erd` line) but no drawing, as after a restart or when
    /// a saved `.mmd` file is opened: redraw it from the database, once,
    /// when its connection is up. Cheap when there's nothing to do (called
    /// before every frame).
    pub(crate) fn redraw_diagram_if_needed(&mut self) {
        let Some(tab) = self.tabs.get(self.tab) else {
            return;
        };
        if tab.diagram.is_some() || tab.diagram_tried || tab.running.is_some() {
            return;
        }
        let lines = tab.editor.textarea.lines();
        if lines.first().map(|l| l.trim()) != Some("erDiagram") {
            return;
        }
        let Some((parent, picks)) = lines.get(1).and_then(|l| parse_header(l)) else {
            return;
        };
        let Some(session) = tab.session.or(self.active) else {
            return;
        };
        if self.sessions.get(session).is_none_or(|s| s.conn.is_none()) {
            return; // asked again once connected
        }
        let id = tab.id;
        self.tabs[self.tab].diagram_tried = true;
        self.request_diagram(session, parent, picks, Some(id));
    }

    pub(crate) fn on_diagram(
        &mut self,
        session: SessionId,
        title: String,
        tab: Option<u64>,
        result: Result<Box<Loaded>, String>,
    ) {
        let into = tab.and_then(|id| self.tabs.iter().position(|t| t.id == id));
        if tab.is_some() && into.is_none() {
            return; // the tab was closed meanwhile
        }
        let Loaded {
            diagram,
            drawing,
            header,
        } = match result {
            Ok(d) => *d,
            Err(e) => {
                self.status = Some(Outcome::Error(format!("Diagram: {e}")));
                return;
            }
        };
        if diagram.tables.is_empty() {
            self.status = Some(Outcome::Info(format!("No tables in {title}")));
            return;
        }
        let mermaid = with_header(&diagram.mermaid(), &header);
        let view = DiagramView {
            drawing,
            tables: diagram.tables.len(),
            links: diagram.links().len(),
            skipped: diagram.skipped,
            mermaid: mermaid.clone(),
            session: Some(session),
            paths: diagram
                .tables
                .iter()
                .map(|t| (t.path.clone(), t.name.clone()))
                .collect(),
            ..DiagramView::default()
        };
        if let Some(i) = into {
            // Redrawn in place: the text follows the database as it is now.
            let tab = &mut self.tabs[i];
            if tab.editor.text() != mermaid {
                tab.editor.set_text(&mermaid);
            }
            tab.diagram = Some(view);
            tab.diagram_tried = true;
            if i == self.tab {
                self.status = Some(Outcome::Info(
                    "Diagram redrawn from the database: / finds a table, Enter opens it".into(),
                ));
            }
            return;
        }
        self.active = Some(session);
        self.new_tab(Some(format!("{title} diagram")));
        let tab = &mut self.tabs[self.tab];
        tab.editor.set_text(&mermaid);
        tab.diagram = Some(view);
        tab.diagram_tried = true;
        self.insert = false;
        self.set_focus(Focus::Results);
        self.status = Some(Outcome::Info(if diagram.skipped > 0 {
            format!(
                "Diagram of the first {} tables ({} more left out): / finds a table, Enter opens it",
                tablecli_core::erd::MAX_TABLES,
                diagram.skipped
            )
        } else {
            "Diagram: / finds a table, Enter opens it, y copies the Mermaid".to_owned()
        }));
    }

    /// Keys on a diagram in the results pane; false for keys it leaves to
    /// the rest (pane numbers, `?`, `:`, Tab…).
    pub(crate) fn on_diagram_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = crate::keys::cmd(&key);
        let Some(view) = self.tabs[self.tab].diagram.as_mut() else {
            return false;
        };
        let page = view.view.1.max(2) as isize - 1;
        let wide = view.view.0.max(2) as isize / 2;
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => view.scroll_by(0, 1),
            KeyCode::Up | KeyCode::Char('k') => view.scroll_by(0, -1),
            KeyCode::Right | KeyCode::Char('l') => view.scroll_by(4, 0),
            KeyCode::Left | KeyCode::Char('h') => view.scroll_by(-4, 0),
            KeyCode::Char('L') => view.scroll_by(wide, 0),
            KeyCode::Char('H') => view.scroll_by(-wide, 0),
            KeyCode::PageDown | KeyCode::Char(' ') => view.scroll_by(0, page),
            KeyCode::Char('d') if ctrl => view.scroll_by(0, page),
            KeyCode::PageUp => view.scroll_by(0, -page),
            KeyCode::Char('u') if ctrl => view.scroll_by(0, -page),
            KeyCode::Home | KeyCode::Char('g') => view.scroll = (0, 0),
            KeyCode::End | KeyCode::Char('G') => {
                view.scroll.1 = usize::MAX;
                view.clamp();
            }
            KeyCode::Char('0' | '^') => view.scroll.0 = 0,
            KeyCode::Char('$') => {
                view.scroll.0 = usize::MAX;
                view.clamp();
            }
            KeyCode::Char('/') if !ctrl => self.open_diagram_find(),
            KeyCode::Char('y') if !ctrl => self.copy_diagram(),
            KeyCode::Esc if view.found.is_some() => view.found = None,
            KeyCode::Enter => self.open_diagram_table(),
            _ => return false,
        }
        true
    }

    /// Enter on a diagram (or a double-click on a box): the outlined
    /// table's rows in a new tab, as from the catalog.
    pub(crate) fn open_diagram_table(&mut self) {
        let Some(view) = self.tabs[self.tab].diagram.as_ref() else {
            return;
        };
        let Some(table) = view.found else {
            self.status = Some(Outcome::Info(
                "Outline a table first: / finds one, or click its box".into(),
            ));
            return;
        };
        let (Some(session), Some((path, name))) = (view.session, view.paths.get(table).cloned())
        else {
            return;
        };
        self.open_path_in_tab(session, path, name);
    }

    /// `y` on a diagram: the Mermaid text to the clipboard.
    pub(crate) fn copy_diagram(&mut self) {
        if let Some(text) = self.tabs[self.tab]
            .diagram
            .as_ref()
            .map(|v| v.mermaid.clone())
        {
            self.copy(&text, "the Mermaid diagram");
        }
    }

    /// The wheel over a diagram (`dx`: Shift or a sideways wheel).
    pub(crate) fn scroll_diagram(&mut self, dx: isize, dy: isize) -> bool {
        match self.tabs[self.tab].diagram.as_mut() {
            Some(view) => {
                view.scroll_by(dx, dy);
                true
            }
            None => false,
        }
    }

    /// `/` on a diagram: pick a table by name to scroll to.
    pub(crate) fn open_diagram_find(&mut self) {
        if self.tabs[self.tab].diagram.is_some() {
            self.push_overlay(Overlay::DiagramFind {
                query: String::new(),
                selected: 0,
            });
        }
    }

    pub(crate) fn on_diagram_find_key(&mut self, key: KeyEvent) {
        let hits = match (&self.overlay, self.tabs[self.tab].diagram.as_ref()) {
            (Some(Overlay::DiagramFind { query, .. }), Some(view)) => view.find(query),
            _ => return self.close_overlay(),
        };
        let Some(Overlay::DiagramFind { query, selected }) = &mut self.overlay else {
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
                if let (Some(table), Some(view)) = (pick, self.tabs[self.tab].diagram.as_mut()) {
                    view.center_on(table);
                }
            }
            _ => {
                if crate::keys::edit_line(query, &key) {
                    *selected = 0;
                }
            }
        }
    }

    /// A click on table `i` of the find list.
    pub(crate) fn click_diagram_find(&mut self, i: usize) {
        if let Some(Overlay::DiagramFind { selected, .. }) = &mut self.overlay {
            *selected = i;
        }
        self.on_diagram_find_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
}

/// What to draw for a selection: a database or schema itself, the parent
/// of a table or folder.
fn diagram_parent(path: &ObjectPath, kind: Option<ObjectKind>) -> Option<ObjectPath> {
    match kind {
        // The connection itself, a database or a schema: as is.
        None | Some(ObjectKind::Database | ObjectKind::Schema) => Some(path.clone()),
        _ => {
            // Up to the nearest schema or database.
            let segments = path.segments();
            let i = segments
                .iter()
                .rposition(|s| matches!(s.kind, ObjectKind::Schema | ObjectKind::Database))?;
            let mut out = ObjectPath::root();
            for s in &segments[..=i] {
                out = out.child(s.kind, &s.name);
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    fn header_round_trips() {
        let parent = ObjectPath::root()
            .child(ObjectKind::Database, "my db")
            .child(ObjectKind::Schema, "100%");
        let picks = Pick::parse("orders+ customers");
        let line = header(&parent, &picks);
        assert_eq!(
            line,
            "%% tablecli :erd @database:my%20db @schema:100%25 orders+ customers"
        );
        assert_eq!(parse_header(&format!("    {line}")), Some((parent, picks)));
        assert_eq!(
            parse_header("%% tablecli :erd"),
            Some((ObjectPath::root(), vec![]))
        );
        assert_eq!(parse_header("%% tablecli :erdx"), None);
        assert_eq!(parse_header("%% something else"), None);
        assert_eq!(
            with_header("erDiagram\n    a {\n    }", "%% h"),
            "erDiagram\n    %% h\n    a {\n    }"
        );
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use std::time::Duration;

    use crate::app::{App, Msg};

    /// `:erd` on a SQLite file: a new tab with both tables and the key.
    #[tokio::test]
    async fn diagram_of_a_database() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        async fn pump(app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<Msg>) {
            while let Ok(Some(msg)) =
                tokio::time::timeout(Duration::from_millis(300), rx.recv()).await
            {
                app.on_msg(msg);
            }
        }
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        pump(&mut app, &mut rx).await;
        app.dismiss_overlays();
        app.run(vec![
            "create table customers(id integer primary key, name text)".into(),
            "create table orders(id integer primary key, customer integer not null references customers(id))".into(),
        ]);
        pump(&mut app, &mut rx).await;
        // Select the connection in the catalog, then :erd.
        app.catalog.first();
        app.run_command(":erd");
        pump(&mut app, &mut rx).await;
        // Drawn in the results pane, which has the focus.
        let view = app.tabs[app.tab].diagram.as_ref().expect("a drawing");
        assert_eq!((view.tables, view.links), (2, 1));
        assert_eq!(app.focus, crate::app::Focus::Results);
        assert_eq!(app.scope(), crate::actions::Scope::Diagram);
        // `/` finds a table; Enter outlines it.
        let key = |app: &mut App, code| {
            app.on_key(crossterm::event::KeyEvent::new(
                code,
                crossterm::event::KeyModifiers::NONE,
            ));
        };
        key(&mut app, crossterm::event::KeyCode::Char('/'));
        for c in "ord".chars() {
            key(&mut app, crossterm::event::KeyCode::Char(c));
        }
        key(&mut app, crossterm::event::KeyCode::Enter);
        let view = app.tabs[app.tab].diagram.as_ref().expect("a drawing");
        let orders = view.drawing.boxes.iter().find(|b| b.label == "orders");
        assert_eq!(view.found, orders.map(|b| b.table));
        assert!(app.overlay.is_none());
        let text = app.tabs[app.tab].editor.text();
        assert!(text.starts_with("erDiagram"), "{text}\n{:?}", app.status);
        assert!(text.contains("    customers {"), "{text}");
        assert!(text.contains("INTEGER customer FK"), "{text}");
        assert!(
            text.contains("customers ||--o{ orders : \"customer\""),
            "{text}"
        );
        // Enter opens the outlined table in a new tab, as from the catalog.
        let diagram_tab = app.tab;
        key(&mut app, crossterm::event::KeyCode::Enter);
        assert_ne!(app.tab, diagram_tab);
        assert_eq!(app.tabs[app.tab].name, "orders");
        let sql = app.tabs[app.tab].editor.text();
        assert!(sql.contains("orders"), "{sql}");
        // Running a query in the tab replaces the drawing.
        app.select_tab(diagram_tab);
        app.run(vec!["select 1".into()]);
        assert!(app.tabs[app.tab].diagram.is_none());
        pump(&mut app, &mut rx).await;

        // `:erd name …` draws only those tables; `name+` adds the tables
        // linked to it; an unknown name says so.
        app.run(vec!["create table products(id integer primary key)".into()]);
        pump(&mut app, &mut rx).await;
        let mut drawn = async |app: &mut App, command: &str| {
            app.catalog.first();
            app.run_command(command);
            pump(app, &mut rx).await;
            let view = app.tabs[app.tab].diagram.as_ref();
            view.map(|v| (v.tables, v.links))
        };
        assert_eq!(drawn(&mut app, ":erd").await, Some((3, 1)));
        assert_eq!(drawn(&mut app, ":erd orders").await, Some((1, 0)));
        assert_eq!(drawn(&mut app, ":erd ORDERS, products").await, Some((2, 0)));
        assert_eq!(drawn(&mut app, ":erd customers+").await, Some((2, 1)));
        assert_eq!(app.tabs[app.tab].name, "customers+ diagram");

        let text = app.tabs[app.tab].editor.text();
        app.select_tab(0);
        assert_eq!(drawn(&mut app, ":erd nope").await, None);
        assert!(
            matches!(&app.status, Some(crate::app::Outcome::Error(e)) if e.contains("No table named nope")),
            "{:?}",
            app.status
        );

        // Restored after a restart: the text says what was drawn, so the
        // tab is redrawn from the database once shown, and only once.
        assert!(
            text.starts_with("erDiagram\n    %% tablecli :erd"),
            "{text}"
        );
        let restore = |app: &mut App, text: &str| {
            app.new_tab(Some("restored".into()));
            app.tabs[app.tab].editor.set_text(text);
            app.redraw_diagram_if_needed();
        };
        restore(&mut app, &text);
        pump(&mut app, &mut rx).await;
        let view = app.tabs[app.tab]
            .diagram
            .as_ref()
            .map(|v| (v.tables, v.links));
        assert_eq!(view, Some((2, 1)), "{:?}", app.status);
        assert_eq!(app.tabs[app.tab].name, "restored", "drawn in place");
        // A table that's gone: an error, the text stays, no retry.
        let gone = text.replace("customers+", "gone");
        restore(&mut app, &gone);
        pump(&mut app, &mut rx).await;
        assert!(app.tabs[app.tab].diagram.is_none());
        assert_eq!(app.tabs[app.tab].editor.text(), gone);
        assert!(
            matches!(&app.status, Some(crate::app::Outcome::Error(e)) if e.contains("No table named gone")),
            "{:?}",
            app.status
        );
        assert!(app.tabs[app.tab].diagram_tried);
    }
}
