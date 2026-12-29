//! tablecli — a fast, portable terminal UI for browsing databases.

mod actions;
mod app;
mod browse;
mod catalog_cache;
mod catalog_menu;
mod catalog_rows;
mod chart;
mod columns;
mod commands;
mod compare;
mod connections;
mod crash;
mod dashboard;
mod demo;
mod docker;
mod edit;
#[cfg(test)]
mod edit_tests;
mod erd;
mod explain;
mod export;
mod files;
mod fuzzy;
mod headless;
mod import;
#[cfg(all(test, any(feature = "sqlite", feature = "postgres")))]
mod jump_tests;
mod keymap;
mod keys;
mod logging;
mod maintenance;
mod messages;
#[cfg(test)]
mod mongodb_tests;
mod mutation;
mod program_status;
mod project;
mod protect;
mod references;
mod registry;
mod saved;
mod saved_list;
mod schema_diff;
mod search;
mod shell;
mod signals;
mod structure;
mod tabs;
mod terminal;
#[cfg(test)]
mod test_support;
#[cfg(all(test, any(feature = "postgres", feature = "mysql")))]
mod testdb;
mod themes;
mod transactions;
mod transport;
mod tunnel;
mod ui;
mod view;
mod vim;

use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use clap::{CommandFactory, FromArgMatches, Parser};
use crossterm::event::{Event, EventStream};
use futures_util::StreamExt;
use tokio::sync::mpsc;

use std::sync::Arc;

use crate::app::App;
use crate::connections::StartTarget;

/// Fast, portable terminal UI for browsing databases.
#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
#[command(group = clap::ArgGroup::new("headless_input").args(["execute", "file", "diff"]))]
struct Cli {
    /// What to open: a saved connection name, a file path (e.g. `app.db`) or
    /// a URL (e.g. `postgres://user@host/db`).
    target: Option<String>,

    /// Maximum rows fetched per result set (0 = unlimited). Default: 10000
    /// (with -e/-f: none for csv, tsv, json and jsonl).
    #[arg(long, value_name = "ROWS")]
    limit: Option<u64>,

    /// Run statements without the TUI and print the results (`-` reads
    /// stdin): SQL, or MongoDB's shell syntax on a MongoDB connection.
    /// Needs a target. Statements piped in (`echo "select 1" | tablecli
    /// db`, `tablecli db < run.sql`) run the same way, without -e or -f.
    #[arg(short = 'e', long, value_name = "STATEMENTS", conflicts_with = "file")]
    execute: Option<String>,

    /// Run a file of statements without the TUI and print the results
    /// (`-` reads stdin).
    #[arg(short = 'f', long, value_name = "PATH")]
    file: Option<std::path::PathBuf>,

    /// With -e/-f or --diff: read the target's password from the first
    /// line of stdin (for scripts and CI; nothing is stored).
    #[arg(long, requires = "headless_input")]
    password_stdin: bool,

    /// Output of -e/-f and of statements piped in: table (default on a
    /// terminal), csv (default when piped), tsv, json or jsonl.
    #[arg(long, value_name = "FORMAT")]
    format: Option<headless::OutputFormat>,

    /// Compare two schemas without the TUI, as `:diff` does: print the
    /// script that turns LEFT into RIGHT on stdout, a summary on stderr.
    /// A side is a schema of the target (`main`), of a saved connection
    /// (`staging:public`), or SQL files (`./schema/`, applied in memory;
    /// SQLite and DuckDB); with one side, the left is the target's only
    /// schema. Reads only. Exits 0 when the sides are alike, 3 when they
    /// differ, 1 on an error.
    #[arg(long, value_name = "SIDE", num_args = 1..=2)]
    diff: Option<Vec<String>>,

    /// Maximum memory a result set may use, in MiB (0 = unlimited). Past it
    /// the query stops and the result is marked truncated.
    #[arg(long, default_value_t = 256)]
    max_result_mb: u64,

    /// Cancel a statement that runs longer than this many seconds (0 = no
    /// limit). Default: `query_timeout` in settings.toml, else no limit.
    #[arg(long, value_name = "SECONDS")]
    timeout: Option<u64>,

    /// Open every connection read-only: the database refuses writes where
    /// it can, and tablecli refuses statements that change anything.
    #[arg(long)]
    read_only: bool,

    /// List the adapters, built in and plugins found, and exit.
    #[arg(long)]
    adapters: bool,

    /// Print where tablecli keeps its files (config, state, log) and exit.
    #[arg(long)]
    paths: bool,

    /// List the saved connections (name, adapter, environment) and exit;
    /// `--format` as for -e/-f, aligned columns by default.
    #[arg(long, conflicts_with_all = ["target", "execute", "file", "demo"])]
    connections: bool,

    /// Write a debug log: a level (`debug`, `info`, …) for tablecli, or a
    /// full filter (`info,tokio_postgres=debug`). Also `TABLECLI_LOG`.
    /// The log goes to the state directory (see `--paths`).
    #[arg(long, value_name = "FILTER")]
    log: Option<String>,

    /// Colour theme: `auto` (follow the terminal's background), `dark`,
    /// `light`, or a preset (`nord`, `gruvbox`, `dracula`,
    /// `solarized-light`). Default: `theme` in settings.toml, else auto.
    #[arg(long, value_name = "THEME")]
    theme: Option<tablecli_store::ThemeChoice>,

    /// Open a small demo shop database (SQLite, recreated in the state
    /// directory) to try tablecli without a database of your own.
    #[arg(long, conflicts_with = "target")]
    demo: bool,

    /// Mark a URL or file given here as `dev`, `staging` or `prod`: a badge
    /// in the top bar, and production asks before writes (saved connections
    /// have an Environment field).
    #[arg(long, value_name = "ENV", value_parser = ["dev", "staging", "prod"])]
    env: Option<String>,

