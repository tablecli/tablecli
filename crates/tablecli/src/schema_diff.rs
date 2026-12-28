//! `:diff [left] right`: two schemas compared table by table, on a page of
//! their own (`schema_diff/page.rs`), and the script that turns the left
//! one into the right one put in a new editor tab. Nothing is run.
//!
//! A side is a schema of this connection (`public`) or of another one,
//! saved or open, named before a colon (`staging:public`). A name with
//! spaces, a colon or a quote is written in double quotes, a quote inside
//! doubled: `"my db":public`, `"a ""b""":main`. With one side, the left
//! one is the schema in view: the one the catalog's selection is in, or
//! the connection's only schema. A side may also be a folder of SQL files
//! or one (`./schema/`), applied to an in-memory database of the other
//! side's kind (`schema_diff/files.rs`; SQLite and DuckDB so far).
//!
//! Both sides are read off the UI thread (`tablecli_core::schema_diff`),
//! with a count in the status bar; Esc cancels. Another connection is
//! opened read-only for the reading and closed after, unless it was open
//! already: then its open connection is read.

mod files;
mod headless;
mod page;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tablecli_core::schema_diff::{SchemaDiff, Snapshot, diff, script_in};
use tablecli_core::secrecy::SecretString;
use tablecli_core::{Connection, Dialect, ObjectKind, ObjectPath};

use crate::app::{App, Focus, Msg, Outcome};
use crate::ui::catalog::SessionId;

pub(crate) use headless::{DIFFER, Ended, run as run_headless};
pub(crate) use page::DiffView;

/// One side of `:diff` as typed: a schema, and the connection it is on
/// (`None`: this one); or SQL files (`files.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Side {
    Schema {
        connection: Option<String>,
        schema: String,
    },
    /// A folder of `.sql` files, or one, as typed.
    Files(String),
}

impl Side {
    /// As it would be typed: `schema` or `connection:schema`, quoted where
    /// needed; a path as typed.
    pub(crate) fn label(&self) -> String {
        match self {
            Side::Schema {
                connection: Some(c),
                schema,
            } => format!("{}:{}", quote(c), quote(schema)),
            Side::Schema {
                connection: None,
                schema,
            } => quote(schema),
            Side::Files(path) => quote(path),
        }
    }
}

/// `part` in double quotes when it has a space, a colon or a quote (or is
/// empty).
fn quote(part: &str) -> String {
    if part.is_empty()
        || part
            .chars()
            .any(|c| c.is_whitespace() || c == ':' || c == '"')
    {
        format!("\"{}\"", part.replace('"', "\"\""))
    } else {
        part.to_owned()
    }
}

/// The sides of `:diff`: one (the right; the left is the schema in view)
/// or two.
pub(crate) fn parse_sides(text: &str) -> Result<(Option<Side>, Side), String> {
    const USAGE: &str = "Compare two schemas: :diff public staging:public (or :diff other, \
                         with the schema in view)";
    let mut sides = tokenize(text, true)?.into_iter();
    match (sides.next(), sides.next(), sides.next()) {
        (Some(right), None, None) => Ok((None, side(right)?)),
        (Some(left), Some(right), None) => Ok((Some(side(left)?), side(right)?)),
        _ => Err(USAGE.into()),
    }
}

/// One side given as one command-line argument (`--diff`): spelled as in
/// `:diff`, except that a space is part of the name (the shell has split
/// the arguments already).
pub(crate) fn parse_side_arg(text: &str) -> Result<Side, String> {
    let mut sides = tokenize(text, false)?.into_iter();
    match (sides.next(), sides.next()) {
        (Some(parts), None) => side(parts),
        _ => Err("Name the schema: --diff public".into()),
    }
}

/// A side as cut by [`tokenize`]: its parts, and its whole text (quotes
/// taken off, colons kept) for a path.
type Cut = (Vec<String>, String);

