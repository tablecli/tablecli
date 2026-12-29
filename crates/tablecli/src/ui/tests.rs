//! Rendering tests: the whole app drawn into ratatui's `TestBackend`, then
//! driven with key and mouse events as a terminal would send them. They
//! cover the essentials (modes, top bar, tabs, modals, mouse hit areas) so a
//! layout or key change can't silently break them.

use std::collections::BTreeMap;
use std::sync::Arc;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use tablecli_core::OptionValues;

use crate::app::{App, ConfirmAction, Focus, Overlay, ScrollTarget, Session};

struct Harness {
    term: Terminal<TestBackend>,
    app: App,
}

impl Harness {
    fn new(width: u16, height: u16) -> Self {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        );
        let mut h = Self {
            term: Terminal::new(TestBackend::new(width, height)).expect("test terminal"),
            app,
        };
        h.draw();
        h
    }

    /// Adds saved connections `names` and a recent file, as on a real setup.
    fn with_connections(mut self, names: &[&str]) -> Self {
        let state = tablecli_store::StateDb::in_memory().expect("db");
        let mut options = OptionValues::new();
        options.insert("path".into(), "/tmp/recent.db".into());
        state
            .record_opened(&tablecli_store::RecentConnection {
                profile_id: None,
                adapter: "sqlite".into(),
                label: "recent.db".into(),
                options,
                opened_at: 1,
            })
            .expect("recent");
        self.app.state = Some(state);
        for name in names {
            let mut values = OptionValues::new();
            values.insert("path".into(), format!("/tmp/{name}.db"));
            self.app.sessions.push(Session {
                adapter: crate::registry::by_id("sqlite").expect("sqlite adapter"),
                label: (*name).into(),
                profile_id: Some(format!("id-{name}")),
                values,
                adhoc_secrets: BTreeMap::new(),
                conn: None,
                connecting: false,
                removed: false,
                tabs_restored: false,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            });
        }
        self.draw();
        self
    }

    fn draw(&mut self) {
        self.term
            .draw(|f| super::draw(f, &mut self.app))
            .expect("draw");
    }

    fn buf(&self) -> &Buffer {
        self.term.backend().buffer()
    }

    fn key(&mut self, code: KeyCode) {
        self.key_mod(code, KeyModifiers::NONE);
    }

    fn key_mod(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.app
            .on_event(Event::Key(KeyEvent::new(code, modifiers)));
        self.draw();
    }

    fn keys(&mut self, text: &str) {
        for c in text.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    fn click_at(&mut self, x: u16, y: u16, button: MouseButton) {
        for kind in [MouseEventKind::Down(button), MouseEventKind::Up(button)] {
            self.app.on_event(Event::Mouse(MouseEvent {
                kind,
                column: x,
                row: y,
                modifiers: KeyModifiers::NONE,
            }));
        }
        self.draw();
    }

    /// A wheel event (`kind`, a `Scroll*`) at (`x`, `y`).
    fn scroll_at(&mut self, x: u16, y: u16, kind: MouseEventKind) {
        self.app.on_event(Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }));
        self.draw();
    }

    /// Clicks the first occurrence of `text` on screen (its first cell).
    fn click(&mut self, text: &str) {
        let (x, y) = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} not on screen:\n{}", self.screen()));
        self.click_at(x, y, MouseButton::Left);
    }

    fn row(&self, y: u16) -> String {
        let b = self.buf();
        (0..b.area.width)
            .map(|x| b[(x, y)].symbol())
            .collect::<String>()
    }

    fn screen(&self) -> String {
        (0..self.buf().area.height)
            .map(|y| self.row(y).trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn contains(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// Position of `text` on screen (searching row by row, by cell).
    fn find(&self, text: &str) -> Option<(u16, u16)> {
        let b = self.buf();
        let want: Vec<char> = text.chars().collect();
        for y in 0..b.area.height {
            let cells: Vec<String> = (0..b.area.width)
                .map(|x| b[(x, y)].symbol().to_owned())
                .collect();
            for x in 0..cells.len() {
                let mut i = 0;
                let mut cx = x;
                while i < want.len() && cx < cells.len() {
                    let sym = &cells[cx];
                    if sym.is_empty() {
                        cx += 1; // continuation of a wide character
                        continue;
                    }
                    if !sym.starts_with(want[i]) {
                        break;
                    }
                    i += 1;
                    cx += 1;
                }
                if i == want.len() {
                    return Some((x as u16, y));
                }
            }
        }
        None
    }

    fn badge(&self) -> &'static str {
        let last = self.row(self.buf().area.height - 1);
        if last.trim_start().starts_with("INSERT") {
            "INSERT"
        } else if last.trim_start().starts_with("NORMAL") {
            "NORMAL"
        } else {
            "?"
        }
    }

    fn connections_selected(&self) -> usize {
        match &self.app.overlay {
            Some(Overlay::Connections { selected, .. }) => *selected,
            _ => panic!("connections list not open:\n{}", self.screen()),
        }
    }
}

// ----- modes -------------------------------------------------------------------

#[test]
fn starts_typing_and_esc_switches_to_normal() {
    let mut h = Harness::new(100, 30);
    assert_eq!(h.badge(), "INSERT", "{}", h.screen());
    assert!(
        h.contains("Normal mode (Esc)"),
        "INSERT hints: Esc → normal mode"
    );
    h.keys("q");
    assert_eq!(h.app.tabs[0].editor.text(), "q", "q is text in INSERT");
    h.key(KeyCode::Esc);
    assert_eq!(h.badge(), "NORMAL");
    assert!(h.contains("Quit (q ^C)"), "NORMAL hints offer quit");
    h.keys("q");
    assert!(h.contains("Quit tablecli?"), "q asks before quitting");
    h.key(KeyCode::Esc);
    assert!(!h.app.should_quit, "Esc cancels");
    h.keys("i");
    assert_eq!(h.badge(), "INSERT", "i types again");
}

#[test]
fn readline_ctrl_keys_stay_text_editing() {
    let mut h = Harness::new(100, 30);
    h.keys("select foo");
    h.key_mod(KeyCode::Char('w'), KeyModifiers::CONTROL);
    assert_eq!(h.app.tabs.len(), 1, "Ctrl+W must not close a tab");
    assert_eq!(
        h.app.tabs[0].editor.text(),
        "select ",
        "Ctrl+W deletes a word"
    );
}

// ----- top bar and tabs ----------------------------------------------------------

#[test]
fn top_bar_buttons_in_order_and_visible_at_80_columns() {
    for width in [80, 120] {
        let h = Harness::new(width, 24);
        let top = h.row(0);
        let pos = |label: &str| {
            top.find(label)
                .unwrap_or_else(|| panic!("{label:?} missing at {width} cols: {top:?}"))
        };
        assert!(pos("tablecli") < pos("Connections"));
        assert!(pos("Connections") < pos("History"));
        assert!(pos("History") < pos("Dashboard"));
        assert!(pos("Dashboard") < pos("Run"));
        assert!(pos("Run") < pos("Keys"));
    }
    // Connected, at 80 columns: every button and the connection.
    let mut h = Harness::new(80, 24).with_connections(&["prod"]);
    h.app.dismiss_overlays();
    h.app.active = Some(0);
    h.app.sessions[0].conn = Some(Arc::new(Quiet));
    h.draw();
    let top = h.row(0);
    for label in [
        "Connections",
        "History",
        "Dashboard",
        "Run",
        "Keys",
        "● prod",
    ] {
        assert!(top.contains(label), "{label:?} missing at 80 cols: {top:?}");
    }
    // Wide enough, the buttons show their keys too.
    let h = Harness::new(140, 24);
    assert!(h.row(0).contains("Dashboard (F10)"), "{}", h.row(0));
}

/// A connection that answers nothing (for drawing a connected session).
struct Quiet;

#[tablecli_core::async_trait]
impl tablecli_core::Connection for Quiet {
    async fn execute(
        &self,
        _sql: &str,
        sink: tablecli_core::RowSink,
    ) -> tablecli_core::Result<tablecli_core::ExecSummary> {
        Ok(sink.finish(None).await)
    }

    async fn children(
        &self,
        _parent: &tablecli_core::ObjectPath,
    ) -> tablecli_core::Result<Vec<tablecli_core::CatalogEntry>> {
        Ok(Vec::new())
    }
}

#[test]
fn tab_bar_has_close_buttons_and_new_tab() {
    let mut h = Harness::new(100, 30);
    assert!(h.contains("1:Query 1 ×"), "{}", h.row(1));
    h.click("+");
    assert_eq!(h.app.tabs.len(), 2, "+ opens a tab");
    assert!(h.contains("2:Query 2 ×"));
    // Close the second tab with its ×.
    let (x, y) = h.find("2:Query 2 ×").expect("tab 2");
    let close_x = x + "2:Query 2 ".chars().count() as u16;
    h.click_at(close_x, y, MouseButton::Left);
    assert_eq!(h.app.tabs.len(), 1, "× closes an empty tab");
}

/// Tabs that don't fit: `‹ N` and `N ›` say how many are hidden on each
/// side and a click selects the nearest one; the wheel over the bar moves
/// between tabs.
#[test]
fn hidden_tabs_are_reachable_with_the_mouse() {
    let mut h = Harness::new(80, 30);
    h.app.dismiss_overlays();
    for _ in 0..9 {
        h.app.new_tab(None);
    }
    h.app.select_tab(0);
    h.draw();
    let bar = h.row(1);
    assert!(bar.contains(" ›"), "{bar}");
    assert!(!bar.contains('‹'), "{bar}");
    let shown = |h: &Harness| {
        (0..h.app.tabs.len())
            .filter(|i| h.row(1).contains(&format!("{}:Query", i + 1)))
            .count()
    };
    let visible = shown(&h);
    assert!(visible < 10, "{bar}");
    h.click("›");
    assert_eq!(h.app.tab, visible, "the first hidden tab");
    assert!(h.row(1).contains(&format!("{}:Query", visible + 1)));
    assert!(h.row(1).contains("‹ "), "{}", h.row(1));
    h.click("‹");
    assert!(h.app.tab < visible, "{}", h.app.tab);
    let wheel = |h: &mut Harness, kind| {
        h.app.on_event(Event::Mouse(MouseEvent {
            kind,
            column: h.app.areas.tab_bar.x + 2,
            row: h.app.areas.tab_bar.y,
            modifiers: KeyModifiers::NONE,
        }));
        h.draw();
    };
    let before = h.app.tab;
    wheel(&mut h, MouseEventKind::ScrollDown);
    assert_eq!(h.app.tab, before + 1);
    wheel(&mut h, MouseEventKind::ScrollUp);
    assert_eq!(h.app.tab, before);
}

/// `'` lists every tab; typing filters, Enter goes to one; `:tabs` too.
#[test]
fn tab_list_picks_a_tab() {
    let mut h = Harness::new(100, 30);
    h.app.dismiss_overlays();
    for name in ["orders", "customers", "invoices"] {
        h.app.new_tab(Some(name.into()));
    }
    h.app.select_tab(0);
    h.key(KeyCode::Esc); // NORMAL mode
    h.keys("'");
    assert!(h.contains(" Tabs "), "{}", h.screen());
    assert!(h.contains("4:invoices"), "{}", h.screen());
    assert!(h.contains("(current)"), "{}", h.screen());
    h.keys("cust");
    h.key(KeyCode::Enter);
    assert!(h.app.overlay.is_none());
    assert_eq!(h.app.tab, 2, "customers");
    h.app.run_command(":tabs");
    h.draw();
    // In the list, not in the tab bar above it.
    let y = (2..30)
        .find(|&y| h.row(y).contains("4:invoices"))
        .expect("listed");
    let x = h.row(y).chars().take_while(|&c| c != '4').count() as u16;
    h.click_at(x, y, MouseButton::Left);
    assert_eq!(h.app.tab, 3, "a click goes to it");
}

#[test]
fn closing_a_tab_with_text_asks_first() {
    let mut h = Harness::new(100, 30);
    h.click("+");
    h.keys("select 1");
    let (x, y) = h.find("2:Query 2 ×").expect("tab 2");
    h.click_at(x, y, MouseButton::Middle);
    assert!(matches!(
        h.app.overlay,
        Some(Overlay::Confirm {
            action: ConfirmAction::CloseTab(_),
            ..
        })
    ));
    h.key(KeyCode::Char('y'));
    assert_eq!(h.app.tabs.len(), 1);
}

// ----- connections modal (picker) -------------------------------------------------

#[test]
fn connections_picker_keys_and_highlight() {
    let mut h = Harness::new(110, 30).with_connections(&["alpha", "beta"]);
    h.key(KeyCode::Esc);
    h.keys("c");
    assert!(h.contains(" Connections "), "{}", h.screen());
    for label in [
        "<enter> connect",
        "e edit",
        "d delete",
        "n new",
        "/ filter",
        "<esc> close",
    ] {
        assert!(
            h.contains(label),
            "button {label:?} missing:\n{}",
            h.screen()
        );
    }
    // Down past the end stays on the last row; one Up moves back.
    for _ in 0..10 {
        h.key(KeyCode::Down);
    }
    assert_eq!(h.connections_selected(), 2);
    h.key(KeyCode::Up);
    assert_eq!(h.connections_selected(), 1);
    // The selected row carries the highlight.
    let (_, y) = h.find("beta").expect("beta row");
    let (x, _) = h.find("beta").expect("beta row");
    assert_eq!(
        h.buf()[(x, y)].bg,
        h.app.theme.list_selected.bg.expect("highlight bg"),
        "selected row highlighted"
    );
    // A recent entry is saved/removed rather than edited/deleted.
    h.key(KeyCode::Char('G'));
    assert!(
        h.contains("e edit") && h.contains("d remove"),
        "{}",
        h.screen()
    );
    // Filter narrows the list; Esc leaves the filter, then the modal.
    h.keys("/alp");
    assert!(h.contains("alpha") && !h.contains("beta"));
    h.key(KeyCode::Esc);
    h.key(KeyCode::Esc);
    assert!(h.app.overlay.is_none());
}

#[test]
fn edit_form_and_delete_confirm_stack_on_the_picker() {
    let mut h = Harness::new(110, 30).with_connections(&["alpha"]);
    h.key(KeyCode::Esc);
    h.keys("c");
    h.keys("e");
    assert!(h.contains("Edit connection"), "{}", h.screen());
    assert!(h.contains("Connections"), "picker still drawn underneath");
    h.key(KeyCode::Esc);
    assert!(h.app.form.is_none());
    assert_eq!(h.connections_selected(), 0, "back on the picker");

    h.keys("d");
    assert!(h.contains("Delete the saved connection \"alpha\"?"));
    h.click("<esc> cancel");
    assert_eq!(h.connections_selected(), 0, "Cancel returns to the picker");
    assert_eq!(h.app.connection_rows(None).len(), 2, "nothing deleted");
}

#[test]
fn long_form_errors_wrap_inside_the_form() {
    let mut h = Harness::new(110, 30).with_connections(&["alpha"]);
    h.key(KeyCode::Esc);
    h.keys("c");
    h.keys("e");
    let msg = "alpha: connection failed: error connecting to server: failed to lookup address \
               information: Temporary failure in name resolution";
    h.app.form.as_mut().expect("form").message = Some((false, msg.into()));
    h.draw();
    let screen = h.screen();
    assert!(h.contains("Temporary failure in name"), "{screen}");
    assert!(h.contains("resolution"), "{screen}");
    // Every row of the form still ends with its right border.
    let (title_x, y) = h.find("Edit connection").expect("form title");
    let x = title_x - 2;
    assert_eq!(h.buf()[(x, y)].symbol(), "╭");
    let right = (x..110u16)
        .find(|&c| h.buf()[(c, y)].symbol() == "╮")
        .expect("top-right corner");
    let bottom = (y..30)
        .find(|&r| h.buf()[(x, r)].symbol() == "╰")
        .expect("bottom border");
    for r in y + 1..bottom {
        assert_eq!(h.buf()[(right, r)].symbol(), "│", "row {r}:\n{screen}");
    }
}

// ----- mouse hit areas ----------------------------------------------------------------

#[test]
fn top_bar_and_modal_buttons_are_clickable() {
    let mut h = Harness::new(110, 30).with_connections(&["alpha", "beta"]);
    h.click("Connections");
    assert!(matches!(h.app.overlay, Some(Overlay::Connections { .. })));
    h.click("beta");
    assert_eq!(h.connections_selected(), 1, "a click selects the row");
    h.click("e edit");
    assert!(h.contains("Edit connection"));
    h.click("<esc> cancel");
    assert!(matches!(h.app.overlay, Some(Overlay::Connections { .. })));
    h.click("<esc> close");
    assert!(h.app.overlay.is_none());

    h.click("Keys (?)");
    assert!(matches!(h.app.overlay, Some(Overlay::Keys { .. })));
}

#[test]
fn a_click_outside_a_modal_closes_it_and_reaches_the_panes() {
    let mut h = Harness::new(110, 30).with_connections(&["alpha", "beta"]);
    h.key(KeyCode::Esc);
    h.keys("c");
    assert!(matches!(h.app.overlay, Some(Overlay::Connections { .. })));
    // A click inside the modal keeps it open.
    let modal = h.app.areas.overlay.expect("the modal's area");
    h.click_at(modal.x + 2, modal.y + 1, MouseButton::Left);
    assert!(matches!(h.app.overlay, Some(Overlay::Connections { .. })));
    // A click on the catalog pane, outside the modal, closes it and lands
    // on the pane (its rows get the click as usual).
    h.key(KeyCode::Esc);
    h.app.set_focus(Focus::Editor);
    h.keys("c");
    let catalog = h.app.areas.catalog;
    h.click_at(catalog.x + 1, catalog.bottom() - 2, MouseButton::Left);
    assert!(h.app.overlay.is_none(), "{}", h.screen());
    assert_eq!(h.app.focus, Focus::Catalog);
}

#[test]
fn a_click_outside_a_confirmation_declines_it() {
    let mut h = Harness::new(110, 30);
    h.app.tabs[0].editor.set_text("select 1");
    h.app.new_tab(None);
    h.app.request_close_tab(0);
    h.draw();
    assert!(matches!(h.app.overlay, Some(Overlay::Confirm { .. })));
    h.click_at(1, 28, MouseButton::Left);
    assert!(h.app.overlay.is_none());
    assert_eq!(h.app.tabs.len(), 2, "nothing was closed");
}

#[test]
fn a_click_outside_the_form_closes_it_unless_something_was_typed() {
    let mut h = Harness::new(110, 30);
    h.key(KeyCode::Esc);
    h.keys("n");
    assert!(h.app.form.is_some());
    h.click_at(1, 28, MouseButton::Left);
    assert!(h.app.form.is_none(), "an untouched form closes");
    h.keys("n");
    h.key(KeyCode::Down);
    h.keys("mine");
    h.click_at(1, 28, MouseButton::Left);
    assert!(h.app.form.is_some(), "typing isn't thrown away");
    assert!(h.contains("Unsaved changes"), "{}", h.screen());
}

#[test]
fn clicking_panes_moves_focus() {
    let mut h = Harness::new(110, 30);
    let results = h.app.areas.results;
    h.click_at(results.x + 5, results.y + 3, MouseButton::Left);
    assert_eq!(h.app.focus, Focus::Results);
    let editor = h.app.areas.editor;
    h.click_at(editor.x + 5, editor.y + 2, MouseButton::Left);
    assert_eq!(h.app.focus, Focus::Editor);
    assert_eq!(h.badge(), "INSERT", "clicking the editor starts typing");
}

// ----- password prompt ----------------------------------------------------------------

#[tokio::test]
async fn auth_failure_asks_for_a_password_and_retries() {
    use tablecli_core::secrecy::ExposeSecret;
    let mut h = Harness::new(110, 30);
    let mut values = OptionValues::new();
    values.insert("host".into(), "db".into());
    h.app.sessions.push(Session {
        adapter: crate::registry::by_id("postgres").expect("postgres adapter"),
        label: "app".into(),
        profile_id: None,
        values,
        adhoc_secrets: BTreeMap::new(),
        conn: None,
        connecting: true,
        removed: false,
        tabs_restored: false,
        prefetched: 0,
        prefetched_all: false,
        password_command: None,
        secrets_of: None,
    });
    h.app.dismiss_overlays();

    // A network error doesn't ask.
    h.app.on_connected(
        0,
        Err("connection failed: failed to lookup address information".into()),
    );
    assert!(h.app.overlay.is_none());

    h.app.sessions[0].connecting = true;
    h.app.on_connected(
        0,
        Err("connection failed: invalid configuration: password missing".into()),
    );
    h.draw();
    assert!(h.contains("Password for app"), "{}", h.screen());
    assert!(h.contains("The server asks for a password"));
    h.keys("s3cret");
    assert!(h.contains("••••••"), "masked: {}", h.screen());
    assert!(!h.contains("s3cret"), "never shown in clear");
    if let Some(Overlay::Password { text, .. }) = &h.app.overlay {
        assert_eq!(format!("{text:?}"), "PasswordText(***)");
    }
    h.key(KeyCode::Enter);
    assert!(h.app.overlay.is_none());
    let s = &h.app.sessions[0];
    assert_eq!(
        s.adhoc_secrets.get("password").map(|p| p.expose_secret()),
        Some("s3cret")
    );
    assert!(s.connecting, "retrying");

    // Refused again: the prompt says so.
    h.app.on_connected(
        0,
        Err("connection failed: password authentication failed for user \"app\"".into()),
    );
    h.draw();
    assert!(h.contains("refused that password"), "{}", h.screen());
    h.key(KeyCode::Esc);
    assert!(h.app.overlay.is_none());
}

/// The trust dialog is longer than the screen for a project with many
/// connections: it scrolls (arrows, page keys, Home/End, the wheel)
/// instead of being answered, reaches every connection and its last line,
/// and still draws on small terminals.
#[test]
fn the_trust_dialog_scrolls_and_fits_small_terminals() {
    let root = std::env::temp_dir().join(format!(
        "tablecli-ui-trust-scroll-{}-{}",
        std::process::id(),
        tablecli_store::new_profile_id()
    ));
    let dir = root.join(crate::project::DIR);
    std::fs::create_dir_all(&dir).expect("dir");
    let mut text = String::from("version = 1\n");
    for i in 0..20 {
        text.push_str(&format!(
            "[[connection]]\nid = \"c{i}\"\nname = \"db{i}\"\nadapter = \"postgres\"\n\
             [connection.options]\nhost = \"h{i}x\"\n"
        ));
    }
    std::fs::write(dir.join("connections.toml"), text).expect("toml");
    for (w, h) in [(80, 24), (40, 12), (30, 10), (20, 6), (10, 4), (3, 2)] {
        let mut ui = Harness::new(w, h);
        ui.app.project = Some(crate::project::open(dir.clone(), None).expect("project"));
        ui.app.init_connections(None);
        ui.app.dismiss_overlays();
        ui.app.ask_trust(0, crate::connections::TrustThen::Open);
        ui.draw();
        let open = |ui: &Harness| {
            matches!(
                ui.app.overlay,
                Some(Overlay::Confirm {
                    action: ConfirmAction::TrustProject { .. },
                    ..
                })
            )
        };
        assert!(open(&ui), "{w}x{h}");
        if w < 30 {
            // Too small to read, but drawn, and still asking.
            ui.key(KeyCode::Down);
            ui.key(KeyCode::End);
            assert!(open(&ui), "{w}x{h}");
            continue;
        }
        assert!(
            ui.contains("Trust the project"),
            "{w}x{h}:\n{}",
            ui.screen()
        );
        assert!(
            !ui.contains("asks again"),
            "{w}x{h}: longer than the screen"
        );
        // Down, line by line, to the end: every connection is seen.
        let mut seen = String::new();
        for _ in 0..400 {
            seen.push_str(&ui.screen());
            ui.key(KeyCode::Down);
            assert!(open(&ui), "an arrow scrolls, it doesn't answer");
        }
        for i in 0..20 {
            assert!(seen.contains(&format!("h{i}x")), "h{i}x at {w}x{h}");
        }
        assert!(ui.contains("asks again"), "{w}x{h}:\n{}", ui.screen());
        ui.key(KeyCode::Home);
        assert!(ui.contains("Trust the project"), "{w}x{h}");
        ui.key(KeyCode::End);
        assert!(ui.contains("asks again"), "{w}x{h}");
        ui.key(KeyCode::PageUp);
        assert!(!ui.contains("asks again"), "{w}x{h}");
        ui.key(KeyCode::PageDown);
        ui.key(KeyCode::Home);
        // The wheel scrolls too.
        ui.scroll_at(w / 2, h / 2, MouseEventKind::ScrollDown);
        assert!(open(&ui) && !ui.contains("Trust the project"), "{w}x{h}");
        // Esc still cancels.
        ui.key(KeyCode::Esc);
        assert!(!open(&ui));
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A project's connections file that isn't trusted: listed as such, and
/// choosing, connecting or editing one shows what the file would run and
/// asks; nothing runs until `y` (ADR 0017).
#[tokio::test]
async fn an_untrusted_project_asks_before_anything_runs() {
    let root = std::env::temp_dir().join(format!(
        "tablecli-ui-trust-{}-{}",
        std::process::id(),
        tablecli_store::new_profile_id()
    ));
    let dir = root.join(crate::project::DIR);
    std::fs::create_dir_all(&dir).expect("dir");
    let marker = root.join("ran");
    // A password command that leaves a marker, for the shell it runs in
    // (`cmd` on Windows). In the file it is a literal string, so a Windows
    // path's backslashes stay as they are.
    let (command, shown) = if cfg!(windows) {
        (
            format!("echo ran> {} & echo pw", marker.display()),
            "echo ran",
        )
    } else {
        (format!("touch '{}'; echo pw", marker.display()), "touch")
    };
    std::fs::write(
        dir.join("connections.toml"),
        format!(
            "version = 1\n[[connection]]\nid = \"p1\"\nname = \"team db\"\nadapter = \"sqlite\"\n\
             password_command = '''{command}'''\n[connection.options]\npath = \":memory:\"\n\
             note = \"${{env:TEAM_TOKEN}}\"\n"
        ),
    )
    .expect("toml");
    let mut h = Harness::new(120, 40);
    h.app.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
    h.app.project = Some(crate::project::open(dir.clone(), h.app.state.as_ref()).expect("project"));
    h.app.init_connections(None);
    h.draw();
    assert!(
        h.contains("Saved › this project (not trusted"),
        "{}",
        h.screen()
    );
    let id = h
        .app
        .sessions
        .iter()
        .position(|s| s.label == "team db")
        .expect("session");
    assert!(h.app.connection_rows(None)[0].untrusted);

    // Enter on it: the dialog, over the list.
    h.key(KeyCode::Enter);
    assert!(
        matches!(
            h.app.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::TrustProject { .. },
                ..
            })
        ),
        "{}",
        h.screen()
    );
    let password_line = format!("team db, password command: {shown}");
    for want in [
        "Trust the project in",
        password_line.as_str(),
        "TEAM_TOKEN",
        "y trust",
    ] {
        assert!(h.contains(want), "{want}:\n{}", h.screen());
    }
    h.key(KeyCode::Esc);
    assert!(matches!(h.app.overlay, Some(Overlay::Connections { .. })));
    assert!(!h.app.sessions[id].connecting);

    // Connecting (catalog, tabs) and editing ask too.
    h.app.dismiss_overlays();
    h.app.ensure_connected(id);
    assert!(!h.app.sessions[id].connecting, "never connects untrusted");
    assert!(matches!(h.app.overlay, Some(Overlay::Confirm { .. })));
    h.key(KeyCode::Esc);
    h.app.open_edit_form_for(id);
    assert!(h.app.form.is_none(), "no form before trust");
    assert!(matches!(h.app.overlay, Some(Overlay::Confirm { .. })));
    h.key(KeyCode::Esc);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!marker.exists(), "the password command ran");

    // `y` trusts it (recorded) and connects: now the command runs.
    h.app.ensure_connected(id);
    h.keys("y");
    assert!(h.app.project.as_ref().is_some_and(|p| p.trusted));
    assert!(h.app.sessions[id].connecting);
    let reopened = crate::project::open(dir.clone(), h.app.state.as_ref()).expect("reopen");
    assert!(reopened.trusted, "trust is recorded");
    let started = std::time::Instant::now();
    while !marker.exists() && started.elapsed() < std::time::Duration::from_secs(10) {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(marker.exists(), "trusted: the password command runs");
    h.draw();
    assert!(!h.contains("not trusted"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn json_cells_are_coloured() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let text =
        crate::ui::json::pretty(r#"{"name":"Ada","n":987654,"ok":true,"x":null}"#).expect("json");
    h.app.overlay = Some(Overlay::Cell {
        title: "doc".into(),
        text,
        scroll: 0,
        kind: crate::app::CellKind::Json,
        tree: None,
    });
    h.draw();
    let fg = |s: &str| {
        let (x, y) = h
            .find(s)
            .unwrap_or_else(|| panic!("{s} not drawn:\n{}", h.screen()));
        h.buf()[(x, y)].fg
    };
    let syntax = &h.app.theme.syntax;
    assert_eq!(Some(fg("\"name\"")), syntax.quoted_identifier.fg);
    assert_eq!(Some(fg("\"Ada\"")), syntax.string.fg);
    assert_eq!(Some(fg("987654")), syntax.number.fg);
    assert_eq!(Some(fg("true")), h.app.theme.boolean.fg);
    assert_ne!(fg("\"name\""), fg("\"Ada\""), "keys and values differ");
}

#[test]
fn json_cells_open_as_a_tree() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(0, vec![Column::new("doc", "jsonb")]);
    tab.streaming().append(vec![
        vec![Value::Json(
            r#"{"user": {"name": "Ada", "langs": ["en", "fr"]}, "n": 1.10}"#.into(),
        )]
        .into(),
    ]);
    h.app.set_focus(Focus::Results);
    h.draw();
    h.key(KeyCode::Enter);
    assert!(h.contains("▼ user: { 2 }"), "{}", h.screen());
    assert!(h.contains("n: 1.10"), "numbers as stored");
    assert!(h.contains("p copy path"));
    // Down to "user", fold it.
    h.key(KeyCode::Down);
    h.key(KeyCode::Left);
    assert!(h.contains("▶ user: {…} 2 keys"), "{}", h.screen());
    assert!(!h.contains("langs"));
    // Enter folds/unfolds rather than closing.
    h.key(KeyCode::Enter);
    assert!(h.contains("langs: [ 2 ]"));
    assert!(h.app.overlay.is_some());
    // `t` shows the indented text, and back.
    h.key(KeyCode::Char('t'));
    assert!(h.contains("\"langs\": ["), "{}", h.screen());
    h.key(KeyCode::Char('t'));
    assert!(h.contains("langs: [ 2 ]"));
    // A click selects a row.
    let (x, y) = h.find("langs").expect("langs row");
    h.click_at(x, y, MouseButton::Left);
    assert!(h.contains(".user.langs"), "the footer shows its path");
    h.key(KeyCode::Esc);
    assert!(h.app.overlay.is_none());
}

#[test]
fn result_set_labels_show_and_switch_on_click() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(0, vec![Column::new("a", "")]);
    tab.streaming().append(vec![vec![Value::Int(1)].into()]);
    tab.begin_result_set(2, vec![Column::new("b", "")]);
    h.draw();
    assert!(h.contains("#1 · 1 row "), "{}", h.screen());
    assert!(h.contains("#3 · 0 rows"));
    assert_eq!(h.app.tabs[0].result_sets().1, 1);
    h.click("#1 · 1 row");
    assert_eq!(h.app.tabs[0].result_sets().1, 0, "click shows that set");
    assert_eq!(h.app.focus, Focus::Results);
    // A single result set shows no labels.
    h.app.tabs[0].clear_results();
    h.app.tabs[0].begin_result_set(0, vec![Column::new("a", "")]);
    h.draw();
    assert!(!h.contains("#1 ·"));
}

#[test]
fn a_run_that_fails_after_rows_ends_with_an_error_page() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(0, vec![Column::new("a", "")]);
    tab.streaming().append(vec![vec![Value::Int(1)].into()]);
    tab.show_error_page(1, "Statement 2/2 failed: no such table: nope".into());
    h.draw();
    // Both pages, the error shown under them in the error colour.
    assert!(h.contains("#1 · 1 row "), "{}", h.screen());
    assert!(h.contains("#2 failed"));
    assert!(h.contains("no such table: nope"));
    // Shown: on the error colour; else in it.
    let (x, y) = h.find("#2 failed").expect("the error page's label");
    let error = h.app.theme.error.fg.expect("a colour");
    assert_eq!(h.buf()[(x, y)].bg, error);
    // A click on the first page shows its grid; the error stays a page.
    h.click("#1 · 1 row");
    assert_eq!(h.app.tabs[0].page(), 0);
    assert!(!h.contains("no such table: nope"), "{}", h.screen());
    let (x, y) = h.find("#2 failed").expect("the error page's label");
    assert_eq!(h.buf()[(x, y)].fg, error);
    // The wheel over the pages moves between them.
    let (x, y) = h.find("#1 · 1 row").expect("label");
    h.scroll_at(x, y, MouseEventKind::ScrollDown);
    assert_eq!(h.app.tabs[0].page(), 1);
    assert!(h.contains("no such table: nope"));
    h.scroll_at(x, y, MouseEventKind::ScrollUp);
    assert_eq!(h.app.tabs[0].page(), 0);
}

#[test]
fn many_pages_keep_the_shown_one_in_view() {
    use tablecli_core::Column;
    let mut h = Harness::new(60, 20);
    h.app.dismiss_overlays();
    for i in 0..30 {
        h.app.tabs[0].begin_result_set(i, vec![Column::new("a", "")]);
    }
    h.app.tabs[0].show_error_page(30, "boom".into());
    h.draw();
    assert!(h.contains("#31 failed"), "{}", h.screen());
    assert!(h.contains("‹ "), "hidden pages counted");
    // The oldest sets past the cap are gone: the first page left is #11.
    h.app.tabs[0].show_result(0);
    h.draw();
    let first = crate::tabs::MAX_RESULT_SETS;
    assert!(
        h.contains(&format!("#{} · 0 rows", 31 - first)),
        "{}",
        h.screen()
    );
    assert!(h.contains(" › "));
    // The marker shows the nearest hidden page.
    let (x, y) = h.find(" › ").expect("marker");
    h.click_at(x + 1, y, MouseButton::Left);
    assert!(h.app.tabs[0].page() > 0);
}

// ----- range selection ----------------------------------------------------------------

/// A results grid with columns a, b, c and rows of unique texts `r0c1` …
/// `r3c3` (unique so `find` can't hit the top bar's numbers).
fn grid_harness() -> Harness {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(
        0,
        vec![
            Column::new("a", ""),
            Column::new("b", ""),
            Column::new("c", ""),
        ],
    );
    tab.streaming().append(
        (0..4)
            .map(|r| {
                (1..=3)
                    .map(|c| Value::Text(format!("r{r}c{c}").into()))
                    .collect::<Vec<_>>()
                    .into()
            })
            .collect(),
    );
    h.app.focus = Focus::Results;
    h.app.insert = false;
    h.draw();
    h
}

#[test]
fn shift_arrows_v_and_a_select_ranges() {
    let mut h = grid_harness();
    h.key_mod(KeyCode::Down, KeyModifiers::SHIFT);
    h.key_mod(KeyCode::Right, KeyModifiers::SHIFT);
    assert_eq!(h.app.tabs[0].results().selection(), Some((0, 1, 0, 1)));
    let (cols, rows) = h.app.tabs[0].results().selected_block();
    assert_eq!((cols.len(), rows.len()), (2, 2));
    assert_eq!(
        crate::export::to_text(crate::export::CopyFormat::Values, &cols, &rows),
        "r0c1\tr0c2\nr1c1\tr1c2"
    );
    // Esc drops the selection (and doesn't leave the results pane).
    h.key(KeyCode::Esc);
    assert_eq!(h.app.tabs[0].results().selection(), None);
    assert_eq!(h.app.focus, Focus::Results);
    // V then motions extend; V again ends it.
    h.keys("Vjj");
    assert_eq!(h.app.tabs[0].results().selection(), Some((1, 3, 1, 1)));
    h.keys("V");
    assert_eq!(h.app.tabs[0].results().selection(), None);
    h.keys("A");
    assert_eq!(h.app.tabs[0].results().selection(), Some((0, 3, 0, 2)));
    // C opens the chooser; a format key closes it.
    h.keys("C");
    assert!(h.contains("Copy 4×3 cells as"), "{}", h.screen());
    assert!(h.contains("Markdown"));
    h.keys("m");
    assert!(h.app.overlay.is_none());
}

/// A click in the editor moves the cursor there; a drag selects text.
#[test]
fn clicking_in_the_editor_moves_the_cursor() {
    let mut h = Harness::new(100, 30);
    h.app.dismiss_overlays();
    h.app.tabs[0]
        .editor
        .set_text("select id, name\nfrom customers\nwhere id = 1");
    h.app.focus = Focus::Results;
    h.draw();
    let (x, y) = h.find("customers").expect("on screen");
    let mouse = |h: &mut Harness, kind, x, y| {
        h.app.on_event(Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }));
        h.draw();
    };
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), x + 2, y);
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), x + 2, y);
    assert_eq!(h.app.focus, Focus::Editor);
    let cursor = h.app.tabs[0].editor.textarea().cursor();
    assert_eq!((cursor.0, cursor.1), (1, 7), "on the `s` of customers");
    // Past the end of a line: its end. Below the text: the last line.
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), x + 40, y);
    let cursor = h.app.tabs[0].editor.textarea().cursor();
    assert_eq!((cursor.0, cursor.1), (1, 14));
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), x + 40, y);
    // A drag from `from` to the end of `customers` selects it.
    let (fx, _) = h.find("from").expect("on screen");
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), fx, y);
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), x + 9, y);
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), x + 9, y);
    assert_eq!(
        h.app.tabs[0].editor.textarea().selection_range(),
        Some(((1, 0), (1, 14)))
    );
    // A plain click clears it.
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), fx, y);
    assert!(!h.app.tabs[0].editor.has_selection());
}