    /// Reach the target's host through an SSH tunnel (`user@bastion`, or a
    /// Host from ~/.ssh/config). Runs the system `ssh`.
    #[arg(long, value_name = "DESTINATION")]
    ssh: Option<String>,

    /// Key preset: `default` (NORMAL/INSERT modes in the editor) or
    /// `modeless` (the editor always types; Ctrl and F-keys like GUI
    /// editors). Default: `key_preset` in settings.toml.
    #[arg(long, value_name = "PRESET")]
    keys: Option<tablecli_store::KeyPreset>,

    /// Trust the project in the current directory (its
    /// `.tablecli/connections.toml` as it is now), so its connections may
    /// run their commands, open or load the files their settings name,
    /// connect where they say, and be opened by name, also with -e/-f.
    /// Nothing is shown first: read the file (or choose one of its
    /// connections in tablecli, which shows all that). Asked again when
    /// the file changes.
    #[arg(long)]
    trust_project: bool,

    /// Panic right after the UI starts (tests the crash report and the
    /// terminal restore). `--crash=main:SECONDS` panics that much later on
    /// the UI's thread, `--crash=worker:SECONDS` in a background task
    /// (which ends tablecli only in a release build, where a panic aborts),
    /// so that a connection and its tunnel can be open by then.
    #[arg(long, hide = true, value_name = "WHEN", num_args = 0..=1, require_equals = true, default_missing_value = "start")]
    crash: Option<String>,
}

/// When `--crash` panics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Crash {
    Start,
    Main(Duration),
    Worker(Duration),
}

impl Crash {
    fn parse(when: &str) -> Option<Self> {
        let secs = |s: &str| {
            s.parse::<f64>()
                .ok()
                .and_then(|s| Duration::try_from_secs_f64(s).ok())
        };
        match when.split_once(':') {
            None if when == "start" => Some(Self::Start),
            Some(("main", s)) => secs(s).map(Self::Main),
            Some(("worker", s)) => secs(s).map(Self::Worker),
            _ => None,
        }
    }
}

/// `--version` (long form): the version, built-in adapters and file
/// locations (`-V` prints just the version). Plugins aren't probed here, to
/// keep it instant; `--adapters` lists them.
fn long_version() -> String {
    format!(
        "{}\nbuilt-in adapters: {} (plugins: see --adapters)\n{}",
        env!("CARGO_PKG_VERSION"),
        registry::builtin_ids(),
        paths_text()
    )
}

/// The config, state and log locations, one per line.
fn paths_text() -> String {
    let show = |p: Option<std::path::PathBuf>| {
        p.map_or_else(|| "(unavailable)".to_owned(), |p| p.display().to_string())
    };
    format!(
        "config: {}\nstate:  {}\nlog:    {}",
        show(tablecli_store::config_dir()),
        show(tablecli_store::state_dir()),
        show(logging::log_path()),
    )
}

