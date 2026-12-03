//! The diagram in the app, on a SQLite database, driven as a person
//! would: the catalog's Diagram row and a table's menu with the mouse,
//! keys, and what is drawn on a test terminal.

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, Focus, Msg, Outcome, Overlay};
use crate::test_support::settle;
use crate::view::PaneView;

/// A shop: customers, their orders, the orders' lines and the products
/// they name; and a `notes` table linked to nothing.
pub(crate) const SHOP: &[&str] = &[
    "create table customers(id integer primary key, name text, email text)",
    "create table orders(id integer primary key, customer integer not null references customers(id), placed text)",
    "create table products(id integer primary key, title text, price real)",
    "create table items(id integer primary key, order_id integer not null references orders(id), product integer references products(id), qty integer)",
    "create table notes(id integer primary key, body text)",
];

/// The app on an in-memory SQLite database, drawn on a test terminal.
pub(crate) struct Screen {
    pub(crate) app: App,
    pub(crate) rx: UnboundedReceiver<Msg>,
    pub(crate) term: Terminal<TestBackend>,
}

impl Screen {
    /// Connected, with `schema` run and the catalog loaded.
    pub(crate) async fn new(width: u16, height: u16, schema: &[&str]) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let mut s = Self {
            app,
            rx,
            term: Terminal::new(TestBackend::new(width, height)).expect("terminal"),
        };
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        s.app
            .init_connections(Some(crate::connections::StartTarget::Adhoc(
                adapter, parsed,
            )));
        s.settle().await;
        s.app.dismiss_overlays();
        if !schema.is_empty() {
            s.app
                .run(schema.iter().map(|q| (*q).to_owned()).collect::<Vec<_>>());
            s.settle().await;
        }
        s.draw();
        s
    }

    pub(crate) async fn settle(&mut self) {
        settle(&mut self.app, &mut self.rx).await;
    }

    pub(crate) fn draw(&mut self) {
        let app = &mut self.app;
        self.term.draw(|f| crate::ui::draw(f, app)).expect("draw");
    }

    pub(crate) fn row(&self, y: u16) -> String {
        let b = self.term.backend().buffer();
        (0..b.area.width).map(|x| b[(x, y)].symbol()).collect()
    }

    pub(crate) fn screen(&self) -> String {
        let h = self.term.backend().buffer().area.height;
        (0..h)
            .map(|y| self.row(y).trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Where `text` starts on screen, from the top (single-width text).
    pub(crate) fn find(&self, text: &str) -> Option<(u16, u16)> {
        let h = self.term.backend().buffer().area.height;
        (0..h).find_map(|y| {
            let line = self.row(y);
            let at = line.find(text)?;
            Some((line[..at].chars().count() as u16, y))
        })
    }

    /// Where `text` starts in the results pane (the diagram), from its top.
    pub(crate) fn find_in_pane(&self, text: &str) -> Option<(u16, u16)> {
        let pane = self.app.areas.results;
        (pane.top()..pane.bottom()).find_map(|y| {
            let line: String = self
                .row(y)
                .chars()
                .skip(usize::from(pane.x))
                .take(usize::from(pane.width))
                .collect();
            let at = line.find(text)?;
            Some((pane.x + line[..at].chars().count() as u16, y))
        })
    }

    /// Clicks the first cell of `text` in the results pane.
    pub(crate) fn click_in_pane(&mut self, text: &str) {
        let (x, y) = self
            .find_in_pane(text)
            .unwrap_or_else(|| panic!("{text:?} not in the pane:\n{}", self.screen()));
        self.click_at(x, y);
    }

    /// The results pane's first row inside its border (the labels).
    pub(crate) fn first_row(&self) -> String {
        let pane = self.app.areas.results;
        self.row(pane.y + 1)
            .chars()
            .skip(usize::from(pane.x + 1))
            .take(usize::from(pane.width.saturating_sub(2)))
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    fn mouse(&mut self, kind: MouseEventKind, x: u16, y: u16) {
        self.app.on_event(Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }));
    }

    pub(crate) fn click_at(&mut self, x: u16, y: u16) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), x, y);
        self.mouse(MouseEventKind::Up(MouseButton::Left), x, y);
        self.draw();
    }

    /// Clicks the first cell of `text`, wherever it is on screen.
    pub(crate) fn click(&mut self, text: &str) {
        let (x, y) = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} not on screen:\n{}", self.screen()));
        self.click_at(x, y);
    }

    pub(crate) fn double_click(&mut self, text: &str) {
        let (x, y) = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} not on screen:\n{}", self.screen()));
        self.click_at(x, y);
        self.click_at(x, y);
    }

    pub(crate) fn right_click(&mut self, text: &str) {
        let (x, y) = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} not on screen:\n{}", self.screen()));
        self.mouse(MouseEventKind::Down(MouseButton::Right), x, y);
        self.mouse(MouseEventKind::Up(MouseButton::Right), x, y);
        self.draw();
    }

    pub(crate) fn key(&mut self, code: KeyCode) {
        self.app
            .on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        self.draw();
    }

    /// Every level of the catalog expanded, down to the tables.
    pub(crate) async fn expand_catalog(&mut self) {
        self.app.set_focus(Focus::Catalog);
        self.app.catalog.first();
        for _ in 0..12 {
            if let Some(request) = self.app.catalog.expand() {
                self.app.spawn_load(request);
                self.settle().await;
            }
            self.app.catalog.move_by(1);
        }
        self.app.catalog.first();
        self.draw();
    }

    /// Selects the catalog's row named `name`.
    pub(crate) fn select(&mut self, name: &str) {
        self.app.catalog.first();
        for _ in 0..200 {
            if self.app.catalog.selection().is_some_and(|s| s.name == name) {
                self.draw();
                return;
            }
            self.app.catalog.move_by(1);
        }
        panic!("no {name} in the catalog:\n{}", self.screen());
    }

    pub(crate) fn diagram(&self) -> Option<&crate::erd::DiagramView> {
        self.app.tabs[self.app.tab].view.diagram()
    }

    /// The labels of the tables drawn, sorted.
    pub(crate) fn drawn(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .diagram()
            .map(|v| v.drawing.boxes.iter().map(|b| b.label.clone()).collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    pub(crate) fn status(&self) -> String {
        match &self.app.status {
            Some(Outcome::Info(m) | Outcome::Error(m)) => m.clone(),
            None => String::new(),
        }
    }
}

/// The Diagram row is under the connection, after the Dashboard row, and
/// opens like a table: a double-click, or Enter. Opened again, it shows
/// the tab it opened.
#[tokio::test]
async fn the_catalog_has_a_diagram_row_opened_like_a_table() {
    let mut s = Screen::new(100, 30, SHOP).await;
    s.expand_catalog().await;
    s.app.catalog.first();
    let names: Vec<String> = (0..3)
        .map(|_| {
            s.app.catalog.move_by(1);
            s.app
                .catalog
                .selection()
                .map(|s| s.name)
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(names[..2], ["Dashboard", "Diagram"], "{}", s.screen());
    // Not a name to complete.
    assert!(
        !s.app
            .catalog
            .names(0)
            .iter()
            .any(|(_, n, _)| *n == tablecli_core::DIAGRAM)
    );
    s.draw();
    s.double_click("Diagram");
    s.settle().await;
    s.draw();
    assert_eq!(
        s.drawn(),
        ["customers", "items", "notes", "orders", "products"],
        "{}",
        s.status()
    );
    assert_eq!(s.app.focus, Focus::Results);
    let tabs = s.app.tabs.len();
    // Enter on the row again: the same tab, not another.
    s.app.select_tab(0);
    s.select("Diagram");
    s.app.set_focus(Focus::Catalog);
    s.key(KeyCode::Enter);
    s.settle().await;
    assert_eq!(s.app.tabs.len(), tabs);
    assert!(s.diagram().is_some());
    // Its actions menu opens it too.
    s.app.select_tab(0);
    s.select("Diagram");
    let actions = s.app.catalog_menu_actions();
    assert_eq!(
        actions,
        [
            crate::catalog_menu::MenuAction::Diagram,
            crate::catalog_menu::MenuAction::Refresh
        ]
    );
}

/// A table's actions menu has Diagram around this table, a click away:
/// the table with what it references and what references it. `a` in the
/// catalog does the same, and the hint bar says so.
#[tokio::test]
async fn a_tables_menu_draws_what_is_around_it_with_the_mouse() {
    let mut s = Screen::new(120, 34, SHOP).await;
    s.expand_catalog().await;
    s.select("orders");
    s.app.set_focus(Focus::Catalog);
    s.draw();
    assert!(s.find("Diagram (a)").is_some(), "{}", s.screen());
    s.right_click("orders");
    assert!(matches!(s.app.overlay, Some(Overlay::CatalogMenu { .. })));
    s.click("Diagram around this table");
    s.settle().await;
    s.draw();
    assert_eq!(
        s.drawn(),
        ["customers", "items", "orders"],
        "{}",
        s.status()
    );
    // `a` on another table.
    s.app.select_tab(0);
    s.select("products");
    s.app.set_focus(Focus::Catalog);
    s.key(KeyCode::Char('a'));
    s.settle().await;
    assert_eq!(s.drawn(), ["items", "products"], "{}", s.status());
    // On the database: all of it.
    s.app.select_tab(0);
    s.select("main");
    s.app.set_focus(Focus::Catalog);
    s.key(KeyCode::Char('a'));
    s.settle().await;
    assert_eq!(s.drawn().len(), 5, "{}", s.status());
}

/// The structure page of a table says where its diagram is.
#[tokio::test]
async fn the_structure_page_says_how_to_draw_the_table() {
    let mut s = Screen::new(100, 30, SHOP).await;
    s.expand_catalog().await;
    s.select("orders");
    s.app.show_selected_structure();
    s.settle().await;
    let Some(Overlay::Cell { text, .. }) = &s.app.overlay else {
        panic!("the structure: {}", s.status());
    };
    assert!(text.contains("Diagram around this table"), "{text}");
}

/// A newcomer finds it in the command palette by any of the names they
/// would type.
#[test]
fn the_palette_lists_the_diagram_under_the_names_one_would_type() {
    use crate::commands::{Item, suggestions};
    for word in ["diagram", "erd", "relationships"] {
        let found = suggestions(word).into_iter().take(3).any(|i| match i {
            Item::Command(c) => c.name == "erd",
            Item::Action(a) => a.action == crate::actions::Action::Diagram,
        });
        assert!(found, "{word}");
    }
}

/// A source without tables with keys (a key-value store, data files) has
/// no Diagram row, no menu entry, and `:erd` says why.
#[tokio::test]
async fn sources_without_keys_offer_no_diagram() {
    let adapter = crate::dashboard::tests::fake(tablecli_core::DashboardSupport::None);
    let (mut app, mut rx) = crate::dashboard::tests::app_on(adapter).await;
    settle(&mut app, &mut rx).await;
    app.catalog.first();
    assert!(!app.selection_draws());
    assert!(
        !app.catalog_menu_actions()
            .contains(&crate::catalog_menu::MenuAction::Diagram)
    );
    app.catalog.move_by(1);
    assert_ne!(
        app.catalog.selection().map(|s| s.name).as_deref(),
        Some(tablecli_core::DIAGRAM)
    );
    app.catalog.first();
    app.run_command(":erd");
    settle(&mut app, &mut rx).await;
    assert!(app.tabs[app.tab].view.diagram().is_none());
    assert!(
        matches!(&app.status, Some(Outcome::Error(e)) if e.contains("no tables with keys")),
        "{:?}",
        app.status
    );
}

/// `name++` takes the tables one step further than `name+`.
#[tokio::test]
async fn two_steps_go_one_step_further() {
    let mut s = Screen::new(100, 30, SHOP).await;
    let drawn = async |s: &mut Screen, command: &str| {
        s.app.select_tab(0);
        s.app.catalog.first();
        s.app.run_command(command);
        s.settle().await;
        s.drawn()
    };
    assert_eq!(drawn(&mut s, ":erd customers").await, ["customers"]);
    assert_eq!(
        drawn(&mut s, ":erd customers+").await,
        ["customers", "orders"]
    );
    assert_eq!(
        drawn(&mut s, ":erd customers++").await,
        ["customers", "items", "orders"]
    );
    assert_eq!(
        drawn(&mut s, ":erd customers+++").await,
        ["customers", "items", "orders", "products"]
    );
    assert_eq!(s.app.tabs[s.app.tab].name, "customers+++ diagram");
}

/// `n` tables `t00`, `t01`… with a web of foreign keys: each references
/// the tables at half and a third of its number.
pub(crate) fn web(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            let mut cols = vec![
                "id integer primary key".to_owned(),
                "name text".to_owned(),
                "created text".to_owned(),
            ];
            for to in [i / 2, i / 3] {
                if to < i && !cols.iter().any(|c| c.starts_with(&format!("t{to:02}_id"))) {
                    cols.push(format!("t{to:02}_id integer references t{to:02}(id)"));
                }
            }
            format!("create table t{i:02}({})", cols.join(", "))
        })
        .collect()
}

/// A diagram of more than 40 tables opens at Keys and says so, on its
/// first row and in the status bar, with how to change it.
#[tokio::test]
async fn a_large_diagram_opens_at_keys_and_says_so() {
    let schema = web(60);
    let refs: Vec<&str> = schema.iter().map(String::as_str).collect();
    let mut s = Screen::new(160, 40, &refs).await;
    s.app.catalog.first();
    s.app.run_command(":erd");
    s.settle().await;
    s.draw();
    let view = s.diagram().expect("drawn");
    assert_eq!(view.tables, 60);
    assert_eq!(view.detail, crate::erd::Detail::Keys);
    assert!(s.status().contains("drawn at keys"), "{}", s.status());
    assert!(
        s.first_row().starts_with("Detail: keys ▾"),
        "{}",
        s.first_row()
    );
    assert!(s.first_row().contains("60 tables"), "{}", s.first_row());
    // Saved as it opens: no level written, it opens at Keys again.
    assert_eq!(view.saved().and_then(|v| v.diagram_detail()), None);
    // Forty tables open at Columns.
    let schema = web(40);
    let refs: Vec<&str> = schema.iter().map(String::as_str).collect();
    let mut s = Screen::new(160, 40, &refs).await;
    s.app.catalog.first();
    s.app.run_command(":erd");
    s.settle().await;
    assert_eq!(
        s.diagram().map(|v| v.detail),
        Some(crate::erd::Detail::Columns)
    );
}

/// The level is chosen from the first row's label with the mouse, or
/// with `d`; the outlined table stays outlined and in view, the Mermaid
/// text stays the full diagram, and the level is saved with the tab.
#[tokio::test]
async fn the_level_is_chosen_from_the_first_row_and_kept() {
    use crate::erd::Detail;
    let mut s = Screen::new(120, 40, SHOP).await;
    s.app.catalog.first();
    s.app.run_command(":erd");
    s.settle().await;
    s.draw();
    let text = s.app.tabs[s.app.tab].editor.text();
    assert!(
        s.first_row().starts_with("Detail: columns ▾"),
        "{}",
        s.first_row()
    );
    // Find items with `/`: outlined.
    s.app.set_focus(Focus::Results);
    s.key(KeyCode::Char('/'));
    for c in "items".chars() {
        s.key(KeyCode::Char(c));
    }
    s.key(KeyCode::Enter);
    let items = s.diagram().and_then(|v| v.found).expect("outlined");
    s.click_in_pane("Detail: columns ▾");
    assert!(matches!(s.app.overlay, Some(Overlay::DiagramChoose { .. })));
    assert!(
        s.find("every column, keys first").is_some(),
        "{}",
        s.screen()
    );
    s.click("names");
    assert!(s.app.overlay.is_none());
    let view = s.diagram().expect("drawn");
    assert_eq!(view.detail, Detail::Names);
    assert_eq!(view.found, Some(items), "still outlined");
    let b = view
        .drawing
        .boxes
        .iter()
        .find(|b| b.table == items)
        .expect("drawn");
    let (ox, oy) = view.scroll.offset;
    let (vw, vh) = view.scroll.viewport;
    assert!(
        b.x >= ox && b.x < ox + vw && b.y >= oy && b.y < oy + vh,
        "in view"
    );
    assert!(s.first_row().starts_with("Detail: names ▾"));
    // The text is the full diagram, columns and all.
    assert_eq!(s.app.tabs[s.app.tab].editor.text(), text);
    assert!(view.mermaid.contains("qty"), "{}", view.mermaid);
    // Saved with the tab.
    let saved = view.saved().expect("saved");
    assert_eq!(saved.diagram_detail(), Some(Detail::Names));
    // `d` opens the same list; ↑ and Enter take keys.
    s.app.set_focus(Focus::Results);
    s.key(KeyCode::Char('d'));
    assert!(matches!(
        s.app.overlay,
        Some(Overlay::DiagramChoose { selected: 2, .. })
    ));
    s.key(KeyCode::Up);
    s.key(KeyCode::Enter);
    assert_eq!(s.diagram().map(|v| v.detail), Some(Detail::Keys));
    // Restored after a restart: at the level it was saved at.
    s.app.new_tab(Some("restored".into()));
    s.app.tabs[s.app.tab].editor.set_text(&text);
    s.app.tabs[s.app.tab].pending_view = Some(saved);
    s.app.rebuild_view_if_needed();
    s.settle().await;
    assert_eq!(s.diagram().map(|v| v.detail), Some(Detail::Names));
}

// ----- a table and what is around it, and jumps ---------------------------

/// The session's connection, counting what it is asked: every statement
/// and every catalog listing.
struct Counting {
    inner: std::sync::Arc<dyn tablecli_core::Connection>,
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[tablecli_core::async_trait]
impl tablecli_core::Connection for Counting {
    async fn execute(
        &self,
        sql: &str,
        sink: tablecli_core::RowSink,
    ) -> tablecli_core::Result<tablecli_core::ExecSummary> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.execute(sql, sink).await
    }

    async fn children(
        &self,
        parent: &tablecli_core::ObjectPath,
    ) -> tablecli_core::Result<Vec<tablecli_core::CatalogEntry>> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.children(parent).await
    }
}