/// `text` cut into sides (at white space, when `spaces` says so), each
/// side into its parts (at a colon outside quotes), quotes taken off.
fn tokenize(text: &str, spaces: bool) -> Result<Vec<Cut>, String> {
    let mut sides: Vec<Cut> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    let mut part = String::new();
    let mut raw = String::new();
    // Whether the current part was started (a quoted part may be empty).
    let mut started = false;
    let mut chars = text.trim().chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') if chars.peek() == Some(&'"') => {
                            chars.next();
                            part.push('"');
                            raw.push('"');
                        }
                        Some('"') => break,
                        Some(c) => {
                            part.push(c);
                            raw.push(c);
                        }
                        None => return Err("A quote is not closed".into()),
                    }
                }
            }
            ':' => {
                parts.push(std::mem::take(&mut part));
                raw.push(':');
                started = true;
            }
            c if spaces && c.is_whitespace() => {
                if started || !part.is_empty() {
                    parts.push(std::mem::take(&mut part));
                    sides.push((std::mem::take(&mut parts), std::mem::take(&mut raw)));
                    started = false;
                }
            }
            c => {
                started = true;
                part.push(c);
                raw.push(c);
            }
        }
    }
    if started || !part.is_empty() {
        parts.push(part);
        sides.push((parts, raw));
    }
    Ok(sides)
}

/// A side from its parts: SQL files (see [`files::is_path`]), a schema,
/// or a connection and a schema.
fn side((parts, raw): Cut) -> Result<Side, String> {
    if files::is_path(&raw, parts.len() > 1) {
        return Ok(Side::Files(raw));
    }
    match <[String; 1]>::try_from(parts) {
        Ok([schema]) if !schema.is_empty() => Ok(Side::Schema {
            connection: None,
            schema,
        }),
        Ok(_) => Err("Name the schema: :diff public".into()),
        Err(parts) => match <[String; 2]>::try_from(parts) {
            Ok([connection, schema]) if !connection.is_empty() && !schema.is_empty() => {
                Ok(Side::Schema {
                    connection: Some(connection),
                    schema,
                })
            }
            Ok([_, schema]) if schema.is_empty() => {
                Err("Name the schema after the colon: staging:public".into())
            }
            Ok(_) => Err("Name the connection before the colon: staging:public".into()),
            Err(_) => Err(
                "One colon between a connection and its schema; quote a name with a \
                 colon in it: \"a:b\":public"
                    .into(),
            ),
        },
    }
}

/// Where a side's tables are, as far as the UI thread knows.
#[derive(Debug, Clone)]
enum At {
    /// The catalog's path of the schema in view.
    Path(ObjectPath),
    /// A schema named by the user, looked up when read.
    Named(String),
    /// The connection's only schema.
    Only,
    /// The only schema of the in-memory database SQL files were applied
    /// to: read as [`At::Only`], named by the files' path.
    Scratch,
}

/// How a side's connection is had.
enum Source {
    /// Open already: read, and left open.
    Open(Arc<dyn Connection>),
    /// Opened read-only for the reading, and closed after.
    Connect(Box<Connect>),
    /// SQL files applied to a new in-memory database of `adapter`'s
    /// (`files.rs`), thrown away after.
    Files {
        adapter: &'static dyn tablecli_core::Adapter,
        path: std::path::PathBuf,
    },
}

struct Connect {
    name: String,
    adapter: &'static dyn tablecli_core::Adapter,
    values: tablecli_core::OptionValues,
    secrets: BTreeMap<String, SecretString>,
    profile_id: Option<String>,
    password_command: Option<String>,
    store: Arc<dyn tablecli_store::SecretStore>,
    /// A refused password is the user's to type: no command gives it.
    typed_password: bool,
}

/// A side ready to be read (its connection comes with it, as a
/// [`Source`]).
struct Planned {
    label: String,
    dialect: Dialect,
    at: At,
}