/// The user's saved connections (`connections.toml` in the config
/// directory; no file is none), or why they can't be read.
fn saved_profiles() -> Result<tablecli_store::Profiles, String> {
    let dir = tablecli_store::config_dir()
        .ok_or_else(|| tablecli_store::StoreError::NoConfigDir.to_string())?;
    tablecli_store::Profiles::load(&dir).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    // Leaked once: clap wants a 'static long version.
    let long: &'static str = Box::leak(long_version().into_boxed_str());
    let mut cli = Cli::from_arg_matches(&Cli::command().long_version(long).get_matches())
        .unwrap_or_else(|e| e.exit());

    if cli.paths {
        println!("{}", paths_text());
        return ExitCode::SUCCESS;
    }

    // Before logging and plugins: instant, and nothing is created.
    if cli.connections {
        return saved_list::print(cli.format);
    }

    // Logging problems are shown in the app, never fatal.
    let log_error = logging::init(cli.log.as_deref()).err();

    // Plugins are found before anything resolves a target or lists adapters.
    registry::load_plugins(
        tablecli_store::config_dir().as_deref(),
        tablecli_store::state_dir().as_deref(),
    );

    if cli.adapters {
        for a in registry::adapters() {
            let info = a.info();
            match registry::plugin_path(info.id) {
                Some(path) => println!(
                    "{:<10} {:<12} plugin: {}",
                    info.id,
                    info.name,
                    path.display()
                ),
                None => println!("{:<10} {:<12} built in", info.id, info.name),
            }
        }
        for (path, why) in registry::plugin_failures() {
            println!(
                "{:<10} {:<12} {} — not loaded: {why}",
                "?",
                "",
                path.display()
            );
        }
        return ExitCode::SUCCESS;
    }

    // Saved connections. A broken file disables saving rather than being
    // overwritten; the reason is shown in the status bar.
    let (profiles, load_error) = match saved_profiles() {
        Ok(p) => (Some(p), None),
        Err(e) => (None, Some(e)),
    };

    if cli.demo {
        let path = tablecli_store::state_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("demo.db");
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
        let built = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
            .and_then(|rt| rt.block_on(demo::create(&path)));
        match built {
            Ok(target) => cli.target = Some(target),
            Err(e) => {
                eprintln!("tablecli: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    // A target is a saved connection name, a URL or a file path. A data
    // file (CSV, Parquet, JSON) opens in DuckDB with `startup` SQL.
    let mut startup: Option<(String, String)> = None;
    // A project's `.tablecli/` (connections and queries shared in git). Its
    // connections are used only once trusted (ADR 0017), which `state.db`
    // records.
    let mut project_error = None;
    let project_dir = std::env::current_dir()
        .ok()
        .and_then(|cwd| project::find(&cwd));
    let trust_state = project_dir.as_ref().and_then(|_| {
        tablecli_store::state_dir().and_then(|d| tablecli_store::StateDb::open(&d).ok())
    });
    let mut project = project_dir.and_then(|dir| match project::open(dir, trust_state.as_ref()) {
        Ok(p) => Some(p),
        Err(e) => {
            project_error = Some(format!("Project connections ignored: {e}"));
            None
        }
    });
    if cli.trust_project {
        let Some(p) = project.as_mut() else {
            eprintln!(
                "tablecli: --trust-project: no readable .tablecli folder here or above{}",
                project_error
                    .as_deref()
                    .map(|e| format!(" ({e})"))
                    .unwrap_or_default()
            );
            return ExitCode::FAILURE;
        };
        if trust_state.is_none() {
            eprintln!("tablecli: no state directory: the project is trusted for this run only");
        }
        if let Err(e) = p.trust(trust_state.as_ref()) {
            eprintln!("tablecli: couldn't record the project as trusted: {e}");
            return ExitCode::FAILURE;
        }
    }
    drop(trust_state);
    // An untrusted project's connections aren't found by name.
    let find_profile = |name: &str| {
        project
            .as_ref()
            .filter(|p| p.trusted)
            .and_then(|p| p.profiles.find_by_name(name))
            .or_else(|| profiles.as_ref().and_then(|p| p.find_by_name(name)))
            .cloned()
    };
    // A name an untrusted project defines is an error even when the user
    // has a connection of that name: inside a project a name must not mean
    // one database before the project is trusted (or after its file
    // changed) and another once it is.
    if let Some(t) = cli.target.as_deref()
        && let Some(p) = project
            .as_ref()
            .filter(|p| !p.trusted && p.profiles.find_by_name(t).is_some())
    {
        eprintln!("tablecli: {}", p.untrusted_error(t));
        if profiles
            .as_ref()
            .is_some_and(|own| own.find_by_name(t).is_some())
        {
            eprintln!(
                "tablecli: your own connection \"{t}\" isn't used inside this project: \
                 here the name is the project's"
            );
        }
        return ExitCode::FAILURE;
    }
    let target = match cli.target.as_deref() {
        None => None,
        Some(t) => match find_profile(t) {
            Some(profile) => Some(StartTarget::Profile(profile.id.clone())),
            None => match registry::resolve_target(t) {
                Some((adapter, parsed)) => Some(StartTarget::Adhoc(adapter, parsed)),
                None if registry::data_file_target(t).is_some() => {
                    let (adapter, parsed, sql, name) =
                        registry::data_file_target(t).expect("checked above");
                    startup = Some((sql, name));
                    Some(StartTarget::Adhoc(adapter, parsed))
                }
                None => {
                    // Printed back without a URL's password: an error
                    // message is copied into logs and bug reports.
                    let t = &printable_target(t);
                    match registry::missing_adapter_for(t) {
                        Some(id) => eprintln!(
                            "tablecli: `{t}` needs the `{id}` adapter, which isn't available \
                             (available: {}). Install the `tablecli-{id}` plugin next to \
                             tablecli (it ships with releases), or build with `--features {id}`. \
                             `tablecli --adapters` shows what was found.",
                            registry::ids()
                        ),
                        None => eprintln!(
                            "tablecli: don't know how to open `{t}`: not a saved connection, \
                             URL or recognised file (compiled adapters: {})",
                            registry::ids()
                        ),
                    }
                    return ExitCode::FAILURE;
                }
            },
        },
    };

    // What the adapter noticed in a URL or path (e.g. options it ignores):
    // a startup message in the interface, standard error in a headless run.
    let mut target = target;
    let target_notes = match &mut target {
        Some(StartTarget::Adhoc(_, parsed)) => std::mem::take(&mut parsed.notes),
        _ => Vec::new(),
    };

    let target = match (target, cli.env.take()) {
        (Some(StartTarget::Adhoc(adapter, mut parsed)), Some(env)) => {
            parsed
                .values
                .insert(protect::ENVIRONMENT_OPTION.into(), env);
            Some(StartTarget::Adhoc(adapter, parsed))
        }
        (_, Some(_)) => {
            eprintln!(
                "tablecli: --env applies to a URL or file; saved connections have an Environment field"
            );
            return ExitCode::FAILURE;
        }
        (target, None) => target,
    };

    // `--ssh` applies to a URL given on the command line; a saved
    // connection keeps its own setting.
    let target = match (target, cli.ssh.take()) {
        (Some(StartTarget::Adhoc(adapter, mut parsed)), Some(dest)) => {
            if !tunnel::supports(adapter) {
                eprintln!(
                    "tablecli: --ssh needs a server connection (host and port), not {}",
                    adapter.info().name
                );
                return ExitCode::FAILURE;
            }
            parsed.values.insert(tunnel::SSH_OPTION.into(), dest);
            Some(StartTarget::Adhoc(adapter, parsed))
        }
        (_, Some(_)) => {
            eprintln!(
                "tablecli: --ssh needs a URL (postgres://…, mysql://…); saved connections have an SSH tunnel field"
            );
            return ExitCode::FAILURE;
        }
        (target, None) => target,
    };

    // Checked before anything runs, whichever way tablecli then goes.
    let crash = match cli.crash.as_deref().map(Crash::parse) {
        None => None,
        Some(Some(crash)) => Some(crash),
        Some(None) => {
            eprintln!("tablecli: --crash takes start, main:SECONDS or worker:SECONDS");
            return ExitCode::FAILURE;
        }
    };

    // SQL piped in (`echo "select 1" | tablecli db`, `tablecli db < run.sql`)
    // runs like `-e -`. With something other than a terminal on standard
    // input there are no keys to read: the interface could only sit there
    // on an empty screen.
    let piped = {
        use std::io::IsTerminal;
        cli.execute.is_none()
            && cli.file.is_none()
            && cli.diff.is_none()
            && !std::io::stdin().is_terminal()
    };
    if piped {
        cli.execute = Some("-".to_owned());
    }

    if cli.execute.is_some() || cli.file.is_some() || cli.diff.is_some() {
        let all = project
            .as_ref()
            .filter(|p| p.trusted)
            .map(project::Project::connections)
            .into_iter()
            .flatten()
            .chain(profiles.iter().flat_map(|p| p.list().to_vec()))
            .collect::<Vec<_>>();
        for note in &target_notes {
            eprintln!("tablecli: {note}");
        }
        if cli.diff.is_some() {
            return diff_main(cli, target, &all, startup.is_some());
        }
        return headless_main(cli, target, &all, startup.map(|(sql, _)| sql), piped);
    }
    if cli.format.is_some() {
        eprintln!("tablecli: --format is for statements run with -e, -f or piped in");
        return ExitCode::FAILURE;
    }
    {
        use std::io::IsTerminal;
        if !std::io::stdout().is_terminal() {
            eprintln!(
                "tablecli: the interface needs a terminal on standard output; \
                 to run statements without one, use -e, -f or pipe them in"
            );
            return ExitCode::FAILURE;
        }
    }

    // A small runtime: the UI loop plus I/O-bound database tasks.
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("tablecli: could not start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };

    let limit = Some(cli.limit.unwrap_or(10_000)).filter(|n| *n > 0);
    let max_result_bytes = (cli.max_result_mb > 0).then(|| {
        usize::try_from(cli.max_result_mb.saturating_mul(1024 * 1024)).unwrap_or(usize::MAX)
    });
    // Settings (hand-edited). A broken file is reported, defaults apply.
    let (settings, settings_error) =
        match tablecli_store::config_dir().map(|d| tablecli_store::Settings::load(&d)) {
            Some(Ok(s)) => (s, None),
            Some(Err(e)) => (tablecli_store::Settings::default(), Some(e.to_string())),
            None => (tablecli_store::Settings::default(), None),
        };
    // Asks the terminal for its background, so before TUI mode.
    let (theme, how, theme_errors) = ui::theme::Theme::from_settings(
        cli.theme.clone().unwrap_or_else(|| settings.theme.clone()),
        &settings.colors,
    );
    tracing::info!(light = theme.light, how, "theme");
    let preset = cli.keys.unwrap_or(settings.key_preset);
    let (keymap, key_errors) = keymap::Keymap::from_settings(&settings.keys, preset);
    let notices: Vec<String> = [
        load_error.map(|e| format!("Saved connections unavailable: {e}")),
        log_error.map(|e| format!("Logging disabled: {e}")),
        settings_error.map(|e| format!("Settings ignored: {e}")),
        project_error,
    ]
    .into_iter()
    .flatten()
    .chain(target_notes)
    .chain(key_errors)
    .chain(theme_errors)
    .collect();

    let read_only = cli.read_only;
    let query_timeout = cli
        .timeout
        .or(settings.query_timeout)
        .filter(|s| *s > 0)
        .map(Duration::from_secs);
    let status_reports = program_status::reports_on(settings.status_reports());
    if status_reports {
        // `clear` is written however tablecli leaves, a panic included.
        program_status::enable();
    }
    let result = runtime.block_on(async move {
        let mut tui = terminal::init()?;
        let mut crash_at = None;
        match crash {
            Some(Crash::Start) => {
                tui.draw(|f| f.render_widget("tablecli is about to crash (--crash)", f.area()))?;
                panic!("crash requested with --crash");
            }
            Some(Crash::Main(after)) => crash_at = Some(tokio::time::Instant::now() + after),
            Some(Crash::Worker(after)) => {
                tokio::spawn(async move {
                    tokio::time::sleep(after).await;
                    panic!("crash requested with --crash=worker");
                });
            }
            None => {}
        }
        let options = RunOptions {
            limit,
            max_result_bytes,
            read_only,
            query_timeout,
            keymap,
            startup,
            tab_width: settings.tab_width,
            project,
            crash_at,
            status_reports,
        };
        let mut open = Vec::new();
        let res = run(
            &mut tui, options, target, profiles, theme, notices, &mut open,
        )
        .await;
        // Nothing of tablecli's stays in the pane: however the loop ended
        // (quitting, a signal, the terminal gone). A panic writes it in
        // its hook.
        program_status::clear_at_exit();
        terminal::restore();
        // `restore` showed the cursor already. ratatui's drop would show it
        // again and, when that fails because the terminal is gone (a
        // closed window), report it with `eprintln!`, which panics on a
        // dead terminal. Nothing else is left to do with it.
        std::mem::forget(tui);
        // However the loop ended, with the terminal already given back: a
        // file database writes back what it holds (bounded, see
        // `connections::QUIT_CLOSE_TIMEOUT`; milliseconds when idle).
        connections::close_all(open).await;
        res
    });
    // Don't wait for blocked driver threads (e.g. a hung network read) on exit.
    runtime.shutdown_background();
    // A task may still hold a connection whose tunnel would outlive us.
    tunnel::close_all();

    match result {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(signal)) => signals::exit_code(signal),
        Err(e) => {
            // Not `eprintln!`: it panics when the terminal is gone.
            let _ = writeln!(std::io::stderr(), "tablecli: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `-e` / `-f`, or SQL on standard input (`piped`): runs SQL without the
/// TUI (see `headless.rs`).
fn headless_main(
    cli: Cli,
    target: Option<StartTarget>,
    profiles: &[tablecli_store::Profile],
    startup: Option<String>,
    piped: bool,
) -> ExitCode {
    let Some(target) = target else {
        if piped {
            eprintln!(
                "tablecli: standard input isn't a terminal, so tablecli runs what it holds, \
                 which needs a target: a saved connection, a file or a URL \
                 (echo \"select 1\" | tablecli TARGET)"
            );
        } else {
            eprintln!("tablecli: -e/-f need a target: a saved connection, a file or a URL");
        }
        return ExitCode::FAILURE;
    };
    let file_is_stdin = cli.file.as_deref().is_some_and(|p| p.as_os_str() == "-");
    let mut target = match headless_target(target, profiles) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("tablecli: {e}");
            return ExitCode::FAILURE;
        }
    };
    if cli.password_stdin {
        if cli.execute.as_deref() == Some("-") || file_is_stdin {
            eprintln!(
                "tablecli: --password-stdin and statements on stdin both read stdin; \
                 use -f FILE for the statements"
            );
            return ExitCode::FAILURE;
        }
        if let Err(e) = password_from_stdin(&mut target) {
            eprintln!("tablecli: {e}");
            return ExitCode::FAILURE;
        }
    }
    let from_stdin = || {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map(|_| s)
    };
    let sql = match (&cli.execute, &cli.file) {
        (Some(e), _) if e == "-" => match from_stdin() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("tablecli: reading stdin: {e}");
                return ExitCode::FAILURE;
            }
        },
        (None, Some(_)) if file_is_stdin => match from_stdin() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("tablecli: reading stdin: {e}");
                return ExitCode::FAILURE;
            }
        },
        (Some(e), _) => e.clone(),
        (None, Some(path)) => match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("tablecli: {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
        },
        (None, None) => unreachable!("headless_main runs with -e or -f"),
    };
    if piped && sql.trim().is_empty() {
        // Nothing came in: a launcher that gives no terminal (`xargs`, a
        // desktop shortcut), not a script. Said only to a person, so an
        // empty pipe in a script stays silent, as it is in psql.
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() || std::io::stderr().is_terminal() {
            eprintln!(
                "tablecli: nothing to run: standard input isn't a terminal and holds no statements \
                 (the interface needs a terminal on standard input)"
            );
        }
        return ExitCode::SUCCESS;
    }
    // A data file: its view is created first, by tablecli (only the user's
    // results print).
    let setup = startup.and_then(|s| s.lines().next().map(str::to_owned));
    let settings = tablecli_store::config_dir()
        .and_then(|d| tablecli_store::Settings::load(&d).ok())
        .unwrap_or_default();
    let job = headless::Job {
        sql,
        setup,
        format: cli.format.unwrap_or_else(headless::default_format),
        limit: cli.limit.filter(|n| *n > 0),
        read_only: cli.read_only,
        timeout: cli
            .timeout
            .or(settings.query_timeout)
            .filter(|s| *s > 0)
            .map(Duration::from_secs),
    };
    // A panic aborts in a release build: what was started is stopped first.
    terminal::install_headless_panic_hook();
    // `working` once the run has lasted two seconds, then `done` or
    // `error` right before leaving (to standard error, when it is a
    // terminal).
    let file = cli
        .file
        .as_deref()
        .filter(|_| cli.execute.is_none() && !file_is_stdin)
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        // Else what the statements are called: SQL, MongoDB statements.
        .or_else(|| Some(target.adapter.info().dialect.statements_noun().to_owned()));
    let reports = program_status::Headless::start(
        program_status::reports_on(settings.status_reports()),
        file,
    );
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("tablecli: could not start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = runtime.block_on(async {
        let listening = |e| headless::Stopped::Error(format!("could not listen for signals: {e}"));
        let mut signals = signals::Signals::new().map_err(listening)?;
        // The run ends itself at a signal, within the time cancelling may
        // take; if it can't (it waits in a write to a full pipe), it is
        // ended a second after that.
        signals::last_resort(headless::CANCEL_TIMEOUT + Duration::from_secs(1))
            .map_err(listening)?;
        let stdout = std::io::stdout();
        let mut out = std::io::BufWriter::new(stdout.lock());
        headless::run(target, job, &mut out, &mut signals).await
    });
    runtime.shutdown_background();
    tunnel::close_all();
    let code = match &result {
        Ok(()) => ExitCode::SUCCESS,
        Err(headless::Stopped::Error(e)) => {
            eprintln!("tablecli: {e}");
            ExitCode::FAILURE
        }
        Err(headless::Stopped::Signal(signal)) => {
            // Not `eprintln!`: after a `SIGHUP` the terminal may be gone.
            let _ = writeln!(
                std::io::stderr(),
                "tablecli: stopped by {}",
                signals::name(*signal)
            );
            signals::exit_code(*signal)
        }
    };
    reports.finish(result.as_ref().map(|_| ()));
    code
}

/// Where a headless run connects: the target as given on the command
/// line, a saved connection looked up in `profiles`.
fn headless_target(
    target: StartTarget,
    profiles: &[tablecli_store::Profile],
) -> Result<headless::Target, String> {
    match target {
        StartTarget::Adhoc(adapter, parsed) => Ok(headless::Target {
            adapter,
            values: parsed.values,
            secrets: parsed.secrets,
            profile_id: None,
            password_command: None,
        }),
        StartTarget::Profile(id) => {
            let profile = profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or("saved connection not found")?;
            let adapter = registry::by_id(&profile.adapter).ok_or_else(|| {
                format!(
                    "\"{}\" needs the `{}` adapter, which isn't available",
                    profile.name, profile.adapter
                )
            })?;
            Ok(headless::Target {
                adapter,
                values: profile.options.clone(),
                secrets: Default::default(),
                profile_id: Some(profile.id.clone()),
                password_command: profile.password_command.clone(),
            })
        }
    }
}

/// `--password-stdin`: the first line of stdin as the target's password,
/// used instead of the keychain or a password command.
fn password_from_stdin(target: &mut headless::Target) -> Result<(), String> {
    let Some(key) = connections::secret_keys(target.adapter).first().copied() else {
        return Err(format!(
            "{} connections have no password",
            target.adapter.info().name
        ));
    };
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("reading the password from stdin: {e}"))?;
    let password = line.trim_end_matches(['\r', '\n']).to_owned();
    target.secrets.insert(
        key.to_owned(),
        tablecli_core::secrecy::SecretString::from(password),
    );
    target.profile_id = None;
    target.password_command = None;
    Ok(())
}