impl Screen {
    /// Puts a counting connection in front of the session's; returns the
    /// count.
    fn count_questions(&mut self) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let inner = self.app.sessions[0].conn.clone().expect("connected");
        self.app.sessions[0].conn = Some(std::sync::Arc::new(Counting {
            inner,
            asked: asked.clone(),
        }));
        asked
    }

    async fn erd(&mut self, command: &str) {
        self.app.select_tab(0);
        self.app.catalog.first();
        self.app.run_command(command);
        self.settle().await;
        self.app.set_focus(Focus::Results);
        self.draw();
    }

    /// Clicks the jump mark of `table`'s box (scrolling to it first).
    fn click_mark(&mut self, table: &str) {
        let view = self.app.tabs[self.app.tab]
            .view
            .diagram_mut()
            .expect("a diagram");
        let b = view
            .drawing
            .boxes
            .iter()
            .find(|b| b.label == table)
            .cloned()
            .unwrap_or_else(|| panic!("no {table} box"));
        view.scroll_to(b.table);
        self.draw();
        let view = self.diagram().expect("a diagram");
        let body = view.drawn.body;
        let (ox, oy) = view.scroll.offset;
        let x = body.x + u16::try_from(b.x + b.width - 3 - ox).expect("on screen");
        let y = body.y + u16::try_from(b.y - oy).expect("on screen");
        let mark = self.row(y).chars().nth(usize::from(x));
        assert_eq!(mark, Some('◎'), "{}", self.screen());
        self.click_at(x, y);
    }

    fn centre(&self) -> Option<String> {
        let v = self.diagram()?;
        v.centre().map(|c| v.shown.tables[c].name.clone())
    }
}