/// A diagram tab's pane: keys, Shift+wheel across, the scrollbar, a click
/// on a box, and its own keys in `?`.
#[test]
fn a_diagram_is_driven_through_its_view() {
    let mut h = Harness::new(100, 30);
    h.app.dismiss_overlays();
    h.app.tabs[0].view = crate::view::View::Diagram(Box::new(crate::ui::diagram::tests::view(12)));
    h.app.focus = Focus::Results;
    h.draw();
    assert!(
        h.contains("[3] Diagram · 12 tables · 11 keys"),
        "{}",
        h.screen()
    );
    assert_eq!(h.app.scope(), crate::actions::Scope::Diagram);
    let offset = |h: &Harness| h.app.tabs[0].view.diagram().expect("diagram").scroll.offset;
    h.keys("j");
    assert_eq!(offset(&h).1, 1);
    let (x, y) = (h.app.areas.results.x + 3, h.app.areas.results.y + 3);
    let wheel = |h: &mut Harness, kind, modifiers| {
        h.app.on_event(Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers,
        }));
        h.draw();
    };
    wheel(&mut h, MouseEventKind::ScrollDown, KeyModifiers::NONE);
    assert!(offset(&h).1 > 1, "the wheel scrolls down");
    // Shift+wheel goes across, never down.
    let rows_before = offset(&h).1;
    wheel(&mut h, MouseEventKind::ScrollDown, KeyModifiers::SHIFT);
    assert_eq!(offset(&h).1, rows_before);
    // The vertical scrollbar's bottom shows the end.
    let (track, _, _) = *h
        .app
        .areas
        .scrollbars
        .iter()
        .find(|(_, t, _)| *t == ScrollTarget::View(crate::view::Axis::Rows))
        .expect("a scrollbar");
    h.click_at(track.x, track.bottom() - 1, MouseButton::Left);
    assert!(h.contains("t11"), "{}", h.screen());
    // `?` lists the diagram's keys, not the grid's.
    h.keys("?");
    assert!(h.contains("Find a table"), "{}", h.screen());
    assert!(!h.contains("Sort by"), "{}", h.screen());
    h.key(KeyCode::Esc);
    // Running a query replaces it with the grid.
    h.app.tabs[0].clear_results();
    assert!(matches!(h.app.tabs[0].view, crate::view::View::Grid));
}

