//! The whole screen drawn from a database whose names and values are
//! hostile: table, column and type names and cell values carrying
//! terminal escape sequences and other control characters. Every view and
//! overlay is drawn, and every cell of the buffer is looked at: a control
//! character in a cell goes to the terminal as it is, where it can set the
//! window title, change colours or clear the screen.
//!
//! The overlays and views are listed with exhaustive matches
//! ([`overlay_kind`], [`view_kind`]): a new one doesn't compile until it
//! is given a number here, and the test fails until it is drawn.

use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, CellKind, ConfirmAction, Focus, Msg, Outcome, Overlay, PasswordText};
use crate::view::{Tone, View};

/// What a terminal would act on: an OSC that sets the window title, CSI
/// sequences (colour, clear screen) in their 7-bit and 8-bit forms, a DCS
/// string, BEL, newline, tab, carriage return, DEL and NEL. No NUL: SQL
/// text can't hold one (cell values get one separately).
const NASTY: &str =
    "a\x1b]0;PWNED\x07b\x1b[31mc\x1b[2Jd\ne\tf\rg\x7fh\u{9b}2Ji\u{85}j\x1bPk\x1b\\l\u{90}m";

/// `text` as a quoted SQL identifier.
fn ident(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// A JSON document whose keys and strings are [`NASTY`] once read.
fn nasty_json() -> String {
    serde_json::json!({
        format!("k{NASTY}"): [format!("v{NASTY}"), { NASTY: 1 }],
    })
    .to_string()
}

/// A dashboard whose page names, titles, figures, rows, row actions and
/// note are [`NASTY`], read once, showing page `page`.
fn nasty_dashboard(page: usize) -> crate::dashboard::Dashboard {
    use tablecli_core::dashboard::{Dashboard, Figure, Maintenance, Page, Unit};
    use tablecli_core::{Column, Value};
    let pages = Dashboard {
        pages: vec![
            Page::figures(
                NASTY,
                NASTY,
                NASTY,
                "select 1",
                vec![
                    Figure::new("t", NASTY, Unit::Text),
                    Figure::new("n", NASTY, Unit::Count).of("m"),
                    Figure::new("c", NASTY, Unit::Count).counter(),
                ],
            ),
            Page::rows(NASTY, NASTY, NASTY, "select 2").action(NASTY, NASTY, "select 3", true),
            Page::note(NASTY, NASTY, NASTY, NASTY),
            Page::actions(
                NASTY,
                NASTY,
                NASTY,
                vec![Maintenance {
                    name: NASTY.into(),
                    about: NASTY.into(),
                    locks: NASTY.into(),
                    statement: NASTY.into(),
                    ..Default::default()
                }],
            ),
        ],
    };
    let mut d = crate::dashboard::Dashboard::with_pages(0, pages);
    let columns = vec![
        Column::new("t", "text"),
        Column::new("n", "int"),
        Column::new("m", "int"),
        Column::new("c", "int"),
    ];
    d.pages[0].samples.push(crate::dashboard::Sample {
        at: std::time::Instant::now(),
        columns,
        row: vec![
            Value::Text(NASTY.into()),
            Value::Int(5),
            Value::Int(10),
            Value::Int(3),
        ]
        .into(),
    });
    d.pages[0].read = crate::dashboard::Read::Done;
    d.pages[1].results.refresh_rows(
        vec![Column::new(NASTY, NASTY)],
        vec![vec![Value::Text(NASTY.into())].into()],
    );
    d.pages[1].read = crate::dashboard::Read::Done;
    d.select(page);
    d
}

/// Every overlay kind, numbered; no wildcard, so a new overlay must be
/// added here (and then drawn, or the test fails).
fn overlay_kind(o: &Overlay) -> usize {
    match o {
        Overlay::Keys { .. } => 0,
        Overlay::Cell { .. } => 1,
        Overlay::Confirm { .. } => 2,
        Overlay::RenameTab { .. } => 3,
        Overlay::Export { .. } => 4,
        Overlay::Alert { .. } => 5,
        Overlay::CopyAs => 6,
        Overlay::About => 7,
        Overlay::CatalogMenu { .. } => 8,
        Overlay::Find { .. } => 9,
        Overlay::Columns { .. } => 10,
        Overlay::References { .. } => 11,
        Overlay::Themes { .. } => 12,
        Overlay::DiagramFind { .. } => 13,
        Overlay::TabList { .. } => 14,
        Overlay::CatalogSearch { .. } => 15,
        Overlay::Saved { .. } => 16,
        Overlay::EditCell { .. } => 17,
        Overlay::Filter { .. } => 18,
        Overlay::JumpColumn { .. } => 19,
        Overlay::Command { .. } => 20,
        Overlay::Password { .. } => 21,
        Overlay::Connections { .. } => 22,
        Overlay::History { .. } => 23,
        Overlay::ChartPick { .. } => 24,
        Overlay::RowActions { .. } => 25,
        Overlay::Maintenance { .. } => 26,
        Overlay::DiagramChoose { .. } => 27,
        Overlay::Mutation(_) => 28,
    }
}
const OVERLAY_KINDS: usize = 29;

/// Every results view, numbered (as [`overlay_kind`]).
fn view_kind(v: &View) -> usize {
    match v {
        View::Grid => 0,
        View::Text(_) => 1,
        View::Diagram(_) => 2,
        View::SchemaDiff(_) => 3,
    }
}
const VIEW_KINDS: usize = 4;

/// The app on a SQLite database full of [`NASTY`] names and values, and
/// the terminal it draws to.
pub(super) struct Screen {
    pub(super) term: Terminal<TestBackend>,
    pub(super) app: App,
    rx: UnboundedReceiver<Msg>,
    /// Overlays only the app can make (from what it read), kept to be
    /// drawn again.
    made: Vec<Overlay>,
    /// Screens whose drawing panicked: what was drawn, and the message.
    pub(super) panics: Vec<String>,
}

impl Screen {
    /// Hands the app its messages until the work it started is done.
    async fn settle(&mut self) {
        crate::test_support::settle(&mut self.app, &mut self.rx).await;
    }

    fn key(&mut self, code: KeyCode) {
        self.app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// Draws a frame and returns it as the app drew it, before it would
    /// go to the terminal (ratatui's diff asserts on control characters
    /// in debug builds, which would hide where they are).
    fn draw(&mut self) -> &Buffer {
        self.term.current_buffer_mut().reset();
        let mut frame = self.term.get_frame();
        super::draw(&mut frame, &mut self.app);
        self.term.current_buffer_mut()
    }

    /// Draws, and hands the frame to `check`; a panic while drawing is
    /// recorded in [`Screen::panics`] rather than ending the test, so one
    /// run lists every screen that fails.
    fn shot(&mut self, what: &str, check: &mut dyn FnMut(&str, &Buffer)) {
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.draw();
        }));
        match drawn {
            Ok(()) => check(what, self.term.current_buffer_mut()),
            Err(e) => {
                let message = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_default();
                let area = self.term.current_buffer_mut().area;
                self.panics
                    .push(format!("{}×{} {what}: {message}", area.width, area.height));
            }
        }
    }

    /// Makes the terminal `width` × `height`.
    pub(super) fn resize(&mut self, width: u16, height: u16) {
        self.term.backend_mut().resize(width, height);
        self.term
            .resize(ratatui::layout::Rect::new(0, 0, width, height))
            .expect("the test backend doesn't fail");
    }

    /// Connects, fills the database, expands the catalog, and opens what
    /// can only be opened from data: the grid, the diagram, the tables
    /// referencing a row.
    pub(super) async fn new(width: u16, height: u16) -> Self {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let mut s = Self {
            term: Terminal::new(TestBackend::new(width, height)).expect("test terminal"),
            app,
            rx,
            made: Vec::new(),
            panics: Vec::new(),
        };
        let adapter = crate::registry::by_id("sqlite").expect("the sqlite feature is on");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        s.app
            .init_connections(Some(crate::connections::StartTarget::Adhoc(
                adapter, parsed,
            )));
        s.settle().await;
        s.app.dismiss_overlays();
        let t = ident(NASTY);
        let id = ident(&format!("id{NASTY}"));
        let v = ident(&format!("v{NASTY}"));
        let ty = ident(&format!("text{NASTY}"));
        let r = ident(&format!("ref{NASTY}"));
        let r2 = ident(&format!("ref2{NASTY}"));
        let doc = ident(&format!("doc{NASTY}"));
        // JSON escapes the control characters; the value read back has them.
        let json = nasty_json().replace('\'', "''");
        s.app.run(vec![
            format!(
                "create table {t} ({id} integer primary key, {v} {ty}, {r} integer references {t}({id}), {r2} integer references {t}({id}), {doc} json)"
            ),
            format!("insert into {t} values (1, '{NASTY}', null, null, '{json}')"),
            format!("insert into {t} values (2, 'nul' || char(0) || '{NASTY}', 1, 1, null)"),
        ]);
        s.settle().await;
        let label = NASTY.to_owned();
        s.app.sessions[0].label.clone_from(&label);
        s.app.catalog.rename_session(0, label.clone(), label);
        // Every node of the catalog expanded, down to the columns.
        // (Not with `→`: on the Dashboard and Diagram rows it opens them.)
        s.app.set_focus(Focus::Catalog);
        s.app.catalog.first();
        for _ in 0..16 {
            if let Some(request) = s.app.catalog.expand() {
                s.app.spawn_load(request);
                s.settle().await;
            }
            s.key(KeyCode::Down);
        }
        // The table, opened from the catalog: its rows, with a source, so
        // `O` finds the rows referencing one.
        let session = 0;
        let found = s
            .app
            .catalog
            .searchable()
            .into_iter()
            .find(|f| f.kind == tablecli_core::ObjectKind::Table)
            .expect("the table is in the catalog");
        s.app
            .open_path_in_tab(session, found.path.clone(), NASTY.into());
        s.settle().await;
        s.app.set_focus(Focus::Results);
        s.key(KeyCode::Char('O'));
        s.settle().await;
        if let Some(o @ Overlay::References { .. }) = s.app.overlay.take() {
            s.made.push(o);
        }
        s.app.dismiss_overlays();
        // The rows again, as a chart: bars named by the text column, the
        // marker on the first (its values read out under the labels).
        s.app.open_path_in_tab(session, found.path, NASTY.into());
        s.settle().await;
        s.app.set_focus(Focus::Results);
        s.app.show_chart(true);
        {
            use crate::chart::{Across, Settings, Shape};
            let r = s.app.tabs[s.app.tab].results_mut();
            r.chart.settings = Some(Settings {
                across: Across::Column(1),
                up: vec![0],
                shape: Shape::Bars,
            });
            r.chart.by_hand = true;
            r.chart.marker = Some(0);
            r.sync_chart();
        }
        assert!(s.app.tabs[s.app.tab].chart_shown(), "{:?}", s.app.status);
        // The diagram, in a tab of its own.
        s.app.catalog.first();
        s.app.run_command(":erd");
        s.settle().await;
        // Again at Keys and at Names, the table's name in boxes of other
        // sizes; and a note on the first row.
        for detail in [crate::erd::Detail::Keys, crate::erd::Detail::Names] {
            s.app.catalog.first();
            s.app.run_command(":erd");
            s.settle().await;
            let view = s.app.tabs[s.app.tab].view.diagram_mut();
            let view = view.expect("the diagram is drawn");
            view.set_detail(detail);
            view.note = Some(NASTY.into());
        }
        // Around the table: its name in the first row's Around label, the
        // history filled so Back and Forward are live.
        s.app.catalog.first();
        s.app
            .open_diagram(vec![tablecli_core::erd::Pick::new(NASTY, 1)]);
        s.settle().await;
        {
            let view = s.app.tabs[s.app.tab].view.diagram_mut();
            let view = view.expect("drawn around the table");
            assert!(view.centre().is_some(), "around it");
            view.back.push(view.stop());
            view.forward.push(view.stop());
        }
        // A schema diff: the table only on the left, its columns, keys and
        // index shown in full.
        s.app
            .run(vec!["ATTACH DATABASE ':memory:' AS empty".to_owned()]);
        s.settle().await;
        s.app.run_command(":diff main empty");
        s.settle().await;
        assert!(
            matches!(s.app.tabs[s.app.tab].view, View::SchemaDiff(_)),
            "{:?}",
            s.app.status
        );
        // A message in a third.
        s.app.new_tab(Some(NASTY.into()));
        s.app.tabs[s.app.tab].show_message(Tone::Error, NASTY);
        // The server's messages, as a page after a result set, in a fourth.
        s.app.new_tab(Some(NASTY.into()));
        let tab = &mut s.app.tabs[s.app.tab];
        tab.begin_result_set(0, vec![tablecli_core::Column::new(NASTY, NASTY)]);
        let said = [tablecli_core::Message::new(NASTY, NASTY)];
        tab.add_note(0, 1, crate::messages::lines(&said, 0));
        tab.show_result(1);
        // Dashboards whose pages, figures, rows and actions are hostile:
        // one on its figures, one on its rows (with their actions).
        for page in [0, 1] {
            s.app.new_tab(Some(NASTY.into()));
            let tab = &mut s.app.tabs[s.app.tab];
            tab.dashboard = Some(Box::new(nasty_dashboard(page)));
        }
        for tab in &mut s.app.tabs {
            tab.name = NASTY.into();
            tab.editor.set_text(&format!("select '{NASTY}'"));
        }
        s.app.status = Some(Outcome::Error(NASTY.into()));
        s.app.state = Some(tablecli_store::StateDb::in_memory().expect("in-memory state"));
        let mut options = tablecli_core::OptionValues::new();
        options.insert("path".into(), NASTY.into());
        if let Some(state) = &s.app.state {
            state
                .record_opened(&tablecli_store::RecentConnection {
                    profile_id: None,
                    adapter: "sqlite".into(),
                    label: NASTY.into(),
                    options,
                    opened_at: 1,
                })
                .expect("in-memory state");
        }
        s
    }

    /// Every overlay, with [`NASTY`] in each text it shows.
    fn overlays(&self) -> Vec<Overlay> {
        let json = nasty_json();
        let tree = crate::ui::json_tree::parse(&json)
            .map(|root| Box::new(crate::ui::json_tree::JsonTree::new(root)));
        assert!(tree.is_some(), "{json}");
        let mut list = vec![
            Overlay::Keys {
                filter: String::new(),
                selected: 0,
            },
            Overlay::Keys {
                filter: NASTY.into(),
                selected: 0,
            },
            Overlay::Confirm {
                message: NASTY.into(),
                action: ConfirmAction::RunSql {
                    session: 0,
                    sql: NASTY.into(),
                    verb: "Drop",
                },
            },
            // The trust dialog wraps and scrolls its text: another path.
            Overlay::Confirm {
                message: NASTY.repeat(40),
                action: ConfirmAction::TrustProject {
                    session: 0,
                    then: crate::connections::TrustThen::Open,
                    scroll: 3,
                },
            },
            Overlay::RenameTab {
                tab: self.app.tabs[0].id,
                text: NASTY.into(),
            },
            Overlay::Export {
                path: NASTY.into(),
                format: crate::export::Format::Csv,
            },
            Overlay::Alert {
                title: NASTY.into(),
                message: NASTY.into(),
            },
            Overlay::CopyAs,
            Overlay::About,
            Overlay::CatalogMenu { selected: 0 },
            Overlay::Find { text: NASTY.into() },
            Overlay::Columns { selected: 0 },
            Overlay::Themes {
                selected: 0,
                before: Box::new(self.app.theme.clone()),
            },
            Overlay::DiagramFind {
                query: String::new(),
                selected: 0,
            },
            Overlay::DiagramFind {
                query: NASTY.into(),
                selected: 0,
            },
            Overlay::TabList {
                query: String::new(),
                selected: 0,
            },
            Overlay::DiagramChoose {
                choose: crate::erd::Choose::Detail,
                selected: 2,
            },
            Overlay::DiagramChoose {
                choose: crate::erd::Choose::Steps,
                selected: 9,
            },
            Overlay::ChartPick {
                pick: crate::chart::Pick::Across,
                selected: 0,
            },
            Overlay::ChartPick {
                pick: crate::chart::Pick::Up,
                selected: 1,
            },
            Overlay::ChartPick {
                pick: crate::chart::Pick::As,
                selected: 5,
            },
            Overlay::CatalogSearch {
                query: NASTY.into(),
                hits: self.app.catalog.searchable(),
                selected: 0,
            },
            Overlay::Saved {
                items: vec![tablecli_store::SavedQuery {
                    name: NASTY.into(),
                    sql: NASTY.into(),
                    adapter: Some(NASTY.into()),
                    connection: Some(NASTY.into()),
                    saved_at: 1,
                }],
                filter: NASTY.into(),
                selected: 0,
            },
            Overlay::EditCell {
                column: NASTY.into(),
                null: false,
                text: NASTY.into(),
            },
            Overlay::Filter {
                text: NASTY.into(),
                before: String::new(),
            },
            Overlay::JumpColumn {
                text: NASTY.into(),
                before: 0,
            },
            Overlay::Command {
                text: NASTY.into(),
                selected: 0,
            },
            Overlay::Password {
                session: 0,
                text: PasswordText(NASTY.into()),
                retry: true,
            },
            Overlay::Connections {
                filter: None,
                selected: 0,
            },
            Overlay::RowActions { selected: 0 },
            Overlay::Mutation(Box::new(crate::mutation::Mutation {
                session: 0,
                database: NASTY.into(),
                column: Some(NASTY.into()),
                rows: 1,
                written: crate::mutation::write(
                    tablecli_core::Dialect::ClickHouse,
                    &tablecli_core::Dialect::ClickHouse.quote_ident(NASTY),
                    &[
                        tablecli_core::Column::new(NASTY, NASTY),
                        tablecli_core::Column::new("f", "Float64"),
                    ],
                    &[0, 1],
                    &[&[
                        tablecli_core::Value::text(NASTY),
                        tablecli_core::Value::Float(1.5),
                    ]],
                    &[NASTY.into()],
                    crate::mutation::Change::Update(0),
                ),
            })),
            Overlay::Maintenance {
                session: 0,
                on: NASTY.into(),
                entries: vec![crate::maintenance::Entry {
                    action: tablecli_core::dashboard::Maintenance::new(NASTY, NASTY, NASTY, NASTY),
                    sql: NASTY.into(),
                    object: Some(NASTY.into()),
                }],
                selected: 0,
                why: None,
            },
            Overlay::Maintenance {
                session: 0,
                on: NASTY.into(),
                entries: Vec::new(),
                selected: 0,
                why: Some(NASTY.into()),
            },
            Overlay::Confirm {
                message: NASTY.into(),
                action: ConfirmAction::Maintenance {
                    session: 0,
                    entry: Box::new(crate::maintenance::Entry {
                        action: tablecli_core::dashboard::Maintenance::new(
                            NASTY, NASTY, NASTY, NASTY,
                        ),
                        sql: NASTY.into(),
                        object: Some(NASTY.into()),
                    }),
                },
            },
            Overlay::Connections {
                filter: Some(NASTY.into()),
                selected: 0,
            },
            Overlay::History {
                filter: NASTY.into(),
                selected: 0,
                items: vec![tablecli_store::HistoryEntry {
                    at: 1,
                    profile_id: None,
                    connection: NASTY.into(),
                    adapter: NASTY.into(),
                    sql: NASTY.into(),
                    ok: false,
                    ms: 1,
                    pinned: false,
                }],
            },
        ];
        for kind in [
            CellKind::Text,
            CellKind::Json,
            CellKind::Sql(tablecli_core::Dialect::Sqlite),
            CellKind::Plan,
        ] {
            list.push(Overlay::Cell {
                title: NASTY.into(),
                text: NASTY.into(),
                scroll: 0,
                kind,
                tree: None,
            });
        }
        list.push(Overlay::Cell {
            title: NASTY.into(),
            text: json,
            scroll: 0,
            kind: CellKind::Json,
            tree,
        });
        list.extend(self.made.iter().cloned());
        list
    }

    /// Draws every view, pane focus and overlay, and the completion popup
    /// and the connection form, calling `check` with what was drawn.
    /// Returns which overlay and view kinds were drawn.
    pub(super) fn every_screen(
        &mut self,
        check: &mut dyn FnMut(&str, &Buffer),
    ) -> (BTreeSet<usize>, BTreeSet<usize>) {
        let overlays = self.overlays();
        let mut overlay_kinds = BTreeSet::new();
        let mut view_kinds = BTreeSet::new();
        for tab in 0..self.app.tabs.len() {
            self.app.select_tab(tab);
            view_kinds.insert(view_kind(&self.app.tabs[tab].view));
            for focus in [Focus::Catalog, Focus::Editor, Focus::Results] {
                for zoomed in [false, true] {
                    self.app.set_focus(focus);
                    self.app.zoomed = zoomed;
                    let what = format!("tab {tab}, {focus:?}, zoomed {zoomed}");
                    self.shot(&what, check);
                }
            }
            self.app.zoomed = false;
            for overlay in &overlays {
                overlay_kinds.insert(overlay_kind(overlay));
                self.app.overlay = Some(overlay.clone());
                let what = format!("tab {tab}, overlay {overlay:?}");
                self.shot(&what, check);
            }
            self.app.overlay = None;
        }
        // Two overlays, one dimmed under the other.
        self.app.overlay_stack = vec![overlays[0].clone()];
        self.app.overlay = Some(overlays[2].clone());
        self.shot("stacked overlays", check);
        self.app.overlay_stack.clear();
        self.app.overlay = None;
        // The completion popup, in the editor.
        self.app.select_tab(0);
        self.app.set_focus(Focus::Editor);
        self.app.insert = true;
        self.app.completion = Some(crate::ui::complete::Completion {
            items: (0..12)
                .map(|i| crate::ui::complete::Candidate {
                    text: format!("{i}{NASTY}"),
                    label: "col",
                })
                .collect(),
            selected: 3,
            prefix_chars: 0,
        });
        self.shot("completion", check);
        self.app.completion = None;
        // The connection form, then its drop-down.
        let mut values = tablecli_core::OptionValues::new();
        values.insert("path".into(), NASTY.into());
        self.app.form = Some(crate::ui::form::ConnectionForm::prefilled(
            crate::registry::adapters(),
            "sqlite",
            NASTY,
            &values,
            &[],
            &std::collections::BTreeMap::new(),
        ));
        self.shot("form", check);
        if let Some(form) = &mut self.app.form {
            // Up to the adapter row; Enter opens its drop-down.
            form.on_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
            form.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        }
        self.shot("form drop-down", check);
        self.app.form = None;
        (overlay_kinds, view_kinds)
    }
}

