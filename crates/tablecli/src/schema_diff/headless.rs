//! `tablecli TARGET --diff [LEFT] RIGHT`: a schema diff without the
//! interface, for scripts and CI. The script the page's `s` writes goes to
//! standard output, a summary of what differs to standard error, and the
//! exit status says whether the sides differ ([`DIFFER`]).
//!
//! A side is spelled as in `:diff`: a schema of the target (`main`), of
//! a saved connection named before a colon (`staging:public`), or SQL
//! files (`./schema/`, `files.rs`). With one side, the left one is the
//! target's only schema. Every connection is opened read-only: a diff
//! only reads.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tablecli_core::schema_diff::{Status, script_in};
use tablecli_core::{Connection, Dialect};

use super::{At, Connect, Loaded, Planned, Side, Source, dialect_name};
use crate::headless::{Stopped, Target};

/// The exit status when the sides differ. Not 1, which every other error
/// of tablecli exits with, nor 2, which a mistyped command line exits with
/// (clap): a script can tell "they differ" from "it failed".
pub(crate) const DIFFER: u8 = 3;

/// How a diff that ran ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The sides are alike.
    Same,
    /// They differ.
    Differ,
    /// A table could not be read on a side: the comparison is incomplete
    /// (an error, however the rest compared).
    Incomplete,
}

/// The target's connection, opened read-only.
async fn open_target(target: Target) -> Result<Arc<dyn Connection>, String> {
    let mut values = target.values;
    values.insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
    let store: Arc<dyn tablecli_store::SecretStore> =
        Arc::from(tablecli_store::default_secret_store());
    crate::connections::open_connection(
        target.adapter,
        values,
        target.secrets,
        target.profile_id,
        target.password_command,
        store,
    )
    .await
    .map(|(conn, _)| conn)
    .map_err(|e| e.to_string())
}

/// The saved connection `name`: exactly, else ignoring case when only one
/// matches.
fn find_profile<'a>(
    name: &str,
    profiles: &'a [tablecli_store::Profile],
) -> Result<&'a tablecli_store::Profile, String> {
    profiles
        .iter()
        .find(|p| p.name == name)
        .or_else(|| {
            let mut folded = profiles
                .iter()
                .filter(|p| p.name.eq_ignore_ascii_case(name));
            match (folded.next(), folded.next()) {
                (Some(p), None) => Some(p),
                _ => None,
            }
        })
        .ok_or_else(|| {
            format!(
                "no saved connection named {name} (quote a name with spaces or a colon: \
                 '\"my db\":public'; `tablecli --connections` lists them)"
            )
        })
}

/// The adapter of a saved connection.
fn adapter_of(
    profile: &tablecli_store::Profile,
) -> Result<&'static dyn tablecli_core::Adapter, String> {
    crate::registry::by_id(&profile.adapter).ok_or_else(|| {
        format!(
            "\"{}\" needs the `{}` adapter, which isn't available",
            profile.name, profile.adapter
        )
    })
}

/// A side as typed: a schema of the target (`conn`), or of a saved
/// connection. SQL files are planned with the other side ([`plan_files`]).
fn plan(
    side: &Side,
    conn: &Arc<dyn Connection>,
    dialect: Dialect,
    profiles: &[tablecli_store::Profile],
) -> Result<Option<(Planned, Source)>, String> {
    let Side::Schema { connection, schema } = side else {
        return Ok(None);
    };
    let at = At::Named(schema.clone());
    let label = side.label();
    let Some(name) = connection else {
        return Ok(Some((
            Planned { label, dialect, at },
            Source::Open(conn.clone()),
        )));
    };
    let profile = find_profile(name, profiles)?;
    let adapter = adapter_of(profile)?;
    let mut values = profile.options.clone();
    // Read-only, whatever the connection says: the diff only reads.
    values.insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
    let connect = Connect {
        name: profile.name.clone(),
        adapter,
        values,
        secrets: Default::default(),
        profile_id: Some(profile.id.clone()),
        password_command: profile.password_command.clone(),
        store: Arc::from(tablecli_store::default_secret_store()),
        // Nobody types here: a refused password is an error as it comes.
        typed_password: false,
    };
    Ok(Some((
        Planned {
            label,
            dialect: adapter.info().dialect,
            at,
        },
        Source::Connect(Box::new(connect)),
    )))
}

/// Before connecting: whether SQL files can be a side here (they are
/// applied in the other side's dialect), so that a side they can't be
/// fails at once.
fn check_files(
    sides: [Option<&Side>; 2],
    target: Dialect,
    profiles: &[tablecli_store::Profile],
) -> Result<(), String> {
    if !sides.iter().flatten().any(|s| matches!(s, Side::Files(_))) {
        return Ok(());
    }
    let mut dialect = target;
    for side in sides {
        match side {
            None
            | Some(Side::Schema {
                connection: None, ..
            }) => break,
            Some(Side::Schema {
                connection: Some(name),
                ..
            }) => {
                dialect = adapter_of(find_profile(name, profiles)?)?.info().dialect;
                break;
            }
            Some(Side::Files(_)) => {}
        }
    }
    super::files::scratch_adapter(dialect).map(|_| ())
}