/// Opened around a table, the diagram reads every table's keys once; a
/// walk of five jumps (with the mouse and with `a`), back to the start
/// and forward again asks the database nothing.
#[tokio::test]
async fn a_walk_of_five_jumps_and_back_asks_nothing() {
    let mut s = Screen::new(120, 40, SHOP).await;
    let asked = s.count_questions();
    s.erd(":erd orders+").await;
    let read = asked.load(std::sync::atomic::Ordering::SeqCst);
    assert!(read > 0, "the keys were read");
    assert_eq!(s.drawn(), ["customers", "items", "orders"]);
    // The centre is outlined, in view, and named on the first row.
    assert_eq!(s.centre().as_deref(), Some("orders"));
    let v = s.diagram().expect("drawn");
    assert_eq!(v.found, v.centre());
    assert!(
        s.first_row().contains("Around orders: 1 step ▾"),
        "{}",
        s.first_row()
    );
    // Five jumps: three with the mouse, two with `a`.
    s.click_mark("items");
    assert_eq!(s.centre().as_deref(), Some("items"));
    assert_eq!(s.drawn(), ["items", "orders", "products"]);
    s.click_mark("products");
    assert_eq!(s.centre().as_deref(), Some("products"));
    s.click_mark("items");
    s.click_mark("orders");
    let customers = s
        .diagram()
        .and_then(|v| v.shown.tables.iter().position(|t| t.name == "customers"))
        .expect("drawn");
    s.app.tabs[s.app.tab]
        .view
        .diagram_mut()
        .expect("drawn")
        .found = Some(customers);
    s.key(KeyCode::Char('a'));
    assert_eq!(s.centre().as_deref(), Some("customers"));
    assert_eq!(s.drawn(), ["customers", "orders"]);
    assert_eq!(
        asked.load(std::sync::atomic::Ordering::SeqCst),
        read,
        "five jumps, no question"
    );
    // The editor follows what is drawn.
    let text = s.app.tabs[s.app.tab].editor.text();
    assert!(
        text.contains("customers {") && !text.contains("items {"),
        "{text}"
    );
    // Back five times, by key and by `‹ Back`: orders again.
    for _ in 0..2 {
        s.key(KeyCode::Char('b'));
    }
    for _ in 0..3 {
        s.click_in_pane("‹ Back");
    }
    assert_eq!(s.centre().as_deref(), Some("orders"));
    assert_eq!(s.drawn(), ["customers", "items", "orders"]);
    s.key(KeyCode::Char('b'));
    assert!(
        s.status().contains("Nothing to go back to"),
        "{}",
        s.status()
    );
    // Forward again.
    s.click_in_pane("Forward ›");
    assert_eq!(s.centre().as_deref(), Some("items"));
    s.key(KeyCode::Char('f'));
    assert_eq!(s.centre().as_deref(), Some("products"));
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), read);
}

