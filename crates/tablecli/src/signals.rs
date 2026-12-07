//! Signals that end tablecli: `SIGTERM` (`kill`), `SIGHUP` (the terminal
//! window closed, the SSH session lost) and `SIGINT` sent from outside (in
//! raw mode the keyboard's Ctrl+C is a key, not a signal). Caught so that
//! tablecli ends the way quitting does: tabs saved, terminal restored,
//! statements cancelled and tunnels closed, then an exit status of 128 plus
//! the signal's number, as a shell expects.
//!
//! Unix only: on Windows [`Signals::recv`] never returns and the default
//! behaviour stays.

use std::process::ExitCode;
use std::time::Duration;

/// Listens for the signals above from the moment it is created.
pub(crate) struct Signals {
    #[cfg(unix)]
    listeners: Option<Listeners>,
}

#[cfg(unix)]
struct Listeners {
    term: tokio::signal::unix::Signal,
    hup: tokio::signal::unix::Signal,
    int: tokio::signal::unix::Signal,
}

impl Signals {
    /// Starts listening. Needs a Tokio runtime with I/O enabled.
    pub(crate) fn new() -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            Ok(Self {
                listeners: Some(Listeners {
                    term: signal(SignalKind::terminate())?,
                    hup: signal(SignalKind::hangup())?,
                    int: signal(SignalKind::interrupt())?,
                }),
            })
        }
        #[cfg(not(unix))]
        Ok(Self {})
    }

    /// Listens for nothing, and leaves the signals' default actions alone
    /// (for tests that run in the test process).
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self {
            #[cfg(unix)]
            listeners: None,
        }
    }

    /// Forgets a `SIGINT` that arrived while another program had the
    /// terminal (the external editor, the shell after `Ctrl+Z`): a
    /// `Ctrl+C` there was meant for it, and reaches tablecli too, being in
    /// the same process group.
    pub(crate) fn forget_interrupts(&mut self) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            // A new listener sees only signals sent after it is made.
            if let Some(l) = &mut self.listeners {
                l.int = signal(SignalKind::interrupt())?;
            }
        }
        Ok(())
    }

    /// Waits for a signal that ends tablecli while another program has the
    /// terminal (the external editor, the shell after `Ctrl+Z`): `SIGTERM`
    /// or `SIGHUP`. A `SIGINT` then is a `Ctrl+C` meant for that program.
    pub(crate) async fn recv_away(&mut self) -> i32 {
        #[cfg(unix)]
        {
            use tokio::signal::unix::SignalKind;
            let Some(l) = &mut self.listeners else {
                return std::future::pending().await;
            };
            let kind = tokio::select! {
                _ = l.term.recv() => SignalKind::terminate(),
                _ = l.hup.recv() => SignalKind::hangup(),
            };
            kind.as_raw_value()
        }
        #[cfg(not(unix))]
        std::future::pending().await
    }

    /// Waits for one of the signals and returns its number.
    pub(crate) async fn recv(&mut self) -> i32 {
        #[cfg(unix)]
        {
            use tokio::signal::unix::SignalKind;
            let Some(l) = &mut self.listeners else {
                return std::future::pending().await;
            };
            let kind = tokio::select! {
                _ = l.term.recv() => SignalKind::terminate(),
                _ = l.hup.recv() => SignalKind::hangup(),
                _ = l.int.recv() => SignalKind::interrupt(),
            };
            kind.as_raw_value()
        }
        #[cfg(not(unix))]
        std::future::pending().await
    }
}

/// Ends the process `after` a signal if it is still running by then, with
/// the status and message a signal ends a headless run with. For a run that
/// can't get to its signal: one waiting in a write to a full pipe that
/// nobody reads sees nothing else, and `kill` must still end it. Call it on
/// a multi-threaded runtime: the wait runs on its worker threads, which a
/// blocked main thread doesn't hold up.
pub(crate) fn last_resort(after: Duration) -> std::io::Result<()> {
    let mut signals = Signals::new()?;
    tokio::spawn(async move {
        let signal = signals.recv().await;
        tokio::time::sleep(after).await;
        crate::tunnel::close_all();
        // Not `eprintln!`: it panics when the terminal is gone.
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("tablecli: stopped by {}\n", name(signal)),
        );
        crate::program_status::headless_killed(signal);
        // Stdout's buffer isn't flushed: the main thread holds it, in the
        // write that doesn't return.
        std::process::exit(128 + signal);
    });
    Ok(())
}

/// The exit status for a process ended by signal `number`.
pub(crate) fn exit_code(number: i32) -> ExitCode {
    ExitCode::from(u8::try_from(128 + number).unwrap_or(u8::MAX))
}

/// The signal's name, for a message.
pub(crate) fn name(number: i32) -> String {
    match number {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        15 => "SIGTERM".into(),
        n => format!("signal {n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_and_names() {
        assert_eq!(exit_code(15), ExitCode::from(143));
        assert_eq!(exit_code(1), ExitCode::from(129));
        assert_eq!(name(2), "SIGINT");
    }
}