/// What a finished `:diff` read: the diff and how to show it.
#[derive(Debug, Clone)]
pub(crate) struct Loaded {
    pub(crate) diff: SchemaDiff,
    pub(crate) left_label: String,
    pub(crate) right_label: String,
    pub(crate) left_dialect: Dialect,
    pub(crate) right_dialect: Dialect,
    /// Tables left out because a side couldn't read them: `(table, why)`.
    pub(crate) problems: Vec<(String, String)>,
    /// The database the left schema is in, where databases hold schemas
    /// (DuckDB) and it isn't the connection's current one: the script
    /// names it ([`tablecli_core::schema_diff::script_database`]).
    pub(crate) left_database: Option<String>,
    /// Tables on each side, as read.
    pub(crate) left_tables: usize,
    pub(crate) right_tables: usize,
}

/// A `:diff` being read: Esc sets `cancel`.
#[derive(Debug)]
pub(crate) struct DiffJob {
    pub(crate) id: u64,
    cancel: Arc<AtomicBool>,
}

/// `fut`, unless `cancel` is set first (looked at every 50 ms): `None`.
async fn or_cancel<T>(cancel: &AtomicBool, fut: impl std::future::Future<Output = T>) -> Option<T> {
    tokio::select! {
        v = fut => Some(v),
        () = async {
            while !cancel.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        } => None,
    }
}

const CANCELLED: &str = "cancelled";

/// A side's connection: the open one, or one opened read-only now (then
/// `true`: close it after).
async fn connection(source: Source) -> Result<(Arc<dyn Connection>, bool), String> {
    let c = match source {
        Source::Open(conn) => return Ok((conn, false)),
        Source::Files { adapter, path } => {
            return files::apply(adapter, &path).await.map(|conn| (conn, true));
        }
        Source::Connect(c) => *c,
    };
    let opened = crate::connections::open_connection(
        c.adapter,
        c.values,
        c.secrets,
        c.profile_id,
        c.password_command,
        c.store,
    )
    .await;
    match opened {
        Ok((conn, _again)) => Ok((conn, true)),
        Err(e) if c.typed_password && crate::connections::wants_password(&e) => Err(format!(
            "{} needs a password: open it once in the catalog and type it (or save it in \
             the keychain), then :diff again",
            c.name
        )),
        Err(e) => Err(format!("cannot connect to {}: {e}", c.name)),
    }
}

/// A side as read: its tables, and the database its schema is in where a
/// database holds schemas (DuckDB) and it isn't the current one, for the
/// script to name.
type SideRead = (tablecli_core::schema_diff::SnapshotRead, Option<String>);

/// Reads a side: finds its schema, then its tables, reporting progress.
async fn read_side(
    conn: &dyn Connection,
    side: &Planned,
    cancel: &AtomicBool,
    report: &(dyn Fn(String) + Send + Sync),
) -> Result<SideRead, String> {
    use tablecli_core::schema_diff::{find_schema, only_schema, read_snapshot, script_database};
    report(format!("Reading {}…", side.label));
    let at = match &side.at {
        At::Path(p) => p.clone(),
        At::Named(name) => find_schema(conn, side.dialect, name)
            .await
            .map_err(|e| e.to_string())?,
        At::Only | At::Scratch => only_schema(conn).await.map_err(|e| e.to_string())?,
    };
    let database = script_database(conn, side.dialect, &at).await;
    let label = &side.label;
    read_snapshot(conn, side.dialect, &at, cancel, |done, total| {
        report(format!(
            "Reading {label}: {done} of {total} table{} (Esc cancels)",
            if total == 1 { "" } else { "s" }
        ));
    })
    .await
    .map(|read| (read, database))
    .map_err(|e| match e {
        tablecli_core::Error::Cancelled => CANCELLED.to_owned(),
        e => e.to_string(),
    })
}

