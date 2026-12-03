//! The ER diagram: the tables of a connection, database or schema and
//! their foreign keys, drawn in a new tab's results pane (boxes and lines,
//! scrollable, `/` finds a table), with the Mermaid text in its editor
//! (`:w` saves it, `y` in the drawing copies it). Opened from the
//! catalog's **Diagram** row under a connection, `a` in the catalog (or
//! `e` in its actions menu: around a table, or of a database or schema),
//! and `:erd`.

pub(crate) mod draw;
#[cfg(all(test, feature = "sqlite"))]
pub(crate) mod tests;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::erd::{Diagram, Pick};
use tablecli_core::{ObjectKind, ObjectPath};

use crate::app::{App, Focus, Msg, Outcome, Overlay};
use crate::ui::catalog::SessionId;

/// Whether connections of this adapter draw diagrams. The catalog's
/// Diagram row, the actions menu's entries, `a` in the catalog and `:erd`
/// all ask this, so they agree.
pub(crate) fn draws(info: &tablecli_core::AdapterInfo) -> bool {
    info.capabilities.diagram
}

pub(crate) use draw::Detail;

/// A diagram of more tables than this opens at [`Detail::Keys`]: at
/// Columns it would be mostly scrolling.
pub(crate) const KEYS_PAST: usize = 40;

/// The level a diagram of `tables` tables opens at.
pub(crate) fn opening_detail(tables: usize) -> Detail {
    if tables > KEYS_PAST {
        Detail::Keys
    } else {
        Detail::Columns
    }
}

/// A diagram read and laid out (in the background), ready to show.
#[derive(Debug)]
pub(crate) struct Loaded {
    /// Its tables drawn, with what was asked for (the database or schema,
    /// and the tables).
    pub(crate) view: DiagramView,
    /// It opened at Keys because it is large (not saved at a level).
    pub(crate) large: bool,
}

/// What [`App::draw_text_diagram`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TextDiagram {
    /// The text isn't a Mermaid ER diagram.
    NotOne,
    /// Drawn (or already drawn from this text).
    Drawn,
    /// It can't be read: why, shown in the pane too.
    Invalid(String),
}

/// The list a label of the diagram's first row opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choose {
    /// `Detail: columns ▾`: what a box shows.
    Detail,
    /// `Around orders: 1 step ▾`: how far around the centre, or the
    /// whole diagram.
    Steps,
}

/// The choices of the steps list, in order: steps around the centre
/// (`Some`), then the whole diagram (`None`).
pub(crate) const STEP_CHOICES: [Option<usize>; 3] = [Some(1), Some(2), None];

/// "1 step", "2 steps".
pub(crate) fn steps_text(n: usize) -> String {
    if n == 1 {
        "1 step".to_owned()
    } else {
        format!("{n} steps")
    }
}

/// A place the diagram was at, to go back (or forward) to: what was
/// drawn, at which level, scrolled where, which table outlined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stop {
    pub(crate) picks: Vec<Pick>,
    pub(crate) detail: Detail,
    pub(crate) offset: (usize, usize),
    pub(crate) found: Option<ObjectPath>,
}

/// What a change of what is drawn (a jump, steps, back) came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Went {
    /// Drawn, from the keys the view holds: nothing was asked.
    Drawn,
    /// The view doesn't hold every table's keys (`:erd a b`): they must
    /// be read once, for these picks.
    Read(Vec<Pick>),
}

/// Where the last frame drew the first row's labels and the drawing.
#[derive(Debug, Default, Clone)]
pub(crate) struct Drawn {
    pub(crate) labels: Vec<(ratatui::layout::Rect, crate::actions::Action)>,
    /// The part of the pane showing the drawing (under the labels).
    pub(crate) body: ratatui::layout::Rect,
}

/// The drawing shown in a tab's results pane, and where it's scrolled.
#[derive(Debug, Default)]
pub(crate) struct DiagramView {
    /// The tables drawn, kept to draw them again at another level.
    pub(crate) shown: std::sync::Arc<Diagram>,
    pub(crate) detail: Detail,
    pub(crate) drawing: draw::Drawing,
    /// The full diagram of what is drawn (every column), whatever the
    /// level: what `y` copies and the editor holds.
    pub(crate) mermaid: String,
    pub(crate) tables: usize,
    pub(crate) links: usize,
    pub(crate) skipped: usize,
    /// The visible part of the drawing.
    pub(crate) scroll: crate::view::Scroll,
    /// The table found with `/` or clicked, outlined.
    pub(crate) found: Option<usize>,
    /// The connection the diagram was read from, and each table's path and
    /// name (by index), to open a table from it.
    pub(crate) session: Option<SessionId>,
    pub(crate) paths: Vec<(ObjectPath, String)>,
    /// The database or schema it was read from, to rebuild it after a
    /// restart; `None` when it didn't come from a database (Mermaid text).
    pub(crate) parent: Option<ObjectPath>,
    /// The tables asked for (all of them when empty).
    pub(crate) picks: Vec<Pick>,
    /// Said on the first row after the labels until the next change (a
    /// level chosen for a large diagram, a table without relationships).
    pub(crate) note: Option<String>,
    pub(crate) drawn: Drawn,
    /// Every table's keys under the parent, when they were read (or the
    /// text's tables, for a diagram drawn from Mermaid): what a jump or a
    /// change of steps draws from, without asking the database.
    pub(crate) all: Option<std::sync::Arc<Diagram>>,
    /// Where the diagram was before (last is the latest), and where `‹
    /// Back` came from. Not saved.
    pub(crate) back: Vec<Stop>,
    pub(crate) forward: Vec<Stop>,
    /// The next frame scrolls to the outlined table: set when the size of
    /// the view isn't known yet (a diagram just read).
    pub(crate) recentre: bool,
}

impl DiagramView {
    /// `shown`, drawn at `detail`.
    pub(crate) fn new(shown: Diagram, detail: Detail) -> Self {
        let mut view = Self {
            detail,
            ..Self::default()
        };
        view.show(shown);
        view
    }