/// The cells of `buf` holding a control character, as `(x, y, symbol)`.
pub(super) fn control_cells(buf: &Buffer) -> Vec<(u16, u16, String)> {
    let area = buf.area;
    let mut found = Vec::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let symbol = buf[(x, y)].symbol();
            if symbol.chars().any(char::is_control) {
                found.push((x, y, symbol.escape_default().to_string()));
            }
        }
    }
    found
}

#[tokio::test]
async fn hostile_names_and_values_never_put_a_control_character_on_screen() {
    let mut s = Screen::new(140, 45).await;
    assert!(
        s.made
            .iter()
            .any(|o| matches!(o, Overlay::References { items, .. } if !items.is_empty())),
        "`O` lists the rows referencing one: {:?}",
        s.app.status
    );
    // What's drawn holds the names and values: the table's rows, the
    // catalog down to its columns.
    assert!(
        s.app.tabs.iter().any(|t| t.results().loaded_rows() == 2),
        "the table's rows are loaded"
    );
    let columns = s.app.catalog.names(0);
    assert!(
        columns
            .iter()
            .any(|(k, n, _)| *k == tablecli_core::ObjectKind::Column && *n == format!("id{NASTY}")),
        "{columns:?}"
    );
    let mut dirty = Vec::new();
    let (overlays, views) = s.every_screen(&mut |what, buf| {
        let cells = control_cells(buf);
        if !cells.is_empty() {
            dirty.push(format!("{what}: {:?}", &cells[..cells.len().min(5)]));
        }
    });
    assert_eq!(
        overlays,
        (0..OVERLAY_KINDS).collect(),
        "every overlay is drawn"
    );
    assert_eq!(views, (0..VIEW_KINDS).collect(), "every view is drawn");
    assert!(dirty.is_empty(), "{}", dirty.join("\n"));
}

/// Every view, overlay and popup, drawn on terminals from one cell to
/// 2,000 columns: none writes outside the screen (a `Buffer` index out of
/// its area panics, in release builds too) or a control character.
#[tokio::test]
async fn every_screen_fits_any_terminal_size() {
    let mut s = Screen::new(140, 45).await;
    let mut dirty = Vec::new();
    for (w, h) in [(1, 1), (20, 3), (80, 7), (2_000, 50), (7, 30), (300, 5)] {
        s.resize(w, h);
        s.every_screen(&mut |what, buf| {
            let cells = control_cells(buf);
            if !cells.is_empty() {
                dirty.push(format!(
                    "{w}×{h} {what}: {:?}",
                    &cells[..cells.len().min(3)]
                ));
            }
        });
    }
    let panics = std::mem::take(&mut s.panics);
    assert!(
        panics.is_empty(),
        "{} screens panicked:\n{}",
        panics.len(),
        panics.join("\n")
    );
    assert!(dirty.is_empty(), "{}", dirty.join("\n"));
}