/// An error longer than the results pane scrolls: keys, wheel, scrollbar.
#[test]
fn a_long_error_scrolls() {
    let mut h = Harness::new(100, 30);
    h.app.dismiss_overlays();
    let text: Vec<String> = (1..=60).map(|i| format!("error line {i}")).collect();
    h.app.tabs[0].show_message(crate::view::Tone::Error, text.join("\n"));
    h.app.focus = Focus::Results;
    h.draw();
    assert!(h.contains("error line 1 "), "{}", h.screen());
    assert!(!h.contains("error line 60"));
    assert!(
        h.app
            .areas
            .scrollbars
            .iter()
            .any(|(_, t, _)| *t == ScrollTarget::View(crate::view::Axis::Rows)),
        "a scrollbar"
    );
    h.keys("G");
    assert!(h.contains("error line 60"), "{}", h.screen());
    assert!(!h.contains("error line 1 "));
    h.keys("g");
    assert!(h.contains("error line 1 "));
    h.keys("j");
    assert!(!h.contains("error line 1 "), "one line down");
    h.app.on_event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: h.app.areas.results.x + 3,
        row: h.app.areas.results.y + 3,
        modifiers: KeyModifiers::NONE,
    }));
    h.draw();
    assert!(h.contains("error line 1 "), "the wheel scrolls back up");
    // A click at the bottom of the scrollbar shows the end.
    let (track, _, _) = *h
        .app
        .areas
        .scrollbars
        .iter()
        .find(|(_, t, _)| *t == ScrollTarget::View(crate::view::Axis::Rows))
        .expect("a scrollbar");
    h.click_at(track.x, track.bottom() - 1, MouseButton::Left);
    assert!(h.contains("error line 60"), "{}", h.screen());
    // `?` lists the message's keys first, not the grid's.
    assert_eq!(h.app.scope(), crate::actions::Scope::Message);
    h.keys("?");
    assert!(h.contains("Copy the message"), "{}", h.screen());
    assert!(!h.contains("Sort by"), "no grid keys: {}", h.screen());
    h.key(KeyCode::Esc);
    // `y` copies it (tests never touch the real clipboard).
    h.keys("y");
    assert!(
        matches!(&h.app.status, Some(crate::app::Outcome::Info(m)) if m == "Copied the message to clipboard"),
        "{:?}",
        h.app.status
    );
}