    /// Draws `shown` instead of what was drawn, at the same level.
    pub(crate) fn show(&mut self, shown: Diagram) {
        self.drawing = draw::draw(&shown, self.detail);
        self.mermaid = shown.mermaid();
        self.tables = shown.tables.len();
        self.links = shown.links().len();
        self.skipped = shown.skipped;
        self.paths = shown
            .tables
            .iter()
            .map(|t| (t.path.clone(), t.name.clone()))
            .collect();
        self.found = None;
        self.shown = std::sync::Arc::new(shown);
    }

    /// The drawing's size: (columns, rows).
    pub(crate) fn content(&self) -> (usize, usize) {
        (self.drawing.width, self.drawing.height())
    }

    /// The table drawn around (one pick with steps): its index.
    pub(crate) fn centre(&self) -> Option<usize> {
        let [p] = self.picks.as_slice() else {
            return None;
        };
        if p.steps == 0 {
            return None;
        }
        let tables = &self.shown.tables;
        tables
            .iter()
            .position(|t| t.name == p.name)
            .or_else(|| tables.iter().position(|t| p.matches(&t.path)))
    }

    /// The steps around the centre; `None` without one.
    pub(crate) fn steps(&self) -> Option<usize> {
        self.centre().map(|_| self.picks[0].steps)
    }

    /// Table `i` of what is drawn as a pick: its name (qualified when the
    /// diagram spans schemas) and `steps`.
    fn pick_of(&self, i: usize, steps: usize) -> Option<Pick> {
        let t = self.shown.tables.get(i)?;
        let all = self.all.as_deref().unwrap_or(&self.shown);
        let at = all.tables.iter().position(|o| o.path == t.path);
        let name = at.map_or_else(|| self.shown.label(i), |a| all.label(a));
        Some(Pick::new(name, steps))
    }

    /// Where the diagram is, to come back to.
    pub(crate) fn stop(&self) -> Stop {
        Stop {
            picks: self.picks.clone(),
            detail: self.detail,
            offset: self.scroll.offset,
            found: self
                .found
                .and_then(|i| self.shown.tables.get(i))
                .map(|t| t.path.clone()),
        }
    }

    /// Draws `picks` of every table's keys, the place it was at kept to
    /// go back to; the centre outlined and in view. Asks nothing: without
    /// the keys, says which picks must be read.
    pub(crate) fn go(&mut self, picks: Vec<Pick>) -> Result<Went, String> {
        let Some(all) = self.all.clone() else {
            return Ok(Went::Read(picks));
        };
        let shown = all.pick(&picks).map_err(|e| e.to_string())?;
        self.back.push(self.stop());
        self.forward.clear();
        self.arrive(picks, shown, None);
        Ok(Went::Drawn)
    }

    /// Shows `shown` (drawn for `picks`): at `stop`'s level, place and
    /// outline when coming back to one; else centred on the centre.
    fn arrive(&mut self, picks: Vec<Pick>, shown: Diagram, stop: Option<Stop>) {
        if let Some(stop) = &stop {
            self.detail = stop.detail;
        }
        self.picks = picks;
        self.show(shown);
        self.note = None;
        match stop {
            Some(stop) => {
                self.scroll.offset = stop.offset;
                let content = self.content();
                self.scroll.clamp(content);
                self.found = stop
                    .found
                    .and_then(|p| self.shown.tables.iter().position(|t| t.path == p));
            }
            None => {
                self.scroll.offset = (0, 0);
                self.start();
                if let Some(c) = self.found {
                    self.center_on(c);
                }
            }
        }
    }

    /// A diagram drawn around a table starts on it: outlined, and in view
    /// from the first frame; one without relationships says so.
    pub(crate) fn start(&mut self) {
        let Some(c) = self.centre() else {
            return;
        };
        self.found = Some(c);
        self.recentre = true;
        if !self.shown.linked(c) {
            self.note = Some(format!(
                "{} has no relationships: drawn alone",
                self.shown.label(c)
            ));
        }
    }

    /// The diagram around table `i` of what is drawn, at the steps shown
    /// (one from a diagram without a centre).
    pub(crate) fn jump_around(&mut self, i: usize) -> Result<Went, String> {
        if self.centre() == Some(i) {
            return Err(format!("Drawn around {} already", self.shown.label(i)));
        }
        let steps = self.steps().unwrap_or(1);
        let pick = self.pick_of(i, steps).ok_or("No such table")?;
        self.go(vec![pick])
    }

    /// `steps` around the centre (or the outlined table, from a diagram
    /// without a centre); `None`: the whole diagram.
    pub(crate) fn set_steps(&mut self, steps: Option<usize>) -> Result<Went, String> {
        let Some(steps) = steps else {
            if self.picks.is_empty() {
                return Err("The whole diagram is shown".into());
            }
            return self.go(Vec::new());
        };
        if self.steps() == Some(steps) {
            return Err(format!("Already {} around", steps_text(steps)));
        }
        let Some(around) = self.centre().or(self.found) else {
            return Err("Outline a table first (a click on its box, or / to find it)".into());
        };
        let pick = self.pick_of(around, steps).ok_or("No such table")?;
        self.go(vec![pick])
    }

    /// Back to where the diagram was before the last change (`forward`:
    /// the other way). Asks nothing: the places were drawn from the keys
    /// the view holds.
    pub(crate) fn back(&mut self, forward: bool) -> Result<(), String> {
        let here = self.stop();
        let Some(all) = self.all.clone() else {
            return Err("Nothing to go back to".into());
        };
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let Some(stop) = from.pop() else {
            return Err(if forward {
                "Nothing to go forward to".into()
            } else {
                "Nothing to go back to: a jump (a, or ◎ on a box) draws another table".into()
            });
        };
        to.push(here);
        let shown = all.pick(&stop.picks).map_err(|e| e.to_string())?;
        self.arrive(stop.picks.clone(), shown, Some(stop));
        Ok(())
    }