/// `--diff`: a schema diff without the TUI (see `schema_diff/headless.rs`).
fn diff_main(
    cli: Cli,
    target: Option<StartTarget>,
    profiles: &[tablecli_store::Profile],
    data_file: bool,
) -> ExitCode {
    let fail = |e: &str| {
        eprintln!("tablecli: {e}");
        ExitCode::FAILURE
    };
    let Some(target) = target else {
        return fail("--diff needs a target: a saved connection, a file or a URL");
    };
    if data_file {
        return fail("--diff compares database schemas, not a data file");
    }
    if cli.format.is_some() {
        return fail("--format is for statements run with -e, -f or piped in");
    }
    let sides = cli.diff.as_deref().unwrap_or_default();
    let mut parsed = Vec::with_capacity(sides.len());
    for s in sides {
        match schema_diff::parse_side_arg(s) {
            Ok(side) => parsed.push(side),
            Err(e) => return fail(&format!("--diff {s}: {e}")),
        }
    }
    let mut parsed = parsed.into_iter();
    let (left, right) = match (parsed.next(), parsed.next()) {
        (Some(right), None) => (None, right),
        (Some(left), Some(right)) => (Some(left), right),
        _ => return fail("--diff takes one or two sides"),
    };
    let mut target = match headless_target(target, profiles) {
        Ok(t) => t,
        Err(e) => return fail(&e),
    };
    if cli.password_stdin
        && let Err(e) = password_from_stdin(&mut target)
    {
        return fail(&e);
    }
    terminal::install_headless_panic_hook();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return fail(&format!("could not start runtime: {e}")),
    };
    let result = runtime.block_on(async {
        let listening = |e| headless::Stopped::Error(format!("could not listen for signals: {e}"));
        let mut signals = signals::Signals::new().map_err(listening)?;
        signals::last_resort(headless::CANCEL_TIMEOUT + Duration::from_secs(1))
            .map_err(listening)?;
        let stdout = std::io::stdout();
        let mut out = std::io::BufWriter::new(stdout.lock());
        let stderr = std::io::stderr();
        let mut err = stderr.lock();
        schema_diff::run_headless(
            target,
            left,
            right,
            profiles,
            &mut out,
            &mut err,
            &mut signals,
        )
        .await
    });
    runtime.shutdown_background();
    tunnel::close_all();
    match result {
        Ok(schema_diff::Ended::Same) => ExitCode::SUCCESS,
        Ok(schema_diff::Ended::Differ) => ExitCode::from(schema_diff::DIFFER),
        Ok(schema_diff::Ended::Incomplete) => ExitCode::FAILURE,
        Err(headless::Stopped::Error(e)) => fail(&e),
        Err(headless::Stopped::Signal(signal)) => {
            let _ = writeln!(
                std::io::stderr(),
                "tablecli: stopped by {}",
                signals::name(signal)
            );
            signals::exit_code(signal)
        }
    }
}