/// Both sides read and compared; the connections opened for it closed,
/// whatever happened.
async fn run(
    sides: [(Planned, Source); 2],
    cancel: Arc<AtomicBool>,
    report: Arc<dyn Fn(String) + Send + Sync>,
) -> Result<Box<Loaded>, String> {
    let mut opened: Vec<Arc<dyn Connection>> = Vec::new();
    let mut plans = Vec::with_capacity(2);
    let mut conns = Vec::with_capacity(2);
    let mut failed = None;
    for (plan, source) in sides {
        match &source {
            Source::Connect(c) => report(format!("Connecting to {} (read-only)…", c.name)),
            Source::Files { .. } => report(format!("Applying {} in memory…", plan.label)),
            Source::Open(_) => {}
        }
        match or_cancel(&cancel, connection(source)).await {
            None => {
                failed = Some(CANCELLED.to_owned());
                break;
            }
            Some(Err(e)) => {
                failed = Some(e);
                break;
            }
            Some(Ok((conn, close))) => {
                if close {
                    opened.push(conn.clone());
                }
                conns.push(conn);
                plans.push(plan);
            }
        }
    }
    let result = match failed {
        Some(e) => Err(e),
        None => {
            let mut reads = Vec::with_capacity(2);
            let mut err = None;
            for (conn, plan) in conns.iter().zip(&plans) {
                match or_cancel(
                    &cancel,
                    read_side(conn.as_ref(), plan, &cancel, report.as_ref()),
                )
                .await
                {
                    None => err = Some(CANCELLED.to_owned()),
                    Some(Err(e)) => err = Some(format!("{}: {e}", plan.label)),
                    Some(Ok(r)) => reads.push(r),
                }
                if err.is_some() {
                    break;
                }
            }
            match (err, <[_; 2]>::try_from(reads), <[_; 2]>::try_from(plans)) {
                (Some(e), _, _) => Err(e),
                (None, Ok([l, r]), Ok([lp, rp])) => Ok(Box::new(compare(l, r, lp, rp))),
                // Two sides read when nothing failed.
                _ => Err("a side was not read".into()),
            }
        }
    };
    for conn in opened {
        let _ = conn.close().await;
    }
    result
}

/// The two reads compared, leaving out the tables a side couldn't read
/// (else they would look added or removed).
fn compare(left: SideRead, right: SideRead, lp: Planned, rp: Planned) -> Loaded {
    let ((left, left_database), (right, _)) = (left, right);
    let mut problems: Vec<(String, String)> = Vec::new();
    for (plan, read) in [(&lp, &left), (&rp, &right)] {
        for (table, why) in &read.problems {
            problems.push((table.clone(), format!("{}: {why}", plan.label)));
        }
    }
    let skip = |s: &Snapshot| Snapshot {
        schema: s.schema.clone(),
        tables: s
            .tables
            .iter()
            .filter(|(n, _)| !problems.iter().any(|(p, _)| p == n))
            .cloned()
            .collect(),
    };
    let (l, r) = (skip(&left.snapshot), skip(&right.snapshot));
    // A side found as the connection's only schema is named by it.
    let left_label = match lp.at {
        At::Only => quote(&left.snapshot.schema),
        _ => lp.label,
    };
    Loaded {
        diff: diff(&l, &r),
        left_label,
        right_label: rp.label,
        left_dialect: lp.dialect,
        right_dialect: rp.dialect,
        left_database,
        left_tables: l.tables.len(),
        right_tables: r.tables.len(),
        problems,
    }
}

/// A side planned: what to read, and how its connection is had.
type Plan = (Planned, Source);

/// The sides planned, SQL files (a side left `None`) applied in the
/// dialect of the other side, or in `fallback` (that of the connection
/// in view) when both are files.
fn plan_files(
    sides: [(Option<Plan>, Option<&Side>); 2],
    fallback: Dialect,
) -> Result<[(Planned, Source); 2], String> {
    let dialect = sides
        .iter()
        .find_map(|(p, _)| p.as_ref().map(|(p, _)| p.dialect))
        .unwrap_or(fallback);
    let [left, right] = sides.map(|(plan, side)| match (plan, side) {
        (Some(plan), _) => Ok(plan),
        (None, Some(Side::Files(typed))) => {
            let adapter = files::scratch_adapter(dialect)?;
            Ok((
                Planned {
                    label: quote(typed),
                    dialect: adapter.info().dialect,
                    at: At::Scratch,
                },
                Source::Files {
                    adapter,
                    path: files::resolve(typed),
                },
            ))
        }
        // A side is planned or is files.
        (None, _) => Err("a side was not planned".to_owned()),
    });
    Ok([left?, right?])
}