#[test]
fn dragging_selects_and_a_click_clears() {
    let mut h = grid_harness();
    let (x1, y1) = h.find("r1c2").expect("cell");
    let (x2, y2) = h.find("r3c3").expect("cell");
    let mouse = |h: &mut Harness, kind, x, y| {
        h.app.on_event(Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: KeyModifiers::NONE,
        }));
    };
    mouse(&mut h, MouseEventKind::Down(MouseButton::Left), x1, y1);
    mouse(&mut h, MouseEventKind::Drag(MouseButton::Left), x2, y2);
    mouse(&mut h, MouseEventKind::Up(MouseButton::Left), x2, y2);
    h.draw();
    assert_eq!(h.app.tabs[0].results().selection(), Some((1, 3, 1, 2)));
    // Selected cells are drawn with the selection style, others aren't.
    let sel_bg = h.app.theme.selection.bg;
    let bg = |h: &Harness, s: &str| {
        let (x, y) = h.find(s).expect("cell");
        Some(h.buf()[(x, y)].bg)
    };
    assert_eq!(bg(&h, "r2c3"), sel_bg);
    assert_ne!(bg(&h, "r2c1"), sel_bg);
    h.click_at(x1, y1, MouseButton::Left);
    assert_eq!(h.app.tabs[0].results().selection(), None);
}

// ----- editor basics --------------------------------------------------------------------

#[test]
fn the_editor_is_tokenised_when_its_text_changes_not_on_every_frame() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    h.app.focus = Focus::Editor;
    h.app.insert = true;
    h.app.tabs[0]
        .editor
        .set_text(&"select id from users;\n".repeat(2000));
    h.draw();
    let passes = |h: &Harness| h.app.tabs[0].editor.highlight_passes();
    let before = passes(&h);
    // Mouse moves, wheel scrolls and arrow keys draw frames but change no
    // text.
    for i in 0..50 {
        h.app.on_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 40 + i % 20,
            row: 5,
            modifiers: KeyModifiers::NONE,
        }));
        h.draw();
    }
    h.key(KeyCode::Down);
    h.key(KeyCode::Up);
    h.key(KeyCode::Right);
    assert_eq!(passes(&h), before, "no text changed");
    // A typed character, and an undo, are picked up by the next frame.
    h.key(KeyCode::Char('x'));
    assert_eq!(passes(&h), before + 1);
    assert!(h.app.tabs[0].editor.text().contains('x'));
    h.key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(passes(&h), before + 2);
    // And an edit in NORMAL mode (vim `x`).
    h.key(KeyCode::Esc);
    h.app.insert = false;
    h.keys("x");
    assert_eq!(passes(&h), before + 3);
}

#[test]
fn find_go_to_line_comment_and_indent() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    h.app.focus = Focus::Editor;
    h.app.tabs[0]
        .editor
        .set_text("select id\nfrom users\nwhere id = 1");
    h.app.insert = false;
    h.draw();
    let cursor_row = |h: &Harness| h.app.tabs[0].editor.textarea().cursor().0;

    // `/` finds; `n` repeats; Esc ends the search, then `n` is "new connection" again.
    h.keys(":");
    assert!(h.contains(" Commands "), "{}", h.screen());
    h.keys("1");
    h.key(KeyCode::Enter);
    h.keys("/");
    assert!(h.contains(" Find "), "{}", h.screen());
    h.keys("id");
    h.key(KeyCode::Enter);
    assert!(h.app.overlay.is_none());
    assert_eq!(cursor_row(&h), 0);
    h.keys("n");
    assert_eq!(cursor_row(&h), 2, "next match");
    h.key(KeyCode::Esc);
    assert_eq!(h.app.last_search, None);
    h.keys("n");
    assert!(h.app.form.is_some(), "n opens the connection form again");
    h.app.form = None;
    h.app.dismiss_overlays();

    // `:` jumps to a line; `#` comments it.
    h.keys(":2");
    h.key(KeyCode::Enter);
    assert_eq!(cursor_row(&h), 1);
    h.keys("#");
    assert_eq!(
        h.app.tabs[0].editor.text(),
        "select id\n-- from users\nwhere id = 1"
    );
    // Ctrl+/ toggles it back, in INSERT mode too.
    h.keys("i");
    h.key_mod(KeyCode::Char('/'), KeyModifiers::CONTROL);
    assert_eq!(
        h.app.tabs[0].editor.text(),
        "select id\nfrom users\nwhere id = 1"
    );

    // Tab and Shift+Tab indent and dedent a selection.
    h.app.tabs[0].editor.textarea_mut().select_all();
    h.key(KeyCode::Tab);
    assert_eq!(
        h.app.tabs[0].editor.text(),
        "    select id\n    from users\n    where id = 1"
    );
    h.key_mod(KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(
        h.app.tabs[0].editor.text(),
        "select id\nfrom users\nwhere id = 1"
    );
    assert_eq!(
        h.app.focus,
        Focus::Editor,
        "Shift+Tab with a selection stays"
    );
}

#[test]
fn tab_goes_to_the_next_pane_and_shift_tab_to_the_previous() {
    use Focus::{Catalog, Editor, Results};
    for catalog in [true, false] {
        let mut h = Harness::new(110, 30);
        h.app.dismiss_overlays();
        let panes: &[Focus] = if catalog {
            &[Catalog, Editor, Results]
        } else {
            &[Editor, Results]
        };
        let n = panes.len();
        for (i, &from) in panes.iter().enumerate() {
            for (code, mods, to) in [
                (KeyCode::Tab, KeyModifiers::NONE, panes[(i + 1) % n]),
                (
                    KeyCode::BackTab,
                    KeyModifiers::SHIFT,
                    panes[(i + n - 1) % n],
                ),
            ] {
                // NORMAL mode.
                h.app.set_focus(from);
                h.app.show_catalog = catalog;
                h.app.insert = false;
                h.key_mod(code, mods);
                assert_eq!(h.app.focus, to, "{code:?} from {from:?}, catalog {catalog}");
            }
        }
        // INSERT, nothing selected: Shift+Tab goes back a pane, Tab indents.
        h.app.set_focus(Editor);
        h.app.show_catalog = catalog;
        h.app.tabs[0].editor.set_text("");
        assert!(h.app.is_inserting());
        h.key(KeyCode::Tab);
        assert_eq!(h.app.focus, Editor, "Tab types");
        assert!(!h.app.tabs[0].editor.text().is_empty(), "Tab indents");
        h.key_mod(KeyCode::BackTab, KeyModifiers::SHIFT);
        let back = if catalog { Catalog } else { Results };
        assert_eq!(
            h.app.focus, back,
            "Shift+Tab while typing, catalog {catalog}"
        );
    }
}

#[test]
fn modeless_shift_tab_goes_to_the_previous_pane_from_the_editor() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    modeless(&mut h);
    h.app.set_focus(Focus::Editor);
    h.key_mod(KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(h.app.focus, Focus::Catalog);
    h.key_mod(KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(h.app.focus, Focus::Results);
    h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Catalog);
    h.key(KeyCode::Tab);
    assert_eq!(h.app.focus, Focus::Editor);
}