/// Command-line limits and modes for the session.
struct RunOptions {
    limit: Option<u64>,
    max_result_bytes: Option<usize>,
    read_only: bool,
    query_timeout: Option<Duration>,
    keymap: keymap::Keymap,
    /// SQL to run once connected, in a tab with this name (a data file).
    startup: Option<(String, String)>,
    tab_width: Option<u8>,
    project: Option<project::Project>,
    /// When `--crash=main:…` panics.
    crash_at: Option<tokio::time::Instant>,
    /// Status reports to the terminal (`status_reports` in settings).
    status_reports: bool,
}

async fn run(
    tui: &mut terminal::Tui,
    options: RunOptions,
    target: Option<StartTarget>,
    profiles: Option<tablecli_store::Profiles>,
    theme: ui::theme::Theme,
    notices: Vec<String>,
    // The connections still open when the loop ends, for the caller to close.
    open: &mut Vec<Arc<dyn tablecli_core::Connection>>,
) -> std::io::Result<Option<i32>> {
    // Where start-up time goes, for the debug log (microseconds since here).
    let boot = std::time::Instant::now();
    let since_boot = move || boot.elapsed().as_micros() as u64;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let secrets: Arc<dyn tablecli_store::SecretStore> =
        Arc::from(tablecli_store::default_secret_store());
    tracing::info!(store = ?secrets, "secret store");
    let mut app = App::new(tx, options.limit, profiles, secrets);
    app.set_theme(theme);
    app.max_result_bytes = options.max_result_bytes;
    app.read_only = options.read_only;
    app.query_timeout = options.query_timeout;
    app.keymap = options.keymap;
    app.startup = options.startup;
    app.project = options.project;
    if options.status_reports {
        app.program_status = Some(program_status::Tracker::default());
    }
    if let Some(w) = options.tab_width {
        app.set_tab_width(w);
    }
    match tablecli_store::state_dir().map(|d| tablecli_store::StateDb::open(&d)) {
        Some(Ok(db)) => {
            app.state = Some(db);
            app.load_layout();
        }
        Some(Err(e)) => {
            app.status = Some(app::Outcome::Error(format!("History disabled: {e}")));
        }
        None => {}
    }
    tracing::debug!(us = since_boot(), "start: state opened, layout loaded");
    app.init_connections(target);
    tracing::debug!(us = since_boot(), "start: connections listed");
    for notice in &notices {
        tracing::warn!("{notice}");
    }
    app.show_startup_notices(&notices);

    // From here a signal ends the loop like quitting (`SIGINT` included:
    // in raw mode the keyboard can't send it, so it comes from outside).
    let mut signals = signals::Signals::new()?;
    // Tabs are saved however the loop ends, also on an error (the terminal
    // gone after a `SIGHUP`, for one).
    let ended = event_loop(
        tui,
        &mut app,
        &mut rx,
        &mut signals,
        since_boot,
        options.crash_at,
    )
    .await;
    app.persist_tabs();
    *open = app.take_connections();
    ended
}