/// Back returns to the place and the level of detail it left.
#[tokio::test]
async fn back_returns_with_its_place_and_level() {
    use crate::erd::Detail;
    let schema = web(30);
    let refs: Vec<&str> = schema.iter().map(String::as_str).collect();
    let mut s = Screen::new(80, 24, &refs).await;
    s.erd(":erd").await;
    let view = s.app.tabs[s.app.tab].view.diagram_mut().expect("drawn");
    view.set_detail(Detail::Names);
    view.scroll.offset = (7, 5);
    let t07 = view
        .shown
        .tables
        .iter()
        .position(|t| t.name == "t07")
        .expect("drawn");
    view.found = Some(t07);
    s.draw();
    let before = s.diagram().map(|v| (v.scroll.offset, v.found));
    s.key(KeyCode::Char('a'));
    assert_eq!(s.centre().as_deref(), Some("t07"));
    s.key(KeyCode::Char('d'));
    s.key(KeyCode::Char('g'));
    s.key(KeyCode::Enter);
    assert_eq!(s.diagram().map(|v| v.detail), Some(Detail::Columns));
    s.key(KeyCode::Char('b'));
    let view = s.diagram().expect("drawn");
    assert_eq!(view.detail, Detail::Names);
    assert!(view.picks.is_empty(), "the whole diagram");
    assert_eq!(Some((view.scroll.offset, view.found)), before);
}