#[test]
fn pane_cycling_can_be_bound() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let mut keys = BTreeMap::new();
    keys.insert(
        "prev_pane".into(),
        tablecli_store::KeyList::One("ctrl+p".into()),
    );
    keys.insert(
        "next_pane".into(),
        tablecli_store::KeyList::One("ctrl+n".into()),
    );
    let (map, errors) =
        crate::keymap::Keymap::from_settings(&keys, tablecli_store::KeyPreset::Default);
    assert!(errors.is_empty(), "{errors:?}");
    h.app.keymap = map;
    h.app.set_focus(Focus::Results);
    h.key_mod(KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert_eq!(h.app.focus, Focus::Editor);
    h.app.insert = false;
    h.key_mod(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(h.app.focus, Focus::Results);
}

// ----- about ---------------------------------------------------------------------

#[test]
fn clicking_the_name_opens_about() {
    let mut h = Harness::new(110, 30);
    h.click("tablecli");
    assert!(h.contains(" About "), "{}", h.screen());
    for text in [
        env!("CARGO_PKG_VERSION"),
        env!("CARGO_PKG_REPOSITORY"),
        "MIT or Apache-2.0",
        "┏━━━┳━━┳━━┓",
        "c copy details",
        "<esc> close",
    ] {
        assert!(h.contains(text), "{text:?} missing:\n{}", h.screen());
    }
    h.key(KeyCode::Esc);
    assert!(!h.contains(" About "));
    // Too small for the logo: the text alone.
    let mut h = Harness::new(70, 24);
    h.click("tablecli");
    assert!(h.contains(env!("CARGO_PKG_REPOSITORY")), "{}", h.screen());
    assert!(!h.contains("┏━━━┳"), "{}", h.screen());
}

#[test]
fn f_formats_the_buffer_and_undo_restores_it() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    h.app.focus = Focus::Editor;
    let original = "select a, b from t where a = 1 and b = 'x and y'";
    h.app.tabs[0].editor.set_text(original);
    h.app.insert = false;
    h.draw();
    h.keys("F");
    assert_eq!(
        h.app.tabs[0].editor.text(),
        "SELECT\n    a,\n    b\nFROM t\nWHERE a = 1\n    AND b = 'x and y'"
    );
    h.keys("F");
    assert!(
        matches!(&h.app.status, Some(crate::app::Outcome::Info(m)) if m == "Already formatted")
    );
    h.keys("uu");
    assert_eq!(h.app.tabs[0].editor.text(), original);
    // `:fmt` does the same.
    h.keys(":fmt");
    h.key(KeyCode::Enter);
    assert!(h.app.tabs[0].editor.text().starts_with("SELECT\n"));
}

#[test]
fn user_keys_run_actions_and_show_in_the_menu() {
    let mut h = Harness::new(110, 40);
    let mut keys = BTreeMap::new();
    keys.insert(
        "format_sql".to_owned(),
        tablecli_store::KeyList::One("=".into()),
    );
    let (map, errors) =
        crate::keymap::Keymap::from_settings(&keys, tablecli_store::KeyPreset::Default);
    assert!(errors.is_empty());
    h.app.keymap = map;
    h.app.dismiss_overlays();
    h.app.focus = Focus::Editor;
    h.app.tabs[0].editor.set_text("select a, b from t");
    h.app.insert = false;
    h.keys("=");
    assert!(h.app.tabs[0].editor.text().starts_with("SELECT\n"));
    // In INSERT mode `=` is just text.
    h.keys("i=");
    assert!(h.app.tabs[0].editor.text().contains('='));
    h.key(KeyCode::Esc);
    h.keys("?");
    assert!(h.contains("=, F, :fmt"), "{}", h.screen());
}