/// How long a signal that came while tablecli was stopped has to show up
/// before tablecli looks whether the terminal is its own again, and how
/// often it looks while it is not.
const AWAY_GRACE: Duration = Duration::from_millis(50);

/// How often the loop looks whether the external editor has exited.
const EDITOR_POLL: Duration = Duration::from_millis(20);

/// Draws and handles events until the app quits, a signal arrives (its
/// number is returned) or the terminal fails.
async fn event_loop(
    tui: &mut terminal::Tui,
    app: &mut App,
    rx: &mut mpsc::UnboundedReceiver<app::Msg>,
    signals: &mut signals::Signals,
    since_boot: impl Fn() -> u64,
    crash_at: Option<tokio::time::Instant>,
) -> std::io::Result<Option<i32>> {
    let mut events = Input::start();
    // Only ticks while something is running, to refresh the elapsed timer.
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Every loop iteration is caused by an input, so redraw each time; ratatui
    // only writes the cells that changed.
    // Saves tabs at most every 2 s (only connections whose tabs changed).
    let mut persist = tokio::time::interval(Duration::from_secs(2));
    persist.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut first_frame = true;
    while !app.should_quit {
        let started = std::time::Instant::now();
        // A restored tab's view (a diagram…) is rebuilt once shown.
        app.rebuild_view_if_needed();
        // The status report, if it changed: between frames, through the
        // frames' own buffer (which every draw leaves flushed), so that
        // it never lands inside a frame. A failed write is the terminal
        // gone, which the draw below finds too.
        if let Some(report) = app.program_status_report(std::time::Instant::now()) {
            let out = tui.backend_mut();
            let _ = out.write_all(report.as_bytes()).and_then(|()| out.flush());
        }
        // A closed terminal fails writes too, and a frame can come before
        // the read that fails (keys typed just before are still handled).
        if let Err(e) = tui.draw(|frame| ui::draw(frame, app)) {
            return after_input_ends(signals, Err(e)).await;
        }
        if std::mem::take(&mut first_frame) {
            tracing::debug!(us = since_boot(), "start: first frame drawn");
        }
        let took = started.elapsed();
        if took > Duration::from_millis(50) {
            tracing::debug!(ms = took.as_millis() as u64, "slow redraw");
        }
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(event)) => app.on_event(event),
                // A closed terminal fails reads and sends `SIGHUP`, in
                // either order: let the signal say how it ended.
                Some(Err(e)) => return after_input_ends(signals, Err(e)).await,
                None => return after_input_ends(signals, Ok(None)).await,
            },
            Some(msg) = rx.recv() => {
                app.on_msg(msg);
                // Coalesce bursts (e.g. many row batches) into one redraw.
                while let Ok(msg) = rx.try_recv() {
                    app.on_msg(msg);
                }
            }
            signal = signals.recv() => {
                tracing::info!(signal, "ended by a signal");
                return Ok(Some(signal));
            }
            _ = tick.tick(), if app.is_busy() => {}
            _ = persist.tick() => app.persist_tabs(),
            // A dashboard's next reading (its repeat, the second reading of
            // its rates): a deadline here, not a task (ADR 0020).
            () = tokio::time::sleep_until(
                app.dashboard_due()
                    .map_or_else(tokio::time::Instant::now, tokio::time::Instant::from_std),
            ), if app.dashboard_due().is_some() => app.dashboard_timer(),
            // A run turns two seconds old: `working` is reported.
            () = tokio::time::sleep_until(
                app.program_status_due()
                    .map_or_else(tokio::time::Instant::now, tokio::time::Instant::from_std),
            ), if app.program_status_due().is_some() => {}
            () = tokio::time::sleep_until(crash_at.unwrap_or_else(tokio::time::Instant::now)),
                if crash_at.is_some() => panic!("crash requested with --crash=main"),
        }
        if std::mem::take(&mut app.suspend) {
            // Like any shell job: leave TUI mode, stop until `fg`, come back.
            drop(events);
            terminal::restore();
            let _ = std::process::Command::new("kill")
                .args(["-TSTP", &std::process::id().to_string()])
                .status();
            // Running again. If that is because the stopped job was
            // killed (the shell continues it so that the signal arrives)
            // or the shell exited, end here, before taking the terminal
            // back: from the background that would stop tablecli again,
            // for good. So the terminal is taken back in the foreground
            // only (`fg`); after `bg`, or a `kill` whose signal is slow to
            // show up, tablecli waits for one or the other.
            loop {
                if let Ok(signal) = tokio::time::timeout(AWAY_GRACE, signals.recv_away()).await {
                    tracing::info!(signal, "ended by a signal while suspended");
                    return Ok(Some(signal));
                }
                if terminal::in_foreground() != Some(false) {
                    break;
                }
            }
            terminal::resume()?;
            terminal::clear(tui)?;
            app.program_status_resend();
            events = Input::start();
            signals.forget_interrupts()?;
        }
        if std::mem::take(&mut app.external_edit) {
            // Hand the terminal to the editor: stop reading input (or the
            // editor loses keystrokes), leave TUI mode, then come back.
            drop(events);
            terminal::restore();
            let text = app.external_text();
            // Watched while it runs: a signal ends the editor, then
            // tablecli, where it used to wait for the editor to be closed.
            let result = match files::ExternalEdit::start(&files::editor_command(), &text) {
                Err(e) => Err(e),
                Ok(mut edit) => loop {
                    if let Some(result) = edit.poll() {
                        break result;
                    }
                    tokio::select! {
                        signal = signals.recv_away() => {
                            tracing::info!(signal, "ended by a signal in the external editor");
                            if edit.stop() {
                                // Killed before it could put the terminal
                                // back: the shell must not be left in the
                                // editor's mode.
                                terminal::reset();
                            }
                            return Ok(Some(signal));
                        }
                        () = tokio::time::sleep(EDITOR_POLL) => {}
                    }
                },
            };
            terminal::resume()?;
            terminal::clear(tui)?;
            app.program_status_resend();
            events = Input::start();
            signals.forget_interrupts()?;
            app.finish_external_edit(result);
        }
    }
    Ok(None)
}