/// The Around label's list draws one step, two, or the whole diagram;
/// leaving the centre for the whole diagram is a step back too.
#[tokio::test]
async fn steps_are_chosen_from_the_around_label() {
    let mut s = Screen::new(120, 40, SHOP).await;
    s.erd(":erd orders+").await;
    s.click_in_pane("Around orders: 1 step ▾");
    assert!(matches!(
        s.app.overlay,
        Some(Overlay::DiagramChoose { selected: 0, .. })
    ));
    s.click("2 steps");
    assert_eq!(s.drawn(), ["customers", "items", "orders", "products"]);
    assert!(s.first_row().contains("Around orders: 2 steps ▾"));
    // A jump keeps the steps.
    s.click_mark("products");
    assert!(s.first_row().contains("Around products: 2 steps ▾"));
    assert_eq!(s.drawn(), ["items", "orders", "products"]);
    // `s` opens the list too: the whole diagram.
    s.key(KeyCode::Char('s'));
    s.key(KeyCode::Char('G'));
    s.key(KeyCode::Enter);
    assert_eq!(s.drawn().len(), 5);
    assert!(
        s.first_row().contains("Around: all tables ▾"),
        "{}",
        s.first_row()
    );
    assert_eq!(s.centre(), None);
    s.click_in_pane("‹ Back");
    assert_eq!(s.centre().as_deref(), Some("products"));
    // From the whole diagram, one step around the outlined table.
    s.click_in_pane("Forward ›");
    s.key(KeyCode::Char('s'));
    s.key(KeyCode::Char('g'));
    s.key(KeyCode::Enter);
    assert!(
        s.status().contains("Outline a table first"),
        "{}",
        s.status()
    );
    s.click_mark("customers");
    assert_eq!(s.drawn(), ["customers", "orders"]);
    // The centre and the steps are saved with the tab (not the history).
    let saved = s.diagram().and_then(|v| v.saved()).expect("saved");
    assert_eq!(
        saved.as_diagram().map(|(_, picks)| picks),
        Some(tablecli_core::erd::Pick::parse("customers+"))
    );
}