/// Reads both sides, writes the script to `out` and the summary to `err`.
/// A signal from `signals` stops the reading.
pub(crate) async fn run(
    target: Target,
    left: Option<Side>,
    right: Side,
    profiles: &[tablecli_store::Profile],
    out: &mut dyn Write,
    err: &mut dyn Write,
    signals: &mut crate::signals::Signals,
) -> Result<Ended, Stopped> {
    let dialect = target.adapter.info().dialect;
    let shown = target.adapter.describe(&target.values);
    check_files([left.as_ref(), Some(&right)], dialect, profiles)?;
    let conn = tokio::select! {
        conn = open_target(target) => conn?,
        signal = signals.recv() => return Err(Stopped::Signal(signal)),
    };
    let planned = (|| {
        let left_plan = match &left {
            Some(side) => plan(side, &conn, dialect, profiles)?,
            None => Some((
                Planned {
                    label: shown,
                    dialect,
                    at: At::Only,
                },
                Source::Open(conn.clone()),
            )),
        };
        let right_plan = plan(&right, &conn, dialect, profiles)?;
        super::plan_files(
            [(left_plan, left.as_ref()), (right_plan, Some(&right))],
            dialect,
        )
    })();
    let result = match planned {
        Err(e) => Err(Stopped::Error(e)),
        Ok(sides) => {
            let cancel = Arc::new(AtomicBool::new(false));
            let report: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| {});
            let reading = super::run(sides, cancel.clone(), report);
            tokio::pin!(reading);
            tokio::select! {
                r = &mut reading => r.map_err(Stopped::Error),
                signal = signals.recv() => {
                    // Stopped between two steps, the connections it opened
                    // closed.
                    cancel.store(true, Ordering::Relaxed);
                    let _ = reading.await;
                    Err(Stopped::Signal(signal))
                }
            }
        }
    };
    let _ = conn.close().await;
    let loaded = *result?;
    write_out(&loaded, out, err).map_err(|e| Stopped::Error(e.to_string()))
}

/// The script on `out`, the summary on `err`.
fn write_out(l: &Loaded, out: &mut dyn Write, err: &mut dyn Write) -> std::io::Result<Ended> {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    if l.left_dialect != l.right_dialect {
        writeln!(
            err,
            "tablecli: no script: the sides are different databases ({} and {})",
            dialect_name(l.left_dialect),
            dialect_name(l.right_dialect)
        )?;
    } else {
        match script_in(&l.diff, l.left_dialect, l.left_database.as_deref()) {
            Ok(script) => {
                out.write_all(script.render().as_bytes())?;
                out.flush()?;
                if !script.is_empty() {
                    let c = script.counts();
                    writeln!(
                        err,
                        "Script: {} to run, {} commented out (they lose data), {} to do by \
                         hand. Nothing has run",
                        c.run, c.commented, c.cannot
                    )?;
                }
            }
            Err(e) => writeln!(err, "tablecli: no script: {e}")?,
        }
    }
    if l.diff.is_empty() {
        writeln!(
            err,
            "{} and {} are alike: {} table{}, no differences",
            l.left_label,
            l.right_label,
            l.left_tables,
            plural(l.left_tables)
        )?;
    } else {
        let c = l.diff.counts();
        writeln!(
            err,
            "{} → {}: {} added, {} removed, {} changed, {} alike",
            l.left_label,
            l.right_label,
            c.added,
            c.removed,
            c.changed,
            l.diff.unchanged.len()
        )?;
        for t in &l.diff.tables {
            let (mark, counts) = match t.status() {
                Status::Added => ('+', String::new()),
                Status::Removed => ('-', String::new()),
                Status::Changed => {
                    let c = t.counts();
                    let text = [(c.added, '+'), (c.removed, '-'), (c.changed, '~')]
                        .iter()
                        .filter(|(n, _)| *n > 0)
                        .map(|(n, m)| format!("{m}{n}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    ('~', format!("  {text}"))
                }
            };
            writeln!(err, "  {mark} {}{counts}", super::page::clean(&t.name))?;
        }
    }
    for (table, why) in &l.problems {
        writeln!(
            err,
            "tablecli: {} left out, unreadable: {why}",
            super::page::clean(table)
        )?;
    }
    if !l.problems.is_empty() {
        let n = l.problems.len();
        writeln!(
            err,
            "tablecli: the comparison is incomplete: {n} table{} could not be read",
            plural(n)
        )?;
        return Ok(Ended::Incomplete);
    }
    Ok(if l.diff.is_empty() {
        Ended::Same
    } else {
        Ended::Differ
    })
}