/// How long the loop waits, once the terminal fails, for the `SIGHUP` that
/// comes with a closed terminal. The signal ends the wait as soon as it is
/// there; the limit is reached only when none comes (it is ignored, as
/// under `nohup`), with the terminal gone and nobody waiting. Generous: on
/// a loaded machine the signal can be handled a good while after the read
/// or write failed.
const HANGUP_GRACE: Duration = Duration::from_secs(5);

/// How the loop ends when the terminal's input or output does: by the
/// signal that arrives with it (a closed terminal sends `SIGHUP`), else as
/// `outcome`.
async fn after_input_ends(
    signals: &mut signals::Signals,
    outcome: std::io::Result<Option<i32>>,
) -> std::io::Result<Option<i32>> {
    match tokio::time::timeout(HANGUP_GRACE, signals.recv()).await {
        Ok(signal) => Ok(Some(signal)),
        Err(_) => outcome,
    }
}

/// The terminal's input, read on a task of its own and handed over through
/// a channel. Not polled in the loop itself: once the terminal is closed,
/// crossterm's reader reads end-of-file again and again inside one poll and
/// never returns, and the loop would never see the `SIGHUP` that ends it.
/// Read on a task, that spin holds one worker until the signal ends the
/// process.
struct Input {
    rx: mpsc::UnboundedReceiver<std::io::Result<Event>>,
    /// Shared with the task, so that dropping `Input` stops crossterm's
    /// reading at once (the external editor must get every key), not when
    /// the aborted task is next looked at.
    stream: std::sync::Arc<std::sync::Mutex<Option<EventStream>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Input {
    fn start() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let stream = std::sync::Arc::new(std::sync::Mutex::new(Some(EventStream::new())));
        let shared = stream.clone();
        let task = tokio::spawn(async move {
            loop {
                let event = std::future::poll_fn(|cx| {
                    // A poisoned lock (a panic while reading): the input ends.
                    match shared.lock().ok().as_deref_mut().and_then(Option::as_mut) {
                        Some(events) => events.poll_next_unpin(cx),
                        None => std::task::Poll::Ready(None),
                    }
                })
                .await;
                let Some(event) = event else { break };
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        Self { rx, stream, task }
    }

    /// The next event; `None` when the input has ended.
    async fn next(&mut self) -> Option<std::io::Result<Event>> {
        self.rx.recv().await
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.task.abort();
        // Not waited for if the task holds it: that is the endless read of
        // a closed terminal, and nobody types into that.
        if let Ok(mut stream) = self.stream.try_lock() {
            stream.take();
        }
    }
}

/// `target` as an error message may print it back: a URL's password
/// (`user:secret@host`) left out. Everything between the first `:` after
/// the scheme and the last `@` goes, so a password with an `@` or a `/`
/// in it goes whole (an odd URL may lose more than its password, which
/// harms nothing).
fn printable_target(target: &str) -> std::borrow::Cow<'_, str> {
    let Some(start) = target.find("://").map(|i| i + 3) else {
        return target.into();
    };
    let rest = &target[start..];
    match (rest.rfind('@'), rest.find(':')) {
        (Some(at), Some(colon)) if colon < at => {
            format!("{}{}:…{}", &target[..start], &rest[..colon], &rest[at..]).into()
        }
        _ => target.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_is_printed_back_without_its_password() {
        for (typed, printed) in [
            (
                "mongodb://me:hunter2@localhost/shop?authSource=admin",
                "mongodb://me:…@localhost/shop?authSource=admin",
            ),
            (
                "mongodb+srv://me:p@ss/w:rd@cluster.example.net/db",
                "mongodb+srv://me:…@cluster.example.net/db",
            ),
            (
                "mongodb://me@localhost:27017/shop",
                "mongodb://me@localhost:27017/shop",
            ),
            (
                "mongodb://localhost:27017/shop",
                "mongodb://localhost:27017/shop",
            ),
            ("data/orders.parquet", "data/orders.parquet"),
            ("prod", "prod"),
        ] {
            assert_eq!(printable_target(typed), printed);
        }
    }

    /// The help names flags that exist: where the log goes is `--paths`.
    #[test]
    fn help_names_the_paths_flag() {
        let help = Cli::command().render_long_help().to_string();
        assert!(!help.contains("tablecli paths"), "{help}");
        assert!(help.contains("(see `--paths`)"), "{help}");
    }
}