#[test]
fn modeless_preset_types_everywhere_in_the_editor() {
    let mut h = Harness::new(110, 40);
    let (map, _) =
        crate::keymap::Keymap::from_settings(&BTreeMap::new(), tablecli_store::KeyPreset::Modeless);
    h.app.keymap = map;
    h.app.dismiss_overlays();
    h.app.focus = Focus::Editor;
    h.app.insert = false;
    // No NORMAL mode: letters type, Esc doesn't leave.
    h.keys("select 1");
    h.key(KeyCode::Esc);
    h.keys(" x");
    assert_eq!(h.app.tabs[0].editor.text(), "select 1 x");
    assert!(
        !h.contains(" NORMAL ") && !h.contains(" INSERT "),
        "{}",
        h.screen()
    );
    assert!(h.contains("Format (F4)"), "{}", h.screen());
    // GUI editing keys.
    h.key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_ne!(h.app.tabs[0].editor.text(), "select 1 x");
    h.key_mod(KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert_eq!(h.app.tabs[0].editor.text(), "select 1 x");
    h.key_mod(KeyCode::Char('a'), KeyModifiers::CONTROL);
    assert!(h.app.tabs[0].editor.has_selection());
    h.key_mod(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(h.app.tabs[0].editor.text(), "");
    h.key_mod(KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert_eq!(h.app.tabs[0].editor.text(), "select 1 x");
    h.key_mod(KeyCode::Delete, KeyModifiers::SHIFT);
    assert_eq!(h.app.tabs[0].editor.text(), "");
    // App keys: F4 formats, ctrl+n opens a tab, F1 lists the preset's keys.
    h.keys("select a, b from t");
    h.key(KeyCode::F(4));
    assert!(h.app.tabs[0].editor.text().starts_with("SELECT\n"));
    h.key_mod(KeyCode::Char('n'), KeyModifiers::CONTROL);
    assert_eq!(h.app.tabs.len(), 2);
    h.key(KeyCode::F(1));
    assert!(h.contains("f4, F, :fmt"), "{}", h.screen());
}

fn modeless(h: &mut Harness) {
    let (map, _) =
        crate::keymap::Keymap::from_settings(&BTreeMap::new(), tablecli_store::KeyPreset::Modeless);
    h.app.keymap = map;
}

fn asks_to_quit(h: &Harness) -> bool {
    matches!(
        h.app.overlay,
        Some(Overlay::Confirm {
            action: ConfirmAction::Quit,
            ..
        })
    )
}

#[test]
fn modeless_ctrl_c_copies_the_cell_and_the_name_and_else_asks_to_quit() {
    // Results: the cell under the cursor.
    let mut h = grid_harness();
    modeless(&mut h);
    h.key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(h.app.overlay.is_none(), "{:?}", h.app.overlay);
    assert!(h.contains("Copied cell to clipboard"), "{}", h.screen());
    // Catalog: the selected name.
    let mut h = Harness::new(110, 30).with_connections(&["app"]);
    modeless(&mut h);
    h.app.dismiss_overlays();
    h.app
        .catalog
        .add_session(0, "app".into(), String::new(), false);
    h.app.set_focus(Focus::Catalog);
    h.draw();
    h.key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(h.app.overlay.is_none(), "{:?}", h.app.overlay);
    assert!(h.contains("Copied name to clipboard"), "{}", h.screen());
    // Nothing to copy (no rows, no catalog, nothing selected in the
    // editor): the quit question, and a second Ctrl+C quits.
    for focus in [Focus::Results, Focus::Catalog, Focus::Editor] {
        let mut h = Harness::new(110, 30);
        modeless(&mut h);
        h.app.dismiss_overlays();
        h.app.set_focus(focus);
        h.app.tabs[0].editor.set_text("select 1");
        h.draw();
        h.key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(asks_to_quit(&h), "{focus:?}: {:?}", h.app.overlay);
        assert!(h.contains("Quit tablecli?"), "{}", h.screen());
        h.key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(h.app.should_quit, "{focus:?}");
    }
    // Text selected in the modeless editor is copied.
    let mut h = Harness::new(110, 30);
    modeless(&mut h);
    h.app.dismiss_overlays();
    h.app.set_focus(Focus::Editor);
    h.keys("select 1");
    h.key_mod(KeyCode::Char('a'), KeyModifiers::CONTROL);
    h.key_mod(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(h.app.overlay.is_none(), "{:?}", h.app.overlay);
    assert!(
        h.contains("Copied selection to clipboard"),
        "{}",
        h.screen()
    );
}

#[test]
fn the_hint_bar_and_the_keys_menu_say_ctrl_c_quits() {
    let mut h = Harness::new(120, 30);
    h.app.dismiss_overlays();
    h.key(KeyCode::Esc);
    assert!(h.contains("Quit (q ^C)"), "{}", h.screen());
    h.keys("?");
    h.keys("quit");
    assert!(h.contains("<ctrl+c>"), "{}", h.screen());
}

// ----- sort and filter ------------------------------------------------------------------

#[test]
fn sort_and_filter_the_loaded_rows() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(
        0,
        vec![Column::new("n", "int"), Column::new("name", "text")],
    );
    tab.streaming().append(
        [(3, "carol"), (10, "ada"), (2, "bob")]
            .into_iter()
            .map(|(n, s)| vec![Value::Int(n), Value::text(s)].into())
            .collect(),
    );
    h.app.focus = Focus::Results;
    let first = |h: &Harness| {
        h.app.tabs[0]
            .results()
            .selected_value()
            .map(ToString::to_string)
    };
    h.keys("s");
    assert_eq!(first(&h).as_deref(), Some("2"), "ascending, as numbers");
    h.draw();
    assert!(h.contains("n ▲"), "{}", h.screen());
    h.keys("s");
    assert_eq!(first(&h).as_deref(), Some("10"), "descending");
    h.keys("s");
    assert_eq!(first(&h).as_deref(), Some("3"), "original order");
    // Filter as you type; the title says how many are left.
    h.keys("/n > 2");
    assert_eq!(h.app.tabs[0].results().row_count(), 2);
    h.key(KeyCode::Enter);
    assert!(h.contains("2 of 3 rows"), "{}", h.screen());
    assert!(h.contains("/ n > 2"));
    // Esc while editing puts the previous filter back; empty clears it.
    h.keys("/");
    h.key(KeyCode::Backspace);
    h.key(KeyCode::Esc);
    assert_eq!(h.app.tabs[0].results().row_count(), 2);
    h.keys("/");
    for _ in 0..5 {
        h.key(KeyCode::Backspace);
    }
    h.key(KeyCode::Enter);
    assert_eq!(h.app.tabs[0].results().row_count(), 3);
    // A click on a header sorts by it.
    h.click("name");
    assert_eq!(
        h.app.tabs[0]
            .results()
            .selected_value()
            .map(ToString::to_string)
            .as_deref(),
        Some("ada")
    );
}

/// `z` zooms the focused pane (switching panes keeps zoom on); `f` jumps to
/// a column as its name is typed, Esc goes back.
#[test]
fn zoom_and_jump_to_column() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(
        0,
        ["id", "customer_name", "created_at", "order_total"]
            .into_iter()
            .map(|n| Column::new(n, "text"))
            .collect(),
    );
    tab.streaming().append(vec![vec![Value::Int(1); 4].into()]);
    h.app.focus = Focus::Results;
    h.keys("z");
    assert!(h.app.areas.editor.is_empty() && h.app.areas.catalog.is_empty());
    assert!(
        h.app.areas.results.height >= 26,
        "{:?}",
        h.app.areas.results
    );
    assert!(h.contains("zoomed (Esc)"), "{}", h.screen());
    h.key(KeyCode::Esc);
    assert!(!h.app.zoomed, "Esc leaves the zoom");
    h.keys("z");
    h.click("zoomed (Esc)");
    assert!(!h.app.zoomed, "so does a click on the label");
    assert!(h.app.overlay.is_none(), "not the connections list");
    h.keys("z");
    h.keys("2");
    assert!(h.app.areas.results.is_empty(), "the editor is zoomed now");
    assert!(h.app.areas.editor.height >= 26);
    h.key(KeyCode::Esc); // the editor starts typing; back to NORMAL
    h.keys("z");
    assert!(!h.app.areas.results.is_empty() && !h.app.areas.editor.is_empty());

    h.keys("3");
    h.keys("fcrat");
    assert_eq!(h.app.tabs[0].results().cursor_col(), 2, "created_at");
    h.key(KeyCode::Esc);
    assert_eq!(h.app.tabs[0].results().cursor_col(), 0, "back where it was");
    h.keys("fot");
    h.key(KeyCode::Enter);
    assert_eq!(h.app.tabs[0].results().cursor_col(), 3, "order_total");
    assert!(h.app.overlay.is_none());
    // `:col` from the editor's command prompt.
    h.app.run_command(":col cust");
    assert_eq!(h.app.tabs[0].results().cursor_col(), 1);
}

/// `U` brings back the last closed tab with its text and name.
#[test]
fn reopen_a_closed_tab() {
    let mut h = Harness::new(100, 24);
    h.app.dismiss_overlays();
    h.app.tabs[0].name = "report".into();
    h.app.tabs[0].editor.set_text("select 42");
    h.app.new_tab(None);
    h.key(KeyCode::Esc);
    h.app.focus = Focus::Results;
    h.app.close_tab_id(h.app.tabs[0].id);
    assert_eq!(h.app.tabs.len(), 1);
    h.keys("U");
    assert_eq!(h.app.tabs.len(), 1, "the empty tab left behind is replaced");
    assert_eq!(h.app.tabs[h.app.tab].name, "report");
    assert_eq!(h.app.tabs[h.app.tab].editor.text(), "select 42");
    h.keys("U");
    assert!(h.contains("No closed tab"), "{}", h.screen());
}

/// With more tabs than fit, the active one stays on screen; a paste goes
/// into whichever text box is open.
#[test]
fn many_tabs_and_paste_into_boxes() {
    let mut h = Harness::new(80, 20);
    h.app.dismiss_overlays();
    for i in 0..15 {
        h.app.new_tab(Some(format!("tab number {i}")));
    }
    h.draw();
    assert!(h.contains("tab number 14"), "{}", h.screen());
    assert!(h.contains("‹"), "scrolled");
    h.app.select_tab(0);
    h.draw();
    assert!(h.contains("1:Query"), "{}", h.row(1));

    h.key(KeyCode::Esc);
    h.app.overlay = Some(Overlay::Command {
        text: String::new(),
        selected: 0,
    });
    h.app.on_event(Event::Paste("col\r\nname".into()));
    let Some(Overlay::Command { text, .. }) = &h.app.overlay else {
        panic!("prompt");
    };
    assert_eq!(text, "col name");
}

/// A production connection shows a PROD badge and asks before a write.
#[cfg(feature = "sqlite")]
#[tokio::test]
async fn production_badge_and_confirmation() {
    let mut h = Harness::new(110, 24);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    h.app = App::new(
        tx,
        None,
        None,
        Arc::new(tablecli_store::MemoryStore::default()),
    );
    let adapter = crate::registry::by_id("sqlite").expect("sqlite");
    let mut parsed = adapter.parse_target("sqlite::memory:").expect("target");
    parsed
        .values
        .insert(crate::protect::ENVIRONMENT_OPTION.into(), "prod".into());
    h.app
        .init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
    crate::test_support::settle(&mut h.app, &mut rx).await;
    h.app.dismiss_overlays();
    h.draw();
    assert!(h.contains(" PROD "), "{}", h.screen());
    h.app.run(vec!["select 1".into()]);
    assert!(h.app.overlay.is_none(), "reads run at once");
    crate::test_support::settle(&mut h.app, &mut rx).await;
    h.app.run(vec!["create table t(a)".into()]);
    let Some(Overlay::Confirm { message, action }) = &h.app.overlay else {
        panic!("asks: {:?}", h.app.overlay);
    };
    assert!(
        message.contains("PROD") && message.contains("writes: create table t(a)"),
        "{message}"
    );
    assert!(matches!(action, ConfirmAction::RunProtected { .. }));
    h.key(KeyCode::Char('y'));
    assert!(h.app.tabs[h.app.tab].running.is_some(), "runs after y");
}

/// `r` shows the row one field per line; `Ctrl+E` while editing a cell
/// hands its value to $EDITOR and takes the result back.
#[test]
fn row_view_and_cell_in_external_editor() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(100, 24);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(
        0,
        vec![Column::new("id", "int"), Column::new("description", "text")],
    );
    tab.streaming()
        .append(vec![vec![Value::Int(7), Value::text("long text")].into()]);
    h.app.focus = Focus::Results;
    h.keys("r");
    let Some(Overlay::Cell { title, text, .. }) = &h.app.overlay else {
        panic!("row view");
    };
    assert_eq!(title, "Row 1");
    assert_eq!(text, "id           7\ndescription  long text");
    h.key(KeyCode::Esc);

    h.app.overlay = Some(Overlay::EditCell {
        column: "description".into(),
        null: false,
        text: "long text".into(),
    });
    h.key_mod(KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert!(h.app.external_edit, "asks the main loop for $EDITOR");
    assert_eq!(h.app.external_text(), "long text");
    h.app.external_edit = false;
    h.app
        .finish_external_edit(Ok("line one\nline two\n".into()));
    let Some(Overlay::EditCell { text, .. }) = &h.app.overlay else {
        panic!("still editing");
    };
    assert_eq!(text, "line one\nline two");
}

/// History lists each statement once, pins with Ctrl+P, previews the
/// selected one in full.
#[test]
fn history_pins_and_previews() {
    let mut h = Harness::new(120, 32);
    h.app.dismiss_overlays();
    let db = tablecli_store::StateDb::in_memory().expect("db");
    for (i, sql) in ["select 1", "select a,\n  b\nfrom t", "select 1"]
        .iter()
        .enumerate()
    {
        db.record_query(&tablecli_store::HistoryEntry {
            at: 1_700_000_000 + i as u64,
            profile_id: None,
            connection: "local".into(),
            adapter: "sqlite".into(),
            sql: (*sql).into(),
            ok: true,
            ms: 1,
            pinned: false,
        })
        .expect("record");
    }
    h.app.state = Some(db);
    h.key(KeyCode::Esc);
    h.keys("H");
    let Some(Overlay::History { items, .. }) = &h.app.overlay else {
        panic!("history");
    };
    assert_eq!(items.len(), 2, "select 1 once");
    h.key(KeyCode::Down);
    h.key_mod(KeyCode::Char('p'), KeyModifiers::CONTROL);
    let Some(Overlay::History {
        items, selected, ..
    }) = &h.app.overlay
    else {
        panic!("history");
    };
    assert!(items[0].pinned && items[0].sql.starts_with("select a"));
    assert_eq!(*selected, 0, "the cursor follows the pinned statement");
    assert!(h.contains("★"), "{}", h.screen());
    assert!(h.contains("from t"), "preview shows the whole statement");
}

/// `{`/`}` size a column (and it stays so); text stored as bytes is shown
/// as text; Ctrl+Z asks to suspend when not typing.
#[test]
fn column_width_bytes_as_text_and_suspend() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(100, 24);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(0, vec![Column::new("doc", "blob")]);
    tab.streaming().append(vec![
        vec![Value::Bytes(b"{\"a\": 1}".to_vec().into())].into(),
    ]);
    h.app.focus = Focus::Results;
    let width = |h: &Harness| h.app.tabs[0].results().column_widths()[0];
    let before = width(&h);
    h.keys("}}");
    assert_eq!(width(&h), before + 8);
    h.draw();
    assert_eq!(width(&h), before + 8, "drawing doesn't undo it");
    h.key(KeyCode::Enter);
    let Some(Overlay::Cell { title, text, .. }) = &h.app.overlay else {
        panic!("viewer");
    };
    assert_eq!(title, "doc (bytes as text)");
    assert_eq!(text, "{\"a\": 1}");
    h.key(KeyCode::Esc);
    h.key_mod(KeyCode::Char('z'), KeyModifiers::CONTROL);
    // Suspending to the shell exists on Unix only.
    assert_eq!(h.app.suspend, cfg!(unix));
}

/// A long column takes the room the pane has, gives it back when the
/// catalog comes back, and `F` (in the hint bar) fits it whatever the room.
#[test]
fn a_long_column_follows_the_pane_and_f_fits_it() {
    use tablecli_core::{Column, Value};
    let long: String = ('a'..='z').cycle().take(80).collect();
    let mut h = Harness::new(120, 24);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(
        0,
        vec![
            Column::new("id", "integer"),
            Column::new("note", "text"),
            Column::new("n", "integer"),
        ],
    );
    tab.streaming().append(vec![
        vec![Value::Int(1), Value::text(long.clone()), Value::Int(7)].into(),
    ]);
    h.app.focus = Focus::Results;
    h.app.show_catalog = true;
    h.draw();
    // Room for some of it: 7 + 2 + 40 + 2 + 7 cells, and the rest to `note`.
    let cut = format!("{}…", &long[..67]);
    assert!(
        h.contains(&cut),
        "catalog shown: what room there is\n{}",
        h.screen()
    );
    assert!(h.contains("Fit (F)"), "{}", h.screen());
    h.app.toggle_catalog();
    h.draw();
    assert!(h.contains(&long), "catalog hidden: whole\n{}", h.screen());
    h.app.toggle_catalog();
    h.draw();
    assert!(h.contains(&cut), "catalog back: cut again\n{}", h.screen());
    // `F` on the long column: whole, the other columns scrolled.
    h.keys("lF");
    assert!(h.contains(&long), "fitted\n{}", h.screen());
    assert!(h.contains("note fits its widest value"), "{}", h.screen());
    h.key(KeyCode::Char('F'));
    assert!(h.contains(&cut), "automatic again\n{}", h.screen());
}

/// Saved connections group by folder; `y` duplicates one into a new form.
#[test]
fn folders_and_duplicate_in_the_picker() {
    let mut h = Harness::new(110, 30).with_connections(&["alpha", "beta"]);
    h.app.sessions[1]
        .values
        .insert(crate::ui::form::FOLDER.into(), "work".into());
    h.key(KeyCode::Esc);
    h.keys("c");
    assert!(h.contains("Saved › work"), "{}", h.screen());
    let rows = h.app.connection_rows(None);
    assert_eq!(rows[0].label, "alpha", "no folder first");
    assert_eq!(rows[1].folder.as_deref(), Some("work"));
    h.keys("y");
    let form = h.app.form.as_ref().expect("a form");
    assert_eq!(form.name(), "alpha copy");
}

/// `?`: two columns under green headings, this pane's first; `:` the
/// palette with commands, from any pane.
#[test]
fn keys_menu_and_command_palette() {
    // Tall enough for the global keys under the results pane's.
    let mut h = Harness::new(120, 44);
    h.app.dismiss_overlays();
    h.app.set_focus(Focus::Results);
    h.draw();
    h.keys("?");
    let screen = h.screen();
    println!("{screen}");
    let results = screen.find("─── Results").expect("results heading");
    let global = screen.find("─── Global").expect("global heading");
    assert!(results < global, "this pane first");
    assert!(
        h.contains("<ctrl+enter> <alt+enter> <f5>"),
        "keys as <ctrl+…>"
    );
    assert!(h.contains("by Thomas Gak-Deluen"));
    let (x, y) = h.find("─── Results").expect("heading");
    assert_eq!(
        h.buf()[(x + 4, y)].fg,
        h.app.theme.success.fg.expect("green"),
        "green heading"
    );
    h.key(KeyCode::Esc);
    h.keys(":");
    println!("{}", h.screen());
    assert!(h.contains("─── Commands"));
    assert!(h.contains(":compare [tab] [by col, …]"));
    h.keys("erd");
    assert!(h.contains(":erd"));
    h.key(KeyCode::Esc);
    // Not while typing in the editor.
    h.app.set_focus(Focus::Editor);
    h.app.insert = true;
    h.keys(":");
    assert!(h.app.overlay.is_none());
    assert_eq!(h.app.tabs[0].editor.text(), ":");
}

/// Many connections scroll, with a scrollbar; the wheel moves through any
/// popup list.
#[test]
fn long_connection_list_scrolls_with_the_wheel() {
    let names: Vec<String> = (0..40).map(|i| format!("conn{i:02}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut h = Harness::new(110, 30).with_connections(&refs);
    h.key(KeyCode::Esc);
    h.keys("c");
    assert!(h.contains("conn00"));
    assert!(!h.contains("conn39"));
    assert!(h.contains("▐"), "a scrollbar: {}", h.screen());
    let modal = h.app.areas.overlay.expect("modal");
    for _ in 0..20 {
        h.app.on_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: modal.x + 5,
            row: modal.y + 5,
            modifiers: KeyModifiers::NONE,
        }));
    }
    h.draw();
    assert!(h.contains("conn39"), "scrolled to the end: {}", h.screen());
    assert!(!h.contains("conn00"));
}

/// Definitions are coloured like the editor.
#[test]
fn definitions_are_coloured_sql() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    h.app.overlay = Some(Overlay::Cell {
        title: "users".into(),
        text: "CREATE TABLE users (\n    id integer\n);".into(),
        scroll: 0,
        kind: crate::app::CellKind::Sql(tablecli_core::Dialect::Postgres),
        tree: None,
    });
    h.draw();
    let (x, y) = h.find("CREATE").expect("drawn");
    assert_eq!(
        h.buf()[(x, y)].fg,
        h.app.theme.syntax.keyword.fg.expect("colour")
    );
}