    /// What the first row's Around label says: the centre and the steps,
    /// or what is drawn without one.
    pub(crate) fn around_text(&self) -> (String, String) {
        match self.centre() {
            Some(c) => (
                // As its box names it: cleaned, and cut as long names are.
                format!(
                    "Around {}: ",
                    crate::ui::labels::cut(
                        &self
                            .shown
                            .label(c)
                            .chars()
                            .map(crate::ui::printable)
                            .collect::<String>(),
                        48
                    )
                ),
                steps_text(self.picks[0].steps),
            ),
            None if self.picks.is_empty() => ("Around: ".into(), "all tables".into()),
            None => (
                "Around: ".into(),
                self.picks
                    .iter()
                    .map(Pick::text)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
        }
    }

    /// Draws the same tables at `detail`: laid out again (smaller boxes
    /// may fit where bigger ones scrolled), the lines unchanged. The
    /// outlined table stays outlined and in view; without one, the table
    /// nearest the middle of the view stays there.
    pub(crate) fn set_detail(&mut self, detail: Detail) {
        if detail == self.detail {
            return;
        }
        let keep = self.found.or_else(|| self.near_middle());
        self.detail = detail;
        self.drawing = draw::draw(&self.shown, detail);
        self.note = None;
        if let Some(table) = keep {
            self.scroll_to(table);
        } else {
            let content = self.content();
            self.scroll.clamp(content);
        }
    }

    /// The table whose box's middle is nearest the middle of the view.
    fn near_middle(&self) -> Option<usize> {
        let (ox, oy) = self.scroll.offset;
        let (vw, vh) = self.scroll.viewport;
        let (mx, my) = (ox + vw / 2, oy + vh / 2);
        self.drawing
            .boxes
            .iter()
            .min_by_key(|b| {
                let (bx, by) = (b.x + b.width / 2, b.y + b.height / 2);
                bx.abs_diff(mx).pow(2) + (by.abs_diff(my) * 2).pow(2)
            })
            .map(|b| b.table)
    }

    /// Scrolls so table `table`'s box is in the middle (or as near as the
    /// edges allow).
    pub(crate) fn scroll_to(&mut self, table: usize) {
        let Some(b) = self.drawing.boxes.iter().find(|b| b.table == table) else {
            return;
        };
        let (vw, vh) = self.scroll.viewport;
        let cx = (b.x + b.width / 2).saturating_sub(vw / 2);
        let cy = if b.height >= vh {
            b.y
        } else {
            (b.y + b.height / 2).saturating_sub(vh / 2)
        };
        self.scroll.offset = (cx, cy);
        let content = self.content();
        self.scroll.clamp(content);
    }

    /// Scrolls so table `table`'s box is in the middle (or as near as the
    /// edges allow) and outlines it.
    pub(crate) fn center_on(&mut self, table: usize) {
        if self.drawing.boxes.iter().any(|b| b.table == table) {
            self.scroll_to(table);
            self.found = Some(table);
        }
    }

    /// The entries of `choose`'s list.
    pub(crate) fn entries(&self, choose: Choose) -> Vec<crate::ui::labels::Entry> {
        match choose {
            Choose::Detail => Detail::ALL
                .into_iter()
                .map(|d| crate::ui::labels::Entry {
                    label: d.name().to_owned(),
                    hint: d.about().to_owned(),
                    chosen: d == self.detail,
                })
                .collect(),
            Choose::Steps => {
                let steps = self.steps();
                STEP_CHOICES
                    .into_iter()
                    .map(|c| crate::ui::labels::Entry {
                        label: c.map_or_else(|| "the whole diagram".to_owned(), steps_text),
                        hint: match c {
                            Some(1) => "what it references and what references it",
                            Some(_) => "and the tables linked to those",
                            None => "every table",
                        }
                        .to_owned(),
                        chosen: match c {
                            Some(n) => steps == Some(n),
                            None => self.picks.is_empty(),
                        },
                    })
                    .collect()
            }
        }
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

/// Start of the line older versions wrote into a diagram's Mermaid text
/// (after `erDiagram`) to say what was drawn: `%% tablecli :erd
/// @schema:public orders+`. Only read, to upgrade tabs saved that way
/// (see [`upgrade_saved_text`]); the tab's `view` holds it now.
const HEADER: &str = "%% tablecli :erd";

fn unescape(word: &str) -> String {
    word.replace("%20", " ").replace("%25", "%")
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

/// A tab saved by an older version with the header line in its text: the
/// text without that line, and what it said as a [`SavedView`]. `None`
/// for any other text.
pub(crate) fn upgrade_saved_text(text: &str) -> Option<(String, crate::view::SavedView)> {
    let mut lines = text.split('\n');
    if lines.next().map(str::trim) != Some("erDiagram") {
        return None;
    }
    let second = lines.next()?;
    let (parent, picks) = parse_header(second)?;
    let rest: Vec<&str> = lines.collect();
    let text = if rest.is_empty() {
        "erDiagram".to_owned()
    } else {
        format!("erDiagram\n{}", rest.join("\n"))
    };
    Some((text, crate::view::SavedView::diagram(&parent, &picks)))
}

impl App {
    /// Draws the database or schema around the catalog's selection.
    /// `picks`: only these tables (and those around a `name+`);
    /// empty for all of them.
    pub(crate) fn open_diagram(&mut self, picks: Vec<Pick>) {
        let Some(sel) = self.catalog.selection() else {
            self.status = Some(Outcome::Error(
                "Select a database, schema or table in the catalog first".into(),
            ));
            return;
        };
        if !self.session_draws(sel.session) {
            return;
        }
        // The connection's Diagram row: the whole connection.
        let parent = if crate::catalog_rows::app_row(&sel.path).is_some() {
            Some(ObjectPath::root())
        } else {
            diagram_parent(&sel.path, sel.kind)
        };
        let Some(parent) = parent else {
            self.status = Some(Outcome::Error(
                "Select a database, schema or table in the catalog first".into(),
            ));
            return;
        };
        let session = sel.session;
        self.request_diagram(session, parent, picks, None, None);
    }

    /// Whether the catalog's selection has a diagram: a table, or a
    /// connection, database or schema (or its Diagram row), of an adapter
    /// that draws them. The hint bar offers `a` then.
    pub(crate) fn selection_draws(&self) -> bool {
        let Some(sel) = self.catalog.selection() else {
            return false;
        };
        let drawable = sel.kind.is_none_or(|k| {
            matches!(
                k,
                ObjectKind::Table | ObjectKind::Database | ObjectKind::Schema
            )
        }) || crate::catalog_rows::app_row(&sel.path)
            == Some(crate::catalog_rows::AppRow::Diagram);
        drawable
            && self
                .sessions
                .get(sel.session)
                .is_some_and(|s| draws(s.adapter.info()))
    }

    /// Whether `session`'s adapter draws diagrams; says why not when it
    /// doesn't.
    fn session_draws(&mut self, session: SessionId) -> bool {
        let Some(s) = self.sessions.get(session) else {
            return false;
        };
        let info = s.adapter.info();
        if draws(info) {
            return true;
        }
        self.status = Some(Outcome::Error(format!(
            "{} connections have no tables with keys to draw",
            info.name
        )));
        false
    }

    /// `a` in the catalog, or the menu's Diagram around this table: the
    /// selected table with what is one step away; on a connection,
    /// database or schema, all its tables.
    pub(crate) fn open_diagram_of_selection(&mut self) {
        let Some(sel) = self.catalog.selection() else {
            return self.open_diagram(Vec::new());
        };
        match sel.path.relation() {
            Some(r) if r.kind == ObjectKind::Table => {
                let pick = Pick::new(&r.name, 1);
                self.open_diagram(vec![pick]);
            }
            _ => self.open_diagram(Vec::new()),
        }
    }

    /// The Diagram row under a connection: the tab already showing a
    /// diagram of the whole connection, or a new one.
    pub(crate) fn open_connection_diagram(&mut self, session: SessionId) {
        if !self.session_draws(session) {
            return;
        }
        let shown = self.tabs.iter().position(|t| {
            t.view.diagram().is_some_and(|v| {
                v.session == Some(session) && v.parent.as_ref().is_some_and(ObjectPath::is_root)
            })
        });
        if let Some(ti) = shown {
            self.select_tab(ti);
            self.set_focus(Focus::Results);
            return;
        }
        self.request_diagram(session, ObjectPath::root(), Vec::new(), None, None);
    }

    /// Reads and lays out the diagram in the background; it arrives as
    /// [`Msg::Diagram`], for a new tab or to redraw tab `tab` (by id), at
    /// `detail` when it was saved at one.
    fn request_diagram(
        &mut self,
        id: SessionId,
        parent: ObjectPath,
        picks: Vec<Pick>,
        tab: Option<u64>,
        detail: Option<Detail>,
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
            picks.iter().map(Pick::text).collect::<Vec<_>>().join(" ")
        };
        self.status = Some(Outcome::Info(format!("Reading the tables of {title}…")));
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = tablecli_core::erd::read(conn.as_ref(), dialect, &parent, &picks)
                .await
                .map(|read| {
                    let tables = read.shown.tables.len();
                    let level = detail.unwrap_or_else(|| opening_detail(tables));
                    // Laid out here: about 10 ms for the 300-table maximum.
                    let mut view = DiagramView::new(read.shown, level);
                    view.session = Some(id);
                    view.parent = Some(parent);
                    view.picks = picks;
                    view.all = read.all.map(std::sync::Arc::new);
                    view.start();
                    Box::new(Loaded {
                        view,
                        large: detail.is_none() && level == Detail::Keys,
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

    /// The shown tab has a view to rebuild (saved with it, as after a
    /// restart): rebuild it once its connection is up. Taking it means it's
    /// tried once; a failure shows in the tab's pane. Cheap when there's
    /// nothing to do (called before every frame).
    pub(crate) fn rebuild_view_if_needed(&mut self) {
        let Some(tab) = self.tabs.get(self.tab) else {
            return;
        };
        // Only diagrams rebuild on their own; a browsed table waits for
        // Enter (`browse.rs`).
        let diagram = matches!(
            tab.pending_view,
            Some(crate::view::SavedView::Diagram { .. })
        );
        if !diagram || tab.running.is_some() {
            return;
        }
        let Some(session) = tab.session.or(self.active) else {
            return;
        };
        if self.sessions.get(session).is_none_or(|s| s.conn.is_none()) {
            return; // asked again once connected
        }
        let id = tab.id;
        let Some(saved) = self.tabs[self.tab].pending_view.take() else {
            return;
        };
        match saved.as_diagram() {
            Some((parent, picks)) => {
                let detail = saved.diagram_detail();
                self.request_diagram(session, parent, picks, Some(id), detail);
            }
            None => self.tabs[self.tab].show_message(
                crate::view::Tone::Error,
                "This diagram was saved by a newer tablecli; :erd draws it again",
            ),
        }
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
        let Loaded { mut view, large } = match result {
            Ok(d) => *d,
            Err(e) => {
                let message = format!("Diagram: {e}");
                // Redrawing a tab: its pane says why; the status bar too.
                if let Some(i) = into {
                    self.tabs[i].show_message(crate::view::Tone::Error, message.clone());
                }
                self.status = Some(Outcome::Error(message));
                return;
            }
        };
        if view.tables == 0 {
            let message = format!("No tables in {title}");
            if let Some(i) = into {
                self.tabs[i].show_message(crate::view::Tone::Success, message.clone());
            }
            self.status = Some(Outcome::Info(message));
            return;
        }
        let mermaid = view.mermaid.clone();
        let said = if let Some(note) = view.note.clone() {
            Some(note)
        } else if large {
            let note = format!(
                "{} tables: drawn at keys; d (or a click on Detail) shows the columns",
                view.tables
            );
            view.note = Some(note.clone());
            Some(note)
        } else {
            None
        };
        if let Some(i) = into {
            // Redrawn in place: the text follows the database as it is now.
            let tab = &mut self.tabs[i];
            // Read for a jump (the keys weren't held): where it was before
            // is a step back.
            if let Some(old) = tab.view.diagram() {
                view.back.clone_from(&old.back);
                view.back.push(old.stop());
            }
            if tab.editor.text() != mermaid {
                tab.editor.set_text(&mermaid);
            }
            tab.view = crate::view::View::Diagram(Box::new(view));
            if i == self.tab {
                self.status = Some(Outcome::Info(said.unwrap_or_else(|| {
                    "Diagram redrawn from the database: / finds a table, Enter opens it".into()
                })));
            }
            return;
        }
        let skipped = view.skipped;
        self.active = Some(session);
        self.new_tab(Some(format!("{title} diagram")));
        let tab = &mut self.tabs[self.tab];
        tab.editor.set_text(&mermaid);
        tab.view = crate::view::View::Diagram(Box::new(view));
        self.insert = false;
        self.set_focus(Focus::Results);
        self.status = Some(Outcome::Info(if skipped > 0 {
            format!(
                "Diagram of the first {} tables ({skipped} more left out): / finds a table, Enter opens it",
                tablecli_core::erd::MAX_TABLES,
            )
        } else if let Some(said) = said {
            said
        } else {
            "Diagram: / finds a table, Enter opens it, y copies the Mermaid".to_owned()
        }));
    }

    /// Enter on a diagram (or a double-click on a box): the outlined
    /// table's rows in a new tab, as from the catalog.
    pub(crate) fn open_diagram_table(&mut self) {
        let Some(view) = self.tabs[self.tab].view.diagram() else {
            return;
        };
        let Some(table) = view.found else {
            self.status = Some(Outcome::Info(
                "Outline a table first: / finds one, or click its box".into(),
            ));
            return;
        };
        let Some((path, name)) = view.paths.get(table).cloned() else {
            return;
        };
        if let Some(session) = view.session {
            return self.open_path_in_tab(session, path, name);
        }
        // Drawn from text: a table of that name in a connected catalog.
        match self.catalog_table(&path) {
            Some((session, path, name)) => self.open_path_in_tab(session, path, name),
            None => {
                self.status = Some(Outcome::Info(format!(
                    "No table named {name} in a connected catalog (expand its schema first)"
                )));
            }
        }
    }

    /// Draws tab `i`'s text in its pane when it is a Mermaid ER diagram,
    /// or shows why it can't be read (and on which line). Drawn on run and
    /// when a tab opens, not as you type.
    pub(crate) fn draw_text_diagram(&mut self, i: usize) -> TextDiagram {
        let Some(tab) = self.tabs.get(i) else {
            return TextDiagram::NotOne;
        };
        let text = tab.editor.text();
        if !tablecli_core::erd::is_er_diagram(&text) {
            return TextDiagram::NotOne;
        }
        // Drawn from this very text already (by `:erd`, say): keep it, and
        // how to rebuild it from the database.
        if tab
            .view
            .diagram()
            .is_some_and(|v| v.mermaid.trim_end() == text.trim_end())
        {
            return TextDiagram::Drawn;
        }
        let diagram = match tablecli_core::erd::parse(&text) {
            Ok(d) => d,
            Err(e) => {
                let message = format!("Mermaid {e}");
                self.tabs[i].show_message(crate::view::Tone::Error, message.clone());
                return TextDiagram::Invalid(message);
            }
        };
        if diagram.tables.is_empty() {
            self.tabs[i].show_message(
                crate::view::Tone::Success,
                "No entities in this diagram yet: name {} blocks under erDiagram",
            );
            return TextDiagram::Drawn;
        }
        // About 10 ms for 300 tables. Not from a connection: Enter looks
        // the table up by name. A large one opens at Keys, as from `:erd`.
        let detail = opening_detail(diagram.tables.len());
        let all = std::sync::Arc::new(diagram.clone());
        let mut view = DiagramView::new(diagram, detail);
        view.mermaid = text;
        // Jumps draw from the text's tables.
        view.all = Some(all);
        if detail == Detail::Keys {
            view.note = Some(format!(
                "{} tables: drawn at keys; d (or a click on Detail) shows the columns",
                view.tables
            ));
        }
        self.tabs[i].view = crate::view::View::Diagram(Box::new(view));
        TextDiagram::Drawn
    }

    /// Running a tab whose text is a Mermaid ER diagram draws it instead;
    /// false for any other text.
    pub(crate) fn run_text_diagram(&mut self) -> bool {
        match self.draw_text_diagram(self.tab) {
            TextDiagram::NotOne => return false,
            TextDiagram::Drawn => {
                self.status = Some(Outcome::Info(
                    "Diagram drawn from the text: / finds a table, Enter opens it".into(),
                ));
            }
            TextDiagram::Invalid(message) => {
                self.status = Some(Outcome::Error(format!("Diagram: {message}")));
            }
        }
        true
    }

    /// The table drawn as `name` (path from the text: a schema, if named,
    /// and the table) in a loaded catalog, the tab's connection first.
    fn catalog_table(&self, path: &ObjectPath) -> Option<(SessionId, ObjectPath, String)> {
        let name = path.last()?.name.as_str();
        let schema = path.find(ObjectKind::Schema);
        let preferred = self.tabs[self.tab].session.or(self.active);
        let mut hits: Vec<_> = self
            .catalog
            .searchable()
            .into_iter()
            .filter(|f| {
                f.kind == ObjectKind::Table
                    && f.name.eq_ignore_ascii_case(name)
                    && schema.is_none_or(|s| {
                        f.path
                            .find(ObjectKind::Schema)
                            .is_some_and(|fs| fs.eq_ignore_ascii_case(s))
                    })
                    && self
                        .sessions
                        .get(f.session)
                        .is_some_and(|s| s.conn.is_some())
            })
            .collect();
        hits.sort_by_key(|f| Some(f.session) != preferred);
        hits.into_iter().next().map(|f| (f.session, f.path, f.name))
    }

    /// `y` on a diagram: the Mermaid text to the clipboard.
    pub(crate) fn copy_diagram(&mut self) {
        if let Some(text) = self.tabs[self.tab]
            .view
            .diagram()
            .map(|v| v.mermaid.clone())
        {
            self.copy(&text, "the Mermaid diagram");
        }
    }

    /// The list of a label of the diagram's first row (`d`, a click on
    /// `Detail`), on the current choice.
    pub(crate) fn open_diagram_choose(&mut self, choose: Choose) {
        let Some(view) = self.tabs[self.tab].view.diagram() else {
            return;
        };
        let selected = view
            .entries(choose)
            .iter()
            .position(|e| e.chosen)
            .unwrap_or(0);
        self.push_overlay(Overlay::DiagramChoose { choose, selected });
    }

    /// The list of a diagram's label: `↑↓` select, `Enter` (or a click)
    /// takes one, `Esc` closes.
    pub(crate) fn on_diagram_choose_key(&mut self, key: KeyEvent) {
        let n = match (&self.overlay, self.tabs[self.tab].view.diagram()) {
            (Some(Overlay::DiagramChoose { choose, .. }), Some(view)) => {
                view.entries(*choose).len()
            }
            _ => return self.close_overlay(),
        };
        let Some(Overlay::DiagramChoose { choose, selected }) = &mut self.overlay else {
            return;
        };
        if crate::ui::labels::move_in_list(selected, n, key.code) {
            return;
        }
        let (choose, i) = (*choose, *selected);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_overlay(),
            KeyCode::Enter => self.take_diagram_choice(choose, i),
            _ => {}
        }
    }

    /// A click on entry `i` of a diagram's list.
    pub(crate) fn click_diagram_choose(&mut self, i: usize) {
        if let Some(Overlay::DiagramChoose { selected, .. }) = &mut self.overlay {
            *selected = i;
        }
        self.on_diagram_choose_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    /// Takes entry `i` of `choose`'s list, and closes it.
    fn take_diagram_choice(&mut self, choose: Choose, i: usize) {
        self.close_overlay();
        let Some(view) = self.tabs[self.tab].view.diagram_mut() else {
            return;
        };
        match choose {
            Choose::Detail => {
                if let Some(&detail) = Detail::ALL.get(i) {
                    view.set_detail(detail);
                    self.status = Some(Outcome::Info(format!(
                        "Diagram at {}: {}",
                        detail.name(),
                        detail.about()
                    )));
                }
            }
            Choose::Steps => {
                if let Some(&steps) = STEP_CHOICES.get(i) {
                    self.diagram_change(|v| v.set_steps(steps));
                }
            }
        }
    }

    /// `a`, or a click on a box's `◎`: the diagram around the outlined
    /// table.
    pub(crate) fn diagram_jump(&mut self) {
        let Some(view) = self.tabs[self.tab].view.diagram() else {
            return;
        };
        let Some(table) = view.found else {
            self.status = Some(Outcome::Info(
                "Outline a table first: a click on its box, or / to find it (◎ on a box jumps at once)"
                    .into(),
            ));
            return;
        };
        self.diagram_change(|v| v.jump_around(table));
    }

    /// `b` or `‹ Back` (`f` or `Forward ›` with `forward`).
    pub(crate) fn diagram_back(&mut self, forward: bool) {
        let Some(view) = self.tabs[self.tab].view.diagram_mut() else {
            return;
        };
        match view.back(forward) {
            Ok(()) => self.diagram_drawn(),
            Err(e) => self.status = Some(Outcome::Info(e)),
        }
    }

    /// Changes what the shown diagram draws with `change`: drawn at once
    /// from the keys it holds, or, when it doesn't hold them, read once
    /// into the same tab.
    fn diagram_change(&mut self, change: impl FnOnce(&mut DiagramView) -> Result<Went, String>) {
        let Some(view) = self.tabs[self.tab].view.diagram_mut() else {
            return;
        };
        match change(view) {
            Ok(Went::Drawn) => self.diagram_drawn(),
            Ok(Went::Read(picks)) => {
                let (session, parent, detail) = (view.session, view.parent.clone(), view.detail);
                let id = self.tabs[self.tab].id;
                match (session, parent) {
                    (Some(session), Some(parent)) => {
                        self.request_diagram(session, parent, picks, Some(id), Some(detail));
                    }
                    _ => self.status = Some(Outcome::Error("Nothing to read this from".into())),
                }
            }
            Err(e) => self.status = Some(Outcome::Info(e)),
        }
    }

    /// After a jump, a change of steps, back or forward: the editor holds
    /// the Mermaid of what is drawn (for a diagram read from a database;
    /// text written by hand stays as written), and the status bar says
    /// where the diagram is.
    fn diagram_drawn(&mut self) {
        let tab = &mut self.tabs[self.tab];
        let Some(view) = tab.view.diagram() else {
            return;
        };
        if view.parent.is_some() && tab.editor.text() != view.mermaid {
            let mermaid = view.mermaid.clone();
            tab.editor.set_text(&mermaid);
            // From its start: the cursor left at the end of a shorter text
            // would show its last line alone.
            tab.editor.jump_to(0, 0);
        }
        let Some(view) = self.tabs[self.tab].view.diagram() else {
            return;
        };
        let (prefix, value) = view.around_text();
        let back = if view.back.is_empty() {
            ""
        } else {
            " · b goes back"
        };
        let text = match &view.note {
            Some(note) => format!("{note}{back}"),
            None => format!(
                "{}{value} ({} table{}){back}",
                prefix,
                view.tables,
                if view.tables == 1 { "" } else { "s" }
            ),
        };
        let text: String = text.chars().map(crate::ui::printable).collect();
        self.status = Some(Outcome::Info(text));
    }

    /// `/` on a diagram: pick a table by name to scroll to.
    pub(crate) fn open_diagram_find(&mut self) {
        if self.tabs[self.tab].view.diagram().is_some() {
            self.push_overlay(Overlay::DiagramFind {
                query: String::new(),
                selected: 0,
            });
        }
    }

    pub(crate) fn on_diagram_find_key(&mut self, key: KeyEvent) {
        let hits = match (&self.overlay, self.tabs[self.tab].view.diagram()) {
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
                if let (Some(table), Some(view)) = (pick, self.tabs[self.tab].view.diagram_mut()) {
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
    fn old_header_lines_are_read_to_upgrade() {
        let parent = ObjectPath::root()
            .child(ObjectKind::Database, "my db")
            .child(ObjectKind::Schema, "100%");
        let picks = Pick::parse("orders+ customers");
        let line = "%% tablecli :erd @database:my%20db @schema:100%25 orders+ customers";
        assert_eq!(
            parse_header(&format!("    {line}")),
            Some((parent.clone(), picks.clone()))
        );
        assert_eq!(
            parse_header("%% tablecli :erd"),
            Some((ObjectPath::root(), vec![]))
        );
        assert_eq!(parse_header("%% tablecli :erdx"), None);
        assert_eq!(parse_header("%% tablecli :erd @table:x"), None);
        assert_eq!(parse_header("%% something else"), None);
        // A saved tab's text: the line goes, what it said becomes the view.
        let text = format!("erDiagram\n    {line}\n    orders {{\n    }}");
        let (clean, saved) = upgrade_saved_text(&text).expect("an old diagram tab");
        assert_eq!(clean, "erDiagram\n    orders {\n    }");
        assert_eq!(saved, crate::view::SavedView::diagram(&parent, &picks));
        assert_eq!(saved.as_diagram(), Some((parent, picks)));
        assert_eq!(
            upgrade_saved_text("erDiagram\n    %% tablecli :erd").map(|u| u.0),
            Some("erDiagram".to_owned())
        );
        for other in ["select 1", "erDiagram\n    a {\n    }", "", "erDiagram"] {
            assert_eq!(upgrade_saved_text(other), None, "{other:?}");
        }
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;
    use crate::view::{PaneView, Tone, View};

    fn app() -> App {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        )
    }

    const SHOP: &str = "erDiagram
    customers {
        int id PK
    }
    orders {
        int id PK
        int customer FK
    }
    customers ||--o{ orders : customer";

    fn drawn(app: &App) -> Option<(usize, usize)> {
        app.tabs[app.tab]
            .view
            .diagram()
            .map(|v| (v.tables, v.links))
    }

    fn message(app: &App) -> Option<(Tone, String)> {
        app.tabs[app.tab]
            .view
            .message()
            .map(|m| (m.tone, m.text.clone()))
    }

    #[test]
    fn running_mermaid_text_draws_it_without_a_connection() {
        let mut a = app();
        a.tabs[0].editor.set_text(SHOP);
        a.run_all();
        assert_eq!(drawn(&a), Some((2, 1)), "{:?}", a.status);
        assert!(matches!(&a.status, Some(Outcome::Info(m)) if m.contains("drawn from the text")));
        let view = a.tabs[0].view.diagram().expect("drawn");
        assert_eq!(view.mermaid, SHOP, "y copies the text as written");
        assert_eq!(view.session, None);
        assert_eq!(view.saved(), None, "the text is enough to draw it again");
        // The statement under the cursor runs the same way.
        a.tabs[0].view = View::Grid;
        a.run_selection();
        assert_eq!(drawn(&a), Some((2, 1)));
        // Other text still needs a connection.
        a.tabs[0].editor.set_text("select 1");
        a.run_all();
        assert!(matches!(&a.status, Some(Outcome::Error(m)) if m.contains("Not connected")));
    }

    #[test]
    fn edited_text_is_redrawn_and_an_erd_drawing_of_the_same_text_kept() {
        let mut a = app();
        a.tabs[0].editor.set_text(SHOP);
        a.run_all();
        let more = format!("{SHOP}\n    products {{\n    }}");
        a.tabs[0].editor.set_text(&more);
        a.run_all();
        assert_eq!(drawn(&a), Some((3, 1)));
        // A drawing from `:erd` whose text is unchanged stays as it is,
        // with what it needs to be rebuilt from the database.
        let mut view = crate::ui::diagram::tests::view(2);
        view.parent = Some(ObjectPath::root());
        view.picks = Pick::parse("orders+");
        view.mermaid = format!("{SHOP}\n");
        a.tabs[0].view = View::Diagram(Box::new(view));
        a.tabs[0].editor.set_text(SHOP);
        a.run_all();
        let kept = a.tabs[0].view.diagram().expect("kept");
        assert_eq!(kept.parent, Some(ObjectPath::root()));
        assert_eq!(kept.picks, Pick::parse("orders+"));
    }

    #[test]
    fn invalid_text_shows_why_and_on_which_line() {
        let mut a = app();
        a.tabs[0]
            .editor
            .set_text("erDiagram\n    a {\n        int\n    }");
        a.run_all();
        let (tone, text) = message(&a).expect("a message");
        assert_eq!(tone, Tone::Error);
        assert!(text.starts_with("Mermaid line 3:"), "{text}");
        assert!(matches!(&a.status, Some(Outcome::Error(m)) if m.contains("line 3")));
        // An empty diagram says what to write.
        a.tabs[0].editor.set_text("erDiagram");
        a.run_all();
        let (tone, text) = message(&a).expect("a message");
        assert_eq!(tone, Tone::Success);
        assert!(text.contains("No entities"), "{text}");
        // Fixed, it draws.
        a.tabs[0].editor.set_text(SHOP);
        a.run_all();
        assert_eq!(drawn(&a), Some((2, 1)));
    }

    #[test]
    fn opening_a_mermaid_file_draws_it() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-erd-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let good = dir.join("shop.mmd");
        std::fs::write(&good, format!("{SHOP}\n")).expect("write");
        let bad = dir.join("bad.mmd");
        std::fs::write(&bad, "erDiagram\n  a ->> b : x\n").expect("write");
        let mut a = app();
        a.open_file(&good.display().to_string());
        assert_eq!(drawn(&a), Some((2, 1)));
        assert!(matches!(&a.status, Some(Outcome::Info(m)) if m.contains("drawn below")));
        a.open_file(&bad.display().to_string());
        assert!(drawn(&a).is_none());
        assert!(matches!(&message(&a), Some((Tone::Error, t)) if t.contains("line 2")));
        assert!(matches!(&a.status, Some(Outcome::Error(m)) if m.contains("line 2")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_on_a_table_drawn_from_text_looks_it_up_by_name() {
        let mut a = app();
        a.tabs[0].editor.set_text(SHOP);
        a.run_all();
        a.open_diagram_table();
        assert!(matches!(&a.status, Some(Outcome::Info(m)) if m.contains("Outline a table")));
        a.tabs[0].view.diagram_mut().expect("drawn").center_on(1);
        a.open_diagram_table();
        assert_eq!(a.tabs.len(), 1, "nothing to open it from");
        assert!(
            matches!(&a.status, Some(Outcome::Info(m)) if m.contains("No table named orders")),
            "{:?}",
            a.status
        );
    }

    #[test]
    fn a_300_table_text_draws_quickly() {
        let mut text = String::from("erDiagram\n");
        for i in 0..300 {
            text.push_str(&format!("    t{i} {{\n"));
            for c in 0..20 {
                text.push_str(&format!("        text c{c}\n"));
            }
            text.push_str("        int parent FK\n    }\n");
        }
        for i in 1..300 {
            text.push_str(&format!("    t{} ||--o{{ t{i} : parent\n", i / 2));
        }
        let mut a = app();
        a.tabs[0].editor.set_text(&text);
        let started = std::time::Instant::now();
        a.run_all();
        let took = started.elapsed();
        assert_eq!(drawn(&a), Some((300, 299)));
        // Parse and lay out, in a debug build.
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod db_tests {
    use crate::test_support::settle;

    use crate::app::App;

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
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        app.run(vec![
            "create table customers(id integer primary key, name text)".into(),
            "create table orders(id integer primary key, customer integer not null references customers(id))".into(),
        ]);
        settle(&mut app, &mut rx).await;
        // Select the connection in the catalog, then :erd.
        app.catalog.first();
        app.run_command(":erd");
        settle(&mut app, &mut rx).await;
        // Drawn in the results pane, which has the focus.
        let view = app.tabs[app.tab].view.diagram().expect("a drawing");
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
        let view = app.tabs[app.tab].view.diagram().expect("a drawing");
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
        // Running a query in the tab replaces the drawing (once it starts:
        // the new tab's rows may still be loading on the connection).
        app.select_tab(diagram_tab);
        app.run(vec!["select 1".into()]);
        settle(&mut app, &mut rx).await;
        assert!(app.tabs[app.tab].view.diagram().is_none());

        // `:erd name …` draws only those tables; `name+` adds the tables
        // linked to it; an unknown name says so.
        app.run(vec!["create table products(id integer primary key)".into()]);
        settle(&mut app, &mut rx).await;
        let mut drawn = async |app: &mut App, command: &str| {
            app.catalog.first();
            app.run_command(command);
            settle(app, &mut rx).await;
            let view = app.tabs[app.tab].view.diagram();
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

        // The Mermaid is pure; the tab's view says what was drawn.
        assert!(!text.contains("tablecli"), "{text}");
        let saved = app
            .tabs
            .iter()
            .find(|t| t.name == "customers+ diagram")
            .and_then(|t| t.view.saved())
            .expect("a diagram saves how to rebuild it");
        assert_eq!(
            saved.as_diagram().map(|(_, picks)| picks),
            Some(tablecli_core::erd::Pick::parse("customers+"))
        );

        // Restored after a restart: redrawn from the database once shown,
        // and only once.
        let restore = |app: &mut App, text: &str, saved: crate::view::SavedView| {
            app.new_tab(Some("restored".into()));
            app.tabs[app.tab].editor.set_text(text);
            app.tabs[app.tab].pending_view = Some(saved);
            app.rebuild_view_if_needed();
        };
        restore(&mut app, &text, saved.clone());
        settle(&mut app, &mut rx).await;
        let view = app.tabs[app.tab]
            .view
            .diagram()
            .map(|v| (v.tables, v.links));
        assert_eq!(view, Some((2, 1)), "{:?}", app.status);
        assert_eq!(app.tabs[app.tab].name, "restored", "drawn in place");
        // A table that's gone: an error, the text stays, no retry.
        let gone = crate::view::SavedView::diagram(
            &saved.as_diagram().expect("diagram").0,
            &tablecli_core::erd::Pick::parse("gone"),
        );
        restore(&mut app, &text, gone);
        settle(&mut app, &mut rx).await;
        assert!(app.tabs[app.tab].view.diagram().is_none());
        assert_eq!(app.tabs[app.tab].editor.text(), text);
        // The tab's pane says why, as well as the status bar.
        let message = app.tabs[app.tab]
            .view
            .message()
            .map(|m| (m.tone, m.text.clone()));
        assert!(
            matches!(&message, Some((crate::view::Tone::Error, t)) if t.contains("No table named gone")),
            "{message:?}"
        );
        assert!(
            matches!(&app.status, Some(crate::app::Outcome::Error(e)) if e.contains("No table named gone")),
            "{:?}",
            app.status
        );
        assert!(app.tabs[app.tab].pending_view.is_none(), "tried once");
        app.rebuild_view_if_needed();
        assert!(
            app.tabs[app.tab].view.message().is_some(),
            "not asked again"
        );

        // Drawn from text: Enter opens a table of that name from the
        // connected catalog.
        app.new_tab(None);
        app.tabs[app.tab]
            .editor
            .set_text("erDiagram\n    ORDERS {\n    }\n    customers ||--o{ ORDERS : customer");
        app.run_all();
        let catalog_has_orders = app.catalog.searchable().iter().any(|f| f.name == "orders");
        assert!(catalog_has_orders, "the catalog loaded its tables");
        let view = app.tabs[app.tab].view.diagram_mut().expect("drawn");
        let orders = view.paths.iter().position(|(_, n)| n == "ORDERS");
        view.center_on(orders.expect("drawn"));
        let tabs = app.tabs.len();
        app.open_diagram_table();
        assert_eq!(app.tabs.len(), tabs + 1, "{:?}", app.status);
        assert_eq!(app.tabs[app.tab].name, "orders");
    }
}