impl App {
    /// `:diff [left] right`.
    pub(crate) fn open_schema_diff(&mut self, left: Option<Side>, right: Side) {
        if self.schema_diff_job.is_some() {
            self.status = Some(Outcome::Error(
                "A schema diff is being read (Esc cancels it)".into(),
            ));
            return;
        }
        let selection = self
            .catalog
            .selection()
            .filter(|s| self.sessions.get(s.session).is_some_and(|x| !x.removed));
        let Some(here) = selection.as_ref().map(|s| s.session).or(self.active) else {
            self.status = Some(Outcome::Error(
                "Not connected: open a connection, then :diff".into(),
            ));
            return;
        };
        let planned = (|| {
            let left_plan = match &left {
                Some(Side::Files(_)) => None,
                Some(side) => Some(self.plan_side(here, side)?),
                None => Some(self.plan_in_view(here, selection.as_ref())?),
            };
            let right_plan = match &right {
                Side::Files(_) => None,
                side => Some(self.plan_side(here, side)?),
            };
            let (_, here_dialect, _) = self.open_side(here)?;
            plan_files(
                [(left_plan, left.as_ref()), (right_plan, Some(&right))],
                here_dialect,
            )
        })();
        let sides = match planned {
            Ok(s) => s,
            Err(e) => {
                self.status = Some(Outcome::Error(e));
                return;
            }
        };
        let names = format!("{} and {}", sides[0].0.label, sides[1].0.label);
        self.schema_diff_next += 1;
        let id = self.schema_diff_next;
        let cancel = Arc::new(AtomicBool::new(false));
        self.schema_diff_job = Some(DiffJob {
            id,
            cancel: cancel.clone(),
        });
        self.status = Some(Outcome::Info(format!("Comparing {names}… (Esc cancels)")));
        let tx = self.tx.clone();
        let progress = self.tx.clone();
        let report: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |text| {
            let _ = progress.send(Msg::SchemaDiffProgress { job: id, text });
        });
        tokio::spawn(async move {
            let result = run(sides, cancel, report).await;
            let _ = tx.send(Msg::SchemaDiff {
                job: id,
                session: here,
                result,
            });
        });
    }

    /// The schema in view on session `here`: the one the catalog's
    /// selection is in (or the database, where a database holds the
    /// tables); else the connection's only one.
    fn plan_in_view(
        &self,
        here: SessionId,
        selection: Option<&crate::ui::catalog::Selection>,
    ) -> Result<(Planned, Source), String> {
        let (conn, dialect, label) = self.open_side(here)?;
        let at = selection
            .filter(|s| s.session == here && crate::catalog_rows::app_row(&s.path).is_none())
            .and_then(|s| {
                let segments = s.path.segments();
                let end = segments
                    .iter()
                    .rposition(|g| g.kind == ObjectKind::Schema)
                    .or_else(|| {
                        segments
                            .iter()
                            .rposition(|g| g.kind == ObjectKind::Database)
                    })?;
                let mut path = ObjectPath::root();
                for g in &segments[..=end] {
                    path = path.child(g.kind, &g.name);
                }
                Some(path)
            });
        let (at, shown) = match at {
            Some(path) => {
                let shown = path
                    .segments()
                    .iter()
                    .map(|g| quote(&g.name))
                    .collect::<Vec<_>>()
                    .join(".");
                (At::Path(path), shown)
            }
            None => (At::Only, label),
        };
        Ok((
            Planned {
                label: shown,
                dialect,
                at,
            },
            Source::Open(conn),
        ))
    }

    /// Session `id`'s open connection, its dialect and its label.
    fn open_side(&self, id: SessionId) -> Result<(Arc<dyn Connection>, Dialect, String), String> {
        let s = self
            .sessions
            .get(id)
            .ok_or_else(|| "Not connected".to_owned())?;
        let conn = s
            .conn
            .clone()
            .ok_or_else(|| format!("Not connected to {}: open it, then :diff", s.label))?;
        Ok((conn, s.adapter.info().dialect, s.label.clone()))
    }

    /// A side as typed: a schema of `here`, or of a connection named by
    /// its label (exactly, else ignoring case when only one matches).
    fn plan_side(&self, here: SessionId, side: &Side) -> Result<(Planned, Source), String> {
        let Side::Schema { connection, schema } = side else {
            return Err("SQL files are read with the other side".into());
        };
        let at = At::Named(schema.clone());
        let Some(name) = connection else {
            let (conn, dialect, _) = self.open_side(here)?;
            return Ok((
                Planned {
                    label: side.label(),
                    dialect,
                    at,
                },
                Source::Open(conn),
            ));
        };
        let live = |s: &&crate::app::Session| !s.removed;
        let id = self
            .sessions
            .iter()
            .position(|s| live(&s) && s.label == *name)
            .or_else(|| {
                let folded: Vec<usize> = (0..self.sessions.len())
                    .filter(|&i| {
                        live(&&self.sessions[i]) && self.sessions[i].label.eq_ignore_ascii_case(name)
                    })
                    .collect();
                (folded.len() == 1).then(|| folded[0])
            })
            .ok_or_else(|| {
                format!(
                    "No connection named {name}: a saved connection's name, as the catalog shows it (quote one with spaces or a colon: \"my db\":public)"
                )
            })?;
        let s = &self.sessions[id];
        let dialect = s.adapter.info().dialect;
        let label = side.label();
        if let Some(conn) = s.conn.clone() {
            return Ok((Planned { label, dialect, at }, Source::Open(conn)));
        }
        if self.untrusted(id) {
            return Err(format!(
                "{} is a connection of a project not trusted yet: open it once to trust the \
                 project, then :diff again",
                s.label
            ));
        }
        let mut values = s.values.clone();
        // Read-only, whatever the connection says: the diff only reads.
        values.insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        let connect = Connect {
            name: s.label.clone(),
            adapter: s.adapter,
            values,
            secrets: crate::connections::clone_secrets(&s.adhoc_secrets),
            profile_id: s.profile_id.clone().or_else(|| s.secrets_of.clone()),
            password_command: s.password_command.clone(),
            store: self.secrets.clone(),
            typed_password: s.password_command.is_none()
                && !crate::connections::secret_keys(s.adapter).is_empty(),
        };
        Ok((
            Planned { label, dialect, at },
            Source::Connect(Box::new(connect)),
        ))
    }

    /// A step of a `:diff` read, for the status bar.
    pub(crate) fn on_schema_diff_progress(&mut self, job: u64, text: String) {
        if self.schema_diff_job.as_ref().is_some_and(|j| j.id == job) {
            self.status = Some(Outcome::Info(text));
        }
    }

    /// A `:diff` read: its page in a new tab, or why not.
    pub(crate) fn on_schema_diff(
        &mut self,
        job: u64,
        session: SessionId,
        result: Result<Box<Loaded>, String>,
    ) {
        if self.schema_diff_job.as_ref().is_none_or(|j| j.id != job) {
            return;
        }
        self.schema_diff_job = None;
        let loaded = match result {
            Ok(l) => *l,
            Err(e) if e == CANCELLED => {
                self.status = Some(Outcome::Info("Schema diff cancelled".into()));
                return;
            }
            Err(e) => {
                self.status = Some(Outcome::Error(format!("Schema diff: {e}")));
                return;
            }
        };
        let summary = page::summary(&loaded);
        let name = format!("diff {}", loaded.right_label);
        self.new_tab(Some(name));
        let tab = &mut self.tabs[self.tab];
        if self.sessions.get(session).is_some() {
            tab.session = Some(session);
        }
        // What the tab keeps after a restart (the page isn't saved): how
        // to read it again.
        tab.editor.set_text(&format!(
            "-- Schema diff of {l} and {r}: run :diff {l} {r} to read it again\n",
            l = loaded.left_label,
            r = loaded.right_label
        ));
        tab.view = crate::view::View::SchemaDiff(Box::new(DiffView::new(loaded, session)));
        self.insert = false;
        self.set_focus(Focus::Results);
        self.status = Some(Outcome::Info(summary));
    }

    /// Esc while a `:diff` is read: it stops. Returns whether one was.
    pub(crate) fn cancel_schema_diff(&mut self) -> bool {
        match &self.schema_diff_job {
            Some(job) => {
                job.cancel.store(true, Ordering::Relaxed);
                self.status = Some(Outcome::Info("Stopping the schema diff…".into()));
                true
            }
            None => false,
        }
    }

    /// The diff shown, if this tab shows one.
    fn shown_diff(&mut self) -> Option<&mut DiffView> {
        match &mut self.tabs[self.tab].view {
            crate::view::View::SchemaDiff(v) => Some(v),
            _ => None,
        }
    }

    /// The page's own actions from the `?` menu or the palette.
    pub(crate) fn schema_diff_action(&mut self, action: crate::actions::Action) {
        use crate::actions::Action;
        if action == Action::SchemaDiffScript {
            return self.schema_diff_script();
        }
        let Some(view) = self.shown_diff() else {
            self.status = Some(Outcome::Error(
                "No schema diff in this tab: :diff compares two schemas".into(),
            ));
            return;
        };
        match action {
            Action::SchemaDiffUnchanged => view.toggle_unchanged(),
            Action::SchemaDiffFilter => view.start_filter(),
            Action::SchemaDiffSide => view.switch_side(),
            _ => {}
        }
        self.set_focus(Focus::Results);
    }

    /// `s` on the page: the script in a new editor tab, for the left
    /// side's connection. Nothing runs it.
    pub(crate) fn schema_diff_script(&mut self) {
        let Some(view) = self.shown_diff() else {
            self.status = Some(Outcome::Error(
                "No schema diff in this tab: :diff compares two schemas".into(),
            ));
            return;
        };
        let loaded = &view.loaded;
        let session = view.session;
        if loaded.left_dialect != loaded.right_dialect {
            self.status = Some(Outcome::Error(format!(
                "No script: the sides are different databases ({} and {}); the page lists \
                 the differences",
                dialect_name(loaded.left_dialect),
                dialect_name(loaded.right_dialect)
            )));
            return;
        }
        let written = match script_in(
            &loaded.diff,
            loaded.left_dialect,
            loaded.left_database.as_deref(),
        ) {
            Ok(s) => s,
            Err(e) => {
                let mut why = e.to_string();
                if let Some(first) = why.get(..1) {
                    why = first.to_uppercase() + &why[1..];
                }
                self.status = Some(Outcome::Error(why));
                return;
            }
        };
        let text = written.render();
        let c = written.counts();
        let name = format!("script {}", loaded.right_label);
        self.new_tab(Some(name));
        let tab = &mut self.tabs[self.tab];
        if self.sessions.get(session).is_some() {
            tab.session = Some(session);
        }
        tab.editor.set_text(&text);
        self.insert = false;
        self.set_focus(Focus::Editor);
        self.status = Some(Outcome::Info(format!(
            "Script: {} to run, {} commented out (they lose data), {} to do by hand. \
             Nothing has run",
            c.run, c.commented, c.cannot
        )));
    }
}

fn dialect_name(d: Dialect) -> &'static str {
    match d {
        Dialect::Ansi => "ODBC",
        Dialect::Postgres => "Postgres",
        Dialect::MySql => "MySQL",
        Dialect::Sqlite => "SQLite",
        Dialect::DuckDb => "DuckDB",
        Dialect::SqlServer => "SQL Server",
        Dialect::ClickHouse => "ClickHouse",
        Dialect::MongoDb => "MongoDB",
    }
}