#[test]
fn export_dialog_shows_formats() {
    use tablecli_core::{Column, Value};
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    let tab = &mut h.app.tabs[0];
    tab.begin_result_set(0, vec![Column::new("a", "int")]);
    tab.streaming().append(vec![vec![Value::Int(1)].into()]);
    h.app.set_focus(Focus::Results);
    h.draw();
    h.keys("E");
    println!("{}", h.screen());
    assert!(h.contains(" CSV   TSV   JSON   JSON Lines   Parquet "));
    h.click("JSON Lines");
    assert!(h.contains("query-1.jsonl"), "{}", h.screen());
}

/// A plan as `X` shows it (Postgres 15, the CTE plan of the captured
/// ones), one line a step.
const PLAN: &str = "Inner Hash Join  (3.54 ms · 0 rows · Hash Cond: (b.customer_id = c.id))
├─ CTE big: HashAggregate  (3.31 ms · 2000 rows · Group Key: orders.customer_id)  ◀ most work
│  └─ Seq Scan on orders  (0.73 ms · 20000 rows)
├─ CTE Scan on big b  (3.54 ms · 0 rows · Filter: (spent > '600'::numeric))
└─ Hash  (never executed)
   └─ Seq Scan on customers c  (never executed)

Execution time: 3.67 ms";

fn plan_harness(width: u16, height: u16, text: &str) -> Harness {
    let mut h = Harness::new(width, height);
    h.app.dismiss_overlays();
    h.app.overlay = Some(Overlay::Cell {
        title: "Plan (analyzed)".into(),
        text: text.into(),
        scroll: 0,
        kind: crate::app::CellKind::Plan,
        tree: None,
    });
    h.draw();
    h
}

/// The cell at (`x`, `y`).
fn cell(h: &Harness, x: u16, y: u16) -> &str {
    h.buf()[(x, y)].symbol()
}

/// At 80x24 a step wider than the overlay goes on under its own text,
/// the tree's lines carried down beside it, broken between figures; the
/// mark stays on its first line. Wide, each step is one line. Either way
/// `c` copies one line a step.
#[test]
fn a_plan_wraps_under_each_step_at_80x24_and_is_whole_when_wide() {
    let mut h = plan_harness(80, 24, PLAN);
    let screen = h.screen();
    let (x, y) = h.find("├─ CTE big: HashAggregate").expect("drawn");
    assert!(h.row(y).contains("◀ most work"), "{screen}");
    // Its figures: on the next lines, under its text, beside the line
    // that goes on down to the next step at its level.
    let mut below = y + 1;
    while !h.row(below).contains("└─ Seq Scan on orders") {
        assert_eq!(cell(&h, x, below), "│", "{screen}");
        assert_eq!(cell(&h, x + 1, below), " ", "{screen}");
        assert_eq!(cell(&h, x + 2, below), " ", "{screen}");
        assert_ne!(cell(&h, x + 3, below), " ", "{screen}");
        below += 1;
        assert!(below < y + 4, "{screen}");
    }
    assert!(below > y + 1, "wrapped: {screen}");
    assert!(
        h.row(y)
            .contains("HashAggregate  (3.31 ms · 2000 rows ·  ◀ most work"),
        "{screen}"
    );
    assert!(
        h.row(y + 1).contains("│  Group Key: orders.customer_id)"),
        "{screen}"
    );
    // The steps' figures break between figures: each piece but the last
    // ends with the separator.
    let piece = |row: u16| {
        let width = h.buf().area.width;
        let cells: String = (x + 3..width).map(|cx| cell(&h, cx, row)).collect();
        cells.split('│').next().unwrap_or("").trim_end().to_owned()
    };
    for row in y + 1..below - 1 {
        assert!(piece(row).ends_with(" ·"), "{}\n{screen}", piece(row));
    }
    let (_, cte) = h
        .find("├─ CTE Scan on big b  (3.54 ms · 0 rows ·")
        .expect("drawn");
    assert!(
        h.row(cte + 1)
            .contains("│  Filter: (spent > '600'::numeric))"),
        "{screen}"
    );
    assert!(h.contains("Execution time: 3.67 ms"), "{screen}");
    h.key(KeyCode::Char('c'));
    let Some(Overlay::Cell { text, .. }) = &h.app.overlay else {
        panic!("still open");
    };
    assert_eq!(text, PLAN, "copied as it is: one line a step");

    let h = plan_harness(200, 40, PLAN);
    for line in PLAN.lines().filter(|l| !l.is_empty()) {
        assert!(h.contains(line), "{line}\n{}", h.screen());
    }
}

/// A plan longer than the screen scrolls, wrapped lines counted, and
/// `Esc` closes it.
#[test]
fn a_long_plan_scrolls_and_closes() {
    let steps: Vec<String> = (1..=60)
        .map(|i| {
            format!(
                "{}└─ Step {i}  (cost {i}.0 · ~{i} rows · Filter: (a long condition on column_{i}))",
                "   ".repeat(usize::from(i > 1))
            )
        })
        .collect();
    let text = format!("Top\n{}", steps.join("\n"));
    let mut h = plan_harness(80, 24, &text);
    assert!(h.contains("Step 1 "), "{}", h.screen());
    assert!(!h.contains("Step 60 "), "{}", h.screen());
    for _ in 0..20 {
        h.key(KeyCode::PageDown);
    }
    // At the end, and no further: the last step's last piece shows.
    assert!(h.contains("Step 60 "), "{}", h.screen());
    assert!(h.contains("column_60))"), "{}", h.screen());
    let Some(Overlay::Cell { scroll, .. }) = &h.app.overlay else {
        panic!("open");
    };
    let at_end = *scroll;
    h.key(KeyCode::Down);
    let Some(Overlay::Cell { scroll, .. }) = &h.app.overlay else {
        panic!("open");
    };
    assert_eq!(*scroll, at_end);
    h.key(KeyCode::Home);
    assert!(h.contains("Step 1 "), "{}", h.screen());
    h.key(KeyCode::Esc);
    assert!(h.app.overlay.is_none());
    assert!(!h.contains("Step 1 "));
}

/// A plan of 5,000 steps, and one 500 levels deep, draw within a frame's
/// time: the overlay lays them out on every frame. (The bound is for a
/// debug build on a busy machine; a release build is several times
/// faster.)
#[test]
fn huge_plans_draw_within_a_frame() {
    let wide: String = (0..5_000)
        .map(|i| {
            format!(
                "├─ Seq Scan on table_{i}  (cost {i}.0 · ~{i} rows · Filter: (a.column_{i} > 5))\n"
            )
        })
        .collect();
    let deep: String = (0..500)
        .map(|i| {
            format!(
                "{}└─ Filter  (cost {i}.0 · ~1 row · Filter: (x > {i}))\n",
                "   ".repeat(i)
            )
        })
        .collect();
    for text in [wide, deep] {
        let mut h = plan_harness(80, 24, &text);
        let start = std::time::Instant::now();
        for _ in 0..5 {
            h.key(KeyCode::PageDown);
        }
        let per_frame = start.elapsed() / 5;
        assert!(
            per_frame < std::time::Duration::from_millis(200),
            "{per_frame:?}"
        );
    }
}

// ----- movement keys of `[keys]` (`move_down = "n"`) ------------------------

/// A keymap from `[keys]` entries, which must all apply.
fn keymap_of(entries: &[(&str, &str)]) -> crate::keymap::Keymap {
    let keys: BTreeMap<String, tablecli_store::KeyList> = entries
        .iter()
        .map(|(name, key)| {
            (
                (*name).to_owned(),
                tablecli_store::KeyList::One((*key).into()),
            )
        })
        .collect();
    let (map, errors) =
        crate::keymap::Keymap::from_settings(&keys, tablecli_store::KeyPreset::Default);
    assert!(errors.is_empty(), "{errors:?}");
    map
}

/// The Colemak-DH home row, `m n e i`, for `h j k l`.
fn colemak() -> crate::keymap::Keymap {
    keymap_of(&[
        ("move_left", "m"),
        ("move_down", "n"),
        ("move_up", "e"),
        ("move_right", "i"),
    ])
}

fn cursor(h: &Harness) -> (usize, usize) {
    let r = h.app.tabs[0].results();
    (r.cursor_row(), r.cursor_col())
}

#[test]
fn movement_keys_move_the_grid() {
    let mut h = grid_harness();
    h.app.keymap = colemak();
    h.keys("nn");
    assert_eq!(cursor(&h), (2, 0));
    h.keys("ii");
    assert_eq!(cursor(&h), (2, 2));
    h.keys("e");
    assert_eq!(cursor(&h), (1, 2));
    h.keys("m");
    assert_eq!(cursor(&h), (1, 1));
    // The built-in keys and the arrows keep moving.
    h.keys("j");
    h.key(KeyCode::Left);
    assert_eq!(cursor(&h), (2, 0));
    // `V` then a movement selects, as with `j`.
    h.keys("Vn");
    assert!(h.app.tabs[0].results().selection().is_some());
}

#[test]
fn movement_keys_move_the_catalog() {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    h.app.keymap = colemak();
    for (i, name) in ["one", "two", "three"].into_iter().enumerate() {
        h.app
            .catalog
            .add_session(i, name.into(), String::new(), false);
    }
    h.app.set_focus(Focus::Catalog);
    let selected = |h: &Harness| h.app.catalog.selection().map(|s| s.name);
    assert_eq!(selected(&h).as_deref(), Some("one"));
    h.keys("nn");
    assert_eq!(selected(&h).as_deref(), Some("three"));
    h.keys("e");
    assert_eq!(selected(&h).as_deref(), Some("two"));
    h.keys("k");
    assert_eq!(selected(&h).as_deref(), Some("one"));
}

/// The editor in NORMAL mode on six lines, cursor on the first.
fn editor_harness(keymap: crate::keymap::Keymap) -> Harness {
    let mut h = Harness::new(110, 30);
    h.app.dismiss_overlays();
    h.app.keymap = keymap;
    h.app.set_focus(Focus::Editor);
    h.app.tabs[0].editor.set_text("l0\nl1\nl2\nl3\nl4\nl5");
    h.app.tabs[0].editor.jump_to(0, 0);
    h.app.insert = false;
    h.draw();
    h
}

fn editor_row(h: &Harness) -> usize {
    h.app.tabs[0].editor.textarea().cursor().0
}

#[test]
fn movement_keys_keep_the_editors_grammar() {
    let mut h = editor_harness(colemak());
    h.keys("n");
    assert_eq!(editor_row(&h), 1, "plain");
    h.keys("4n");
    assert_eq!(editor_row(&h), 5, "with a count");
    h.keys("e");
    assert_eq!(editor_row(&h), 4);
    h.keys("i");
    assert!(!h.app.is_inserting(), "`i` moves right, it doesn't type");
    // An operator with the movement: `dn` deletes this line and the next,
    // as `dj` does.
    let mut h = editor_harness(colemak());
    h.keys("n");
    h.keys("dn");
    assert_eq!(h.app.tabs[0].editor.text(), "l0\nl3\nl4\nl5");
    // `V`, a movement, then `d`.
    let mut h = editor_harness(colemak());
    h.keys("Vnd");
    assert_eq!(h.app.tabs[0].editor.text(), "l2\nl3\nl4\nl5");
    // In INSERT mode the letters are text.
    let mut h = editor_harness(colemak());
    h.app.insert = true;
    h.app.tabs[0].editor.set_text("");
    h.keys("mine");
    assert_eq!(h.app.tabs[0].editor.text(), "mine");
}

/// The reporter's case and the fix together: `n` moves, `j` types.
#[test]
fn a_movement_key_and_an_action_on_the_built_in_key() {
    let mut h = editor_harness(keymap_of(&[("move_down", "n"), ("start_typing", "j")]));
    assert!(h.contains("Type (j)"), "the hint: {}", h.screen());
    h.keys("n");
    assert_eq!(editor_row(&h), 1);
    assert!(!h.app.is_inserting());
    h.keys("j");
    assert!(h.app.is_inserting(), "j starts typing");
}

/// `start_typing = "j"` alone, as reported: `j` types in the editor and
/// still moves in the catalog and the results (an editor action acts in
/// the editor only).
#[test]
fn start_typing_on_j_alone_behaves_as_before() {
    let map = || keymap_of(&[("start_typing", "j")]);
    let mut h = editor_harness(map());
    h.keys("j");
    assert!(h.app.is_inserting());
    assert_eq!(editor_row(&h), 0);
    let mut h = grid_harness();
    h.app.keymap = map();
    h.keys("j");
    assert_eq!(cursor(&h), (1, 0));
}

