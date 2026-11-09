//! tablecli — a fast, portable terminal UI for browsing databases.

mod app;
mod registry;
mod terminal;
mod ui;

use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use crossterm::event::EventStream;
use futures_util::StreamExt;
use tokio::sync::mpsc;

use crate::app::App;

/// Fast, portable terminal UI for browsing databases.
#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    /// Database to open: a file path (e.g. `app.db`) or a URL (e.g.
    /// `sqlite::memory:`).
    target: Option<String>,

    /// Maximum rows fetched per result set (0 = unlimited).
    #[arg(long, default_value_t = 10_000)]
    limit: u64,

    /// List compiled-in adapters and exit.
    #[arg(long)]
    adapters: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    if cli.adapters {
        for a in registry::ADAPTERS {
            let info = a.info();
            println!("{:<10} {}", info.id, info.name);
        }
        return ExitCode::SUCCESS;
    }

    let target = match cli
        .target
        .as_deref()
        .map(|t| (t, registry::resolve_target(t)))
    {
        Some((t, None)) => {
            eprintln!(
                "tablecli: don't know how to open `{t}` (compiled adapters: {})",
                registry::ids()
            );
            return ExitCode::FAILURE;
        }
        Some((_, Some(resolved))) => Some(resolved),
        None => None,
    };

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

    let limit = (cli.limit > 0).then_some(cli.limit);
    let result = runtime.block_on(async move {
        let mut tui = terminal::init()?;
        let res = run(&mut tui, limit, target).await;
        terminal::restore();
        res
    });
    // Don't wait for blocked driver threads (e.g. a hung network read) on exit.
    runtime.shutdown_background();

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tablecli: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(
    tui: &mut terminal::Tui,
    limit: Option<u64>,
    target: Option<(
        &'static dyn tablecli_core::Adapter,
        tablecli_core::ParsedTarget,
    )>,
) -> std::io::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(tx, limit);
    if let Some((adapter, parsed)) = target {
        app.connect(adapter, parsed);
    }

    let mut events = EventStream::new();
    // Only ticks while something is running, to refresh the elapsed timer.
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    // Every loop iteration is caused by an input, so redraw each time; ratatui
    // only writes the cells that changed.
    while !app.should_quit {
        tui.draw(|frame| ui::draw(frame, &mut app))?;
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(event)) => app.on_event(event),
                Some(Err(e)) => return Err(e),
                None => break,
            },
            Some(msg) = rx.recv() => {
                app.on_msg(msg);
                // Coalesce bursts (e.g. many row batches) into one redraw.
                while let Ok(msg) = rx.try_recv() {
                    app.on_msg(msg);
                }
            }
            _ = tick.tick(), if app.is_busy() => {}
        }
    }
    Ok(())
}