/// `:erd orders++` restores around orders at two steps.
#[tokio::test]
async fn the_centre_and_steps_restore_with_the_tab() {
    let mut s = Screen::new(120, 40, SHOP).await;
    s.erd(":erd orders++").await;
    let saved = s.diagram().and_then(|v| v.saved()).expect("saved");
    let text = s.app.tabs[s.app.tab].editor.text();
    s.app.new_tab(Some("restored".into()));
    s.app.tabs[s.app.tab].editor.set_text(&text);
    s.app.tabs[s.app.tab].pending_view = Some(saved);
    s.app.rebuild_view_if_needed();
    s.settle().await;
    s.draw();
    assert_eq!(s.centre().as_deref(), Some("orders"));
    assert!(
        s.first_row().contains("Around orders: 2 steps ▾"),
        "{}",
        s.first_row()
    );
}

/// A table without any foreign key, either way, draws alone and says so.
#[tokio::test]
async fn a_table_without_relationships_draws_alone_and_says_so() {
    let mut s = Screen::new(120, 40, SHOP).await;
    s.erd(":erd notes+").await;
    assert_eq!(s.drawn(), ["notes"]);
    assert!(
        s.first_row().contains("notes has no relation"),
        "{}",
        s.first_row()
    );
    assert!(s.status().contains("no relationships"), "{}", s.status());
}