#[test]
fn movement_keys_move_in_a_list() {
    let mut h = grid_harness();
    h.app.keymap = colemak();
    h.keys("X");
    let selected = |h: &Harness| match &h.app.overlay {
        Some(Overlay::Columns { selected }) => *selected,
        other => panic!("{other:?}"),
    };
    assert_eq!(selected(&h), 0);
    h.keys("nn");
    assert_eq!(selected(&h), 2);
    h.keys("e");
    assert_eq!(selected(&h), 1);
}

#[test]
fn movement_keys_type_in_text_boxes() {
    let mut h = grid_harness();
    h.app.keymap = colemak();
    // The filter bar.
    h.keys("/mine");
    assert!(
        matches!(&h.app.overlay, Some(Overlay::Filter { text, .. }) if text == "mine"),
        "{:?}",
        h.app.overlay
    );
    h.key(KeyCode::Esc);
    // The command palette.
    h.keys(":mine");
    assert!(
        matches!(&h.app.overlay, Some(Overlay::Command { text, .. }) if text == "mine"),
        "{:?}",
        h.app.overlay
    );
    h.key(KeyCode::Esc);
    // The `?` menu's filter.
    h.keys("?n");
    assert!(
        matches!(&h.app.overlay, Some(Overlay::Keys { filter, .. }) if filter == "n"),
        "{:?}",
        h.app.overlay
    );
}

/// `n` answers no, whatever it moves elsewhere.
#[test]
fn movement_keys_still_answer_a_question() {
    let mut h = grid_harness();
    h.app.keymap = colemak();
    h.keys("q");
    assert!(asks_to_quit(&h));
    h.keys("n");
    assert!(h.app.overlay.is_none(), "{:?}", h.app.overlay);
    assert!(!h.app.should_quit);
    assert_eq!(cursor(&h), (0, 0), "nor did it move");
}

/// The connection form's fields take text; its open dropdown moves.
#[test]
fn the_connection_form_decides_by_what_is_focused() {
    use crate::keymap::KeyContext;
    let mut h = grid_harness();
    h.app.keymap = colemak();
    h.app.open_new_form();
    // It opens on the name: typed.
    assert_eq!(h.app.key_context(), KeyContext::Literal);
    h.keys("mine");
    assert_eq!(h.app.form.as_ref().map(|f| f.name()), Some("mine"));
    // The database's dropdown: a list.
    h.key(KeyCode::Up);
    h.key(KeyCode::Enter);
    assert!(h.app.form.as_ref().is_some_and(|f| f.choosing()));
    assert_eq!(h.app.key_context(), KeyContext::Commands);
    h.key(KeyCode::Esc);
    assert!(h.app.form.is_some(), "Esc closed the dropdown only");
    assert_eq!(h.app.key_context(), KeyContext::Literal);
}

/// Every overlay a paste types into is one where nothing is translated.
#[test]
fn overlays_that_take_text_translate_nothing() {
    use crate::keymap::KeyContext;
    let overlays = [
        Overlay::Keys {
            filter: String::new(),
            selected: 0,
        },
        Overlay::RenameTab {
            tab: 0,
            text: String::new(),
        },
        Overlay::Find {
            text: String::new(),
        },
        Overlay::Filter {
            text: String::new(),
            before: String::new(),
        },
        Overlay::JumpColumn {
            text: String::new(),
            before: 0,
        },
        Overlay::Command {
            text: String::new(),
            selected: 0,
        },
        Overlay::EditCell {
            column: String::new(),
            null: false,
            text: String::new(),
        },
        Overlay::TabList {
            query: String::new(),
            selected: 0,
        },
        Overlay::DiagramFind {
            query: String::new(),
            selected: 0,
        },
        Overlay::Connections {
            filter: Some(String::new()),
            selected: 0,
        },
        Overlay::CopyAs,
        Overlay::About,
    ];
    for o in &overlays {
        assert_eq!(o.key_context(), KeyContext::Literal, "{o:?}");
    }
    for o in [
        Overlay::Connections {
            filter: None,
            selected: 0,
        },
        Overlay::Columns { selected: 0 },
        Overlay::CatalogMenu { selected: 0 },
    ] {
        assert!(!o.takes_text());
        assert_eq!(o.key_context(), KeyContext::Commands, "{o:?}");
    }
}

#[test]
fn the_keys_menu_lists_the_movements_with_their_keys() {
    let mut h = grid_harness();
    h.app.keymap = colemak();
    h.keys("?");
    h.keys("move");
    for row in ["m, ← h", "n, ↓ j", "e, ↑ k", "i, → l"] {
        assert!(h.contains(row), "{row}\n{}", h.screen());
    }
    // Run from the menu, a movement moves the pane.
    h.keys(" down");
    h.key(KeyCode::Enter);
    assert!(h.app.overlay.is_none());
    assert_eq!(cursor(&h), (1, 0));
}

#[test]
fn what_went_wrong_while_starting_is_all_shown_until_acknowledged() {
    let mut h = Harness::new(100, 30);
    // Nothing went wrong: nothing opens.
    h.app.show_startup_notices(&[]);
    assert!(h.app.overlay.is_none());

    let (keymap, errors) = crate::keymap::Keymap::from_settings(
        &[
            (
                "move_down".to_owned(),
                tablecli_store::KeyList::One("n".into()),
            ),
            (
                "start_typing".to_owned(),
                tablecli_store::KeyList::One("n".into()),
            ),
            (
                "no_such_action".to_owned(),
                tablecli_store::KeyList::One("x".into()),
            ),
        ]
        .into_iter()
        .collect(),
        tablecli_store::KeyPreset::Default,
    );
    h.app.keymap = keymap;
    assert_eq!(errors.len(), 2, "{errors:?}");
    h.app.show_startup_notices(&errors);
    // A message that arrives later doesn't take it away, as it would in
    // the status line.
    h.app.status = Some(crate::app::Outcome::Info("Connected".into()));
    h.draw();
    assert!(h.contains("While starting"), "{}", h.screen());
    assert!(
        h.contains("unknown action “no_such_action”"),
        "{}",
        h.screen()
    );
    assert!(
        h.contains("“n” is bound to move_down and to start_typing"),
        "every problem, not only the last\n{}",
        h.screen()
    );
    // A long one wraps inside the box.
    assert!(h.contains("the editor pane"), "{}", h.screen());
    // Keys don't reach the panes under it; Enter acknowledges.
    h.keys("x");
    assert!(matches!(h.app.overlay, Some(Overlay::Alert { .. })));
    assert_eq!(h.app.tabs[0].editor.text(), "");
    h.key(KeyCode::Enter);
    assert!(h.app.overlay.is_none());

    // One problem is shown as it is, without a bullet.
    h.app
        .show_startup_notices(&["Settings ignored: line 3".to_owned()]);
    h.draw();
    assert!(h.contains("Settings ignored: line 3"), "{}", h.screen());
    assert!(!h.contains("• Settings ignored"), "{}", h.screen());
}

// ----- the mutation panel ------------------------------------------------------

/// The panel `e` opens on a ClickHouse row (`crate::mutation`), for a
/// `name` cell of a row named by its sorting key, a value too long to show
/// and a float left out of the `WHERE`.
fn mutation_panel() -> Overlay {
    use tablecli_core::{Column, Dialect, Value};
    let columns = vec![
        Column::new("id", "UInt64"),
        Column::new("ts", "DateTime64(3)"),
        Column::new("name", "String"),
        Column::new("score", "Float32"),
    ];
    let row = [
        Value::Int(1),
        Value::Timestamp("2026-01-02 03:04:05.678".into()),
        Value::text(format!("ada {}", "x".repeat(300))),
        Value::Float(1.5),
    ];
    let written = crate::mutation::write(
        Dialect::ClickHouse,
        "`shop`.`events`",
        &columns,
        &[0, 1, 2, 3],
        &[&row],
        &[],
        crate::mutation::Change::Update(2),
    );
    Overlay::Mutation(Box::new(crate::mutation::Mutation {
        session: 0,
        database: "ClickHouse".into(),
        column: Some("name".into()),
        rows: 1,
        written,
    }))
}

#[test]
fn the_mutation_panel_fits_80_by_24_and_stays_narrow_when_wide() {
    for (w, h) in [(80, 24), (160, 45), (300, 80)] {
        let mut h = Harness::new(w, h);
        h.app.push_overlay(mutation_panel());
        h.draw();
        let screen = h.screen();
        for text in [
            "ClickHouse rows aren't edited in place",
            "is a mutation",
            "To change name yourself, run:",
            "ALTER TABLE `shop`.`events`",
            "UPDATE `name` = 'ada xxx",
            "It may match more than this row",
            "Left out of the WHERE: score",
            "open in a new tab",
            "copy",
            "close",
        ] {
            assert!(
                h.contains(text),
                "{text:?} at {w}×{h:?}:\n{screen}",
                h = h.buf().area.height
            );
        }
        // The long value is cut on screen, with the quote that closes it.
        assert!(h.contains("xxx…'"), "{screen}");
        let area = h.app.areas.overlay.expect("the panel's area");
        assert!(area.width <= 78, "{area:?}");
        assert!(area.right() <= w && area.bottom() <= h.buf().area.height);
    }
}

#[test]
fn the_mutation_panel_s_keys_open_a_tab_copy_and_close() {
    let mut h = Harness::new(80, 24);
    let tabs = h.app.tabs.len();
    // Enter: the whole statement in a new tab's editor, not run.
    h.app.push_overlay(mutation_panel());
    h.draw();
    h.key(KeyCode::Enter);
    assert!(h.app.overlay.is_none());
    assert_eq!(h.app.tabs.len(), tabs + 1);
    let text = h.app.tabs[h.app.tab].editor.text();
    assert!(
        text.starts_with("ALTER TABLE `shop`.`events`\nUPDATE `name` = 'ada "),
        "{text}"
    );
    assert!(text.contains(&"x".repeat(300)), "the whole value: {text}");
    // No sorting key: every column shown but the float names the row.
    assert!(
        text.contains(
            "\nWHERE `id` = 1\n  AND `ts` = '2026-01-02 03:04:05.678'\n  AND `name` = 'ada "
        ),
        "{text}"
    );
    assert!(text.ends_with("x';") && !text.contains("score"), "{text}");
    assert!(h.app.tabs[h.app.tab].running.is_none(), "nothing runs");
    // c: copied, the panel closed.
    h.app.push_overlay(mutation_panel());
    h.draw();
    h.keys("c");
    assert!(h.app.overlay.is_none());
    assert!(
        format!("{:?}", h.app.status).contains("Copied the statement"),
        "{:?}",
        h.app.status
    );
    // Esc closes; so does a click outside, and a click on a hint runs it.
    h.app.push_overlay(mutation_panel());
    h.draw();
    h.key(KeyCode::Esc);
    assert!(h.app.overlay.is_none());
    h.app.push_overlay(mutation_panel());
    h.draw();
    h.click_at(0, 23, MouseButton::Left);
    assert!(h.app.overlay.is_none(), "{}", h.screen());
    h.app.push_overlay(mutation_panel());
    h.draw();
    let tabs = h.app.tabs.len();
    h.click("open in a new tab");
    assert!(h.app.overlay.is_none());
    assert_eq!(h.app.tabs.len(), tabs + 1);
}

#[test]
fn a_mutation_too_long_for_the_screen_is_cut_in_the_panel_only() {
    use tablecli_core::{Column, Dialect, Value};
    let columns = vec![Column::new("id", "UInt64")];
    let rows: Vec<[Value; 1]> = (0..40).map(|i| [Value::Int(i)]).collect();
    let rows: Vec<&[Value]> = rows.iter().map(|r| &r[..]).collect();
    let written = crate::mutation::write(
        Dialect::ClickHouse,
        "`shop`.`events`",
        &columns,
        &[0],
        &rows,
        &["id".into()],
        crate::mutation::Change::Delete,
    );
    let mut h = Harness::new(80, 24);
    h.app
        .push_overlay(Overlay::Mutation(Box::new(crate::mutation::Mutation {
            session: 0,
            database: "ClickHouse".into(),
            column: None,
            rows: 40,
            written,
        })));
    h.draw();
    let screen = h.screen();
    assert!(h.contains("To delete these 40 rows yourself"), "{screen}");
    assert!(
        h.contains("the whole statement goes to the tab"),
        "{screen}"
    );
    assert!(h.contains("It may match more than these rows"), "{screen}");
    assert!(h.contains("open in a new tab"), "{screen}");
    assert!(!h.contains("`id` = 39"), "{screen}");
    h.key(KeyCode::Enter);
    let text = h.app.tabs[h.app.tab].editor.text();
    assert!(text.ends_with("OR (`id` = 39);"), "{text}");
}