/// A diagram of named tables (no `+`) doesn't hold every table's keys:
/// the first jump reads them once, and the ones after ask nothing.
#[tokio::test]
async fn a_diagram_of_named_tables_reads_the_keys_once_for_jumps() {
    let mut s = Screen::new(120, 40, SHOP).await;
    s.erd(":erd orders products").await;
    let asked = s.count_questions();
    s.click_mark("products");
    s.settle().await;
    s.draw();
    assert_eq!(s.centre().as_deref(), Some("products"));
    let read = asked.load(std::sync::atomic::Ordering::SeqCst);
    assert!(read > 0, "read once");
    s.click_mark("items");
    s.click_in_pane("‹ Back");
    s.click_in_pane("‹ Back");
    assert_eq!(s.drawn(), ["orders", "products"], "{}", s.status());
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), read);
}

/// The first row's labels at 80×24 with the catalog shown: all there,
/// clickable, a long centre's name cut; and at any size nothing panics.
#[tokio::test]
async fn the_first_row_fits_a_small_screen() {
    let long = "a_table_with_a_rather_long_name_for_a_small_screen";
    let schema = [
        format!("create table {long}(id integer primary key)"),
        format!("create table b(id integer primary key, a integer references {long}(id))"),
    ];
    let refs: Vec<&str> = schema.iter().map(String::as_str).collect();
    let mut s = Screen::new(80, 24, &refs).await;
    s.erd(&format!(":erd {long}+")).await;
    let row = s.first_row();
    assert!(row.starts_with("Detail"), "{row}");
    assert!(row.contains("…"), "{row}");
    assert!(row.contains("‹") && row.contains("›"), "{row}");
    let labels = s.diagram().map(|v| v.drawn.labels.len());
    assert_eq!(labels, Some(4), "{row}");
    for (w, h) in [(1, 1), (20, 4), (40, 6), (80, 24), (300, 80)] {
        s.term.backend_mut().resize(w, h);
        s.term
            .resize(ratatui::layout::Rect::new(0, 0, w, h))
            .expect("resize");
        s.draw();
    }
}
