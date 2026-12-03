//! SSH tunnels: `ssh = "user@bastion"` on a connection forwards a local
//! port to the database's host and port through the system `ssh`
//! (`ssh -N -L`), so the user's own `~/.ssh/config`, keys and agent apply
//! and no SSH library ships in the binary.
//!
//! The tunnel lives as long as the connection: [`connect`] wraps the
//! adapter's connection, and dropping it stops `ssh`. [`close_all`] stops
//! every tunnel still running when tablecli exits, also those whose
//! connection a task still holds (a running statement, a signal), and
//! [`close_all_now`] does it from the panic hook.
//!
//! On Unix each process (`ssh`, the shell running a before-connect
//! command) leads a process group of its own, and the whole group is
//! stopped: what it started (a pipeline's other commands, `ssh`'s
//! `ProxyCommand`) ends with it. It is asked first (`SIGTERM`), and
//! killed a moment later if still there. Elsewhere the process itself is
//! killed, as before.

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::time::{Duration, Instant};

use tablecli_core::secrecy::SecretString;
use tablecli_core::{
    Adapter, Canceller, CatalogEntry, ConnectConfig, Connection, ExecSummary, ObjectPath,
    OptionKind, OptionValues, RowSink, async_trait,
};

/// The option holding the SSH destination (`user@bastion`, or a `Host`
/// from `~/.ssh/config`).
pub(crate) const SSH_OPTION: &str = "ssh";

/// A command run before connecting (`kubectl port-forward …`), kept
/// running while connected; `{port}` in it is a free local port the
/// connection then uses.
pub(crate) const BEFORE_OPTION: &str = "before_connect";

/// How long `ssh` gets to log in and open the forward.
const OPEN_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a process asked to end gets before it is killed.
const STOP_GRACE: Duration = Duration::from_millis(500);

/// The same in the panic hook, where the crash report waits for it.
const CRASH_GRACE: Duration = Duration::from_millis(200);

/// Whether connections of `adapter` can go through a tunnel: it has a
/// `host` and a `port` option.
pub(crate) fn supports(adapter: &dyn Adapter) -> bool {
    let options = adapter.options();
    options.iter().any(|o| o.key == "host")
        && options
            .iter()
            .any(|o| o.key == "port" && matches!(o.kind, OptionKind::Port))
}

/// A running `ssh -N -L` process (or a before-connect command), stopped
/// when dropped.
#[derive(Debug)]
pub(crate) struct Tunnel {
    process: Arc<Process>,
    pub(crate) local_port: u16,
}

/// A process tablecli started and stops.
#[derive(Debug)]
struct Process {
    /// Its id; on Unix also the id of the process group it leads.
    id: u32,
    state: Mutex<State>,
}

#[derive(Debug)]
struct State {
    child: Child,
    stage: Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Running,
    /// Asked to end (`SIGTERM` to its group).
    Asked,
    /// Nothing left to stop: stopped, or it ended by itself before it was
    /// kept (a command like `docker compose up -d`, whose group is left
    /// alone: what it put in the background is meant to stay).
    Done,
}

/// Every tunnel's process, for [`close_all`].
static RUNNING: Mutex<Vec<Weak<Process>>> = Mutex::new(Vec::new());

impl Tunnel {
    /// Takes charge of `child`, which is stopped when the tunnel is dropped
    /// or by [`close_all`].
    fn new(child: Child, local_port: u16) -> Self {
        let process = Arc::new(Process {
            id: child.id(),
            state: Mutex::new(State {
                child,
                stage: Stage::Running,
            }),
        });
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|c| c.strong_count() > 0);
        running.push(Arc::downgrade(&process));
        Self {
            process,
            local_port,
        }
    }

    /// The process's exit status, if it has finished. It then counts as
    /// ended by itself: its group is not stopped.
    fn try_wait(&self) -> Option<std::process::ExitStatus> {
        let mut state = self.process.lock();
        let status = state.child.try_wait().ok().flatten();
        if status.is_some() {
            state.stage = Stage::Done;
        }
        status
    }
}

impl Process {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The state if nobody else holds it (the panic hook may run while
    /// another thread does, or on the thread that does).
    fn try_lock(&self) -> Option<MutexGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }
}

/// Stops every tunnel's process still running (on exit: a task may still
/// hold a connection, and its drop wouldn't run before the process ends).
/// All are asked at once and get the same grace.
pub(crate) fn close_all() {
    let running = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(PoisonError::into_inner));
    let processes: Vec<_> = running.iter().filter_map(Weak::upgrade).collect();
    for p in &processes {
        ask(p.id, &mut p.lock());
    }
    let deadline = Instant::now() + STOP_GRACE;
    for p in &processes {
        finish(p.id, &mut p.lock(), deadline);
    }
}

/// [`close_all`] for the panic hook: waits for no lock (the panicking
/// thread may hold one, or another thread that is never coming back), so
/// it can't hang, and panics nowhere. A process whose state another thread
/// holds (it is being stopped there) is signalled by its id.
pub(crate) fn close_all_now() {
    stop_now(&take_now(&RUNNING));
}

/// What `running` holds, taken without waiting more than a moment for its
/// lock (also when poisoned); nothing when it stays held.
fn take_now(running: &Mutex<Vec<Weak<Process>>>) -> Vec<Arc<Process>> {
    for _ in 0..50 {
        let taken = match running.try_lock() {
            Ok(mut r) => std::mem::take(&mut *r),
            Err(TryLockError::Poisoned(p)) => std::mem::take(&mut *p.into_inner()),
            // Held only for a push or a sweep: soon free, unless by this
            // thread, which then can't be helped.
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
        };
        return taken.iter().filter_map(Weak::upgrade).collect();
    }
    Vec::new()
}

/// Stops `processes` within [`CRASH_GRACE`], waiting for no lock.
fn stop_now(processes: &[Arc<Process>]) {
    for p in processes {
        match p.try_lock() {
            Some(mut state) => ask(p.id, &mut state),
            None => signal_group(p.id, Signal::Term),
        }
    }
    let deadline = Instant::now() + CRASH_GRACE;
    for p in processes {
        match p.try_lock() {
            Some(mut state) => finish(p.id, &mut state, deadline),
            None => {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                signal_group(p.id, Signal::Kill);
            }
        }
    }
}

/// Stops one process: asks, waits [`STOP_GRACE`] at most, kills.
fn stop(process: &Process) {
    let mut state = process.lock();
    ask(process.id, &mut state);
    finish(process.id, &mut state, Instant::now() + STOP_GRACE);
}

#[derive(Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

/// Asks a running process (its group) to end.
fn ask(id: u32, state: &mut State) {
    if state.stage == Stage::Running {
        signal_group(id, Signal::Term);
        state.stage = Stage::Asked;
    }
}

/// Waits until the process and its group have ended, until `deadline` at
/// most, then kills what is left and collects the process's exit.
fn finish(id: u32, state: &mut State, deadline: Instant) {
    if state.stage == Stage::Done {
        return;
    }
    // Nothing was asked where there are no groups: no point waiting.
    if cfg!(unix) {
        while !(state.child.try_wait().is_ok_and(|s| s.is_some()) && group_gone(id))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Until here the group's id was taken: by its leader, not yet
        // collected, or by the rest of the group, just seen. A group gone
        // in the instant since and its id given to a new one is the one
        // case this can't rule out.
        if !group_gone(id) {
            signal_group(id, Signal::Kill);
        }
    }
    let _ = state.child.kill();
    let _ = state.child.wait();
    state.stage = Stage::Done;
}

/// Sends `signal` to the process group `id` (Unix); a stopped member is
/// continued, so that it gets a `SIGTERM` now.
#[cfg(unix)]
fn signal_group(id: u32, signal: Signal) {
    use rustix::process::{Pid, Signal as S, kill_process_group};
    // `Pid::INIT` would mean every process there is: never a child's.
    let Some(pid) = i32::try_from(id)
        .ok()
        .and_then(Pid::from_raw)
        .filter(|p| *p != Pid::INIT)
    else {
        return;
    };
    match signal {
        Signal::Term => {
            let _ = kill_process_group(pid, S::TERM);
            let _ = kill_process_group(pid, S::CONT);
        }
        Signal::Kill => {
            let _ = kill_process_group(pid, S::KILL);
        }
    }
}

#[cfg(not(unix))]
fn signal_group(_id: u32, _signal: Signal) {}

/// Whether nothing is left in the process group `id` (always, where there
/// are no groups).
#[cfg(unix)]
fn group_gone(id: u32) -> bool {
    use rustix::process::{Pid, test_kill_process_group};
    i32::try_from(id)
        .ok()
        .and_then(Pid::from_raw)
        .is_none_or(|pid| test_kill_process_group(pid).is_err())
}

#[cfg(not(unix))]
fn group_gone(_id: u32) -> bool {
    true
}

/// Whether the child `id` is stopped: in a group of its own it is not the
/// terminal's foreground, and the system stops it when it reads from the
/// terminal (`SIGTTIN`) or changes its settings (`SIGTTOU`), as a prompt
/// for a password does. Only the child itself is seen, not what it runs.
/// Its exit is left to be collected by [`Child`].
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stopped_by_the_terminal(id: u32) -> bool {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let Some(pid) = i32::try_from(id).ok().and_then(Pid::from_raw) else {
        return false;
    };
    waitid(
        WaitId::Pid(pid),
        WaitIdOptions::STOPPED | WaitIdOptions::NOHANG,
    )
    .ok()
    .flatten()
    .is_some_and(|s| s.stopped())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn stopped_by_the_terminal(_id: u32) -> bool {
    false
}

/// Runs `cmd` through the shell and waits until `host:port` accepts
/// connections. `{port}` in `cmd` is replaced by a free local port, which
/// then replaces the address. Returns the process to keep (unless it
/// finished by itself, like `docker compose up -d`) and where to connect.
pub(crate) fn run_before(
    cmd: &str,
    host: &str,
    port: u16,
) -> Result<(Option<Tunnel>, String, u16), String> {
    let (cmd, host, port) = if cmd.contains("{port}") {
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|l| l.local_addr())
            .map_err(|e| format!("no free local port: {e}"))?
            .port();
        (
            cmd.replace("{port}", &free.to_string()),
            "127.0.0.1".to_owned(),
            free,
        )
    } else {
        (cmd.to_owned(), host.to_owned(), port)
    };
    let mut child = crate::shell::command(&cmd)
        .spawn_quiet()
        .map_err(|e| format!("could not run “{cmd}”: {e}"))?;
    let stderr = Arc::new(Mutex::new(String::new()));
    let pipe = child.stderr.take();
    // In charge from here, so that it is stopped however this ends.
    let tunnel = Tunnel::new(child, port);
    if let Some(mut pipe) = pipe {
        let stderr = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Ok(mut s) = stderr.lock()
                    && s.len() < 4096
                {
                    s.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
        });
    }
    let reachable = || {
        std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port))
            .ok()
            .and_then(|mut a| a.next())
            .is_some_and(|a| accepts(&a))
    };
    let started = Instant::now();
    loop {
        if let Some(status) = tunnel.try_wait() {
            if status.success() && reachable() {
                return Ok((None, host, port));
            }
            std::thread::sleep(Duration::from_millis(50));
            let said = stderr.lock().map(|s| s.clone()).unwrap_or_default();
            let reason = said
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map_or_else(|| status.to_string(), |l| l.trim().to_owned());
            return Err(format!("“{cmd}”: {reason}"));
        }
        if stopped_by_the_terminal(tunnel.process.id) {
            // Dropping the tunnel stops the command.
            return Err(format!(
                "“{cmd}” wants to read from the terminal: a command run before connecting \
                 can't ask anything"
            ));
        }
        if reachable() {
            tracing::info!(port, "before-connect command ready");
            return Ok((Some(tunnel), host, port));
        }
        if started.elapsed() > OPEN_TIMEOUT {
            // Dropping the tunnel stops the command.
            return Err(format!(
                "“{cmd}”: {host}:{port} didn't open within {}s",
                OPEN_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

trait SpawnQuiet {
    fn spawn_quiet(&mut self) -> std::io::Result<Child>;
}

impl SpawnQuiet for Command {
    /// Starts the command without the terminal (stderr is collected for
    /// the error message), on Unix in a process group of its own, so that
    /// it can be stopped with everything it starts.
    fn spawn_quiet(&mut self) -> std::io::Result<Child> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(self, 0);
        self.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        stop(&self.process);
    }
}

/// Checks a destination before it reaches the command line: no option
/// injection (`-oProxyCommand=…`), no spaces.
fn check_destination(dest: &str) -> Result<(), String> {
    if dest.is_empty()
        || dest.starts_with('-')
        || dest.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!("invalid SSH destination “{dest}”"));
    }
    Ok(())
}

/// The `ssh` arguments forwarding `local_port` to `host:port` via `dest`.
fn ssh_args(dest: &str, local_port: u16, host: &str, port: u16) -> Vec<String> {
    // IPv6 literals need brackets in -L.
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    [
        "-N",
        "-L",
        &format!("127.0.0.1:{local_port}:{host}:{port}"),
        // Fail instead of running without the forward.
        "-o",
        "ExitOnForwardFailure=yes",
        // tablecli owns the terminal: no password or host-key prompts.
        // Keys and the agent work; new hosts must be known already.
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=30",
        "--",
        dest,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Whether something takes connections at `addr`.
fn accepts(addr: &SocketAddr) -> bool {
    TcpStream::connect_timeout(addr, Duration::from_millis(200)).is_ok_and(|s| !to_itself(&s))
}

/// Whether a connection's two ends are the same socket. A connection to a
/// local port nothing listens on can be given that very port as its own
/// (the ports of tunnels are in the range the system hands out to outgoing
/// connections, on macOS in order), and TCP then connects it to itself:
/// "connected", with nobody there.
fn to_itself(stream: &TcpStream) -> bool {
    matches!((stream.local_addr(), stream.peer_addr()), (Ok(here), Ok(there)) if here == there)
}

/// Starts `ssh` and waits until the local port accepts connections.
/// Blocking: call from `spawn_blocking`.
pub(crate) fn open(dest: &str, host: &str, port: u16) -> Result<Tunnel, String> {
    check_destination(dest)?;
    // A free port: bind to 0, read it, release it for ssh.
    let local_port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("no free local port for the tunnel: {e}"))?
        .port();
    let mut child = Command::new("ssh")
        .args(ssh_args(dest, local_port, host, port))
        .spawn_quiet()
        .map_err(|e| format!("could not start ssh: {e}"))?;
    // Collect stderr for the error message (and so ssh never blocks on it).
    let stderr = Arc::new(Mutex::new(String::new()));
    if let Some(mut pipe) = child.stderr.take() {
        let stderr = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                tracing::debug!(target: "ssh", "{}", text.trim_end());
                if let Ok(mut s) = stderr.lock()
                    && s.len() < 4096
                {
                    s.push_str(&text);
                }
            }
        });
    }
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, local_port));
    let started = Instant::now();
    let tunnel = Tunnel::new(child, local_port);
    loop {
        if let Some(status) = tunnel.try_wait() {
            // Give the reader a moment to collect the last words.
            std::thread::sleep(Duration::from_millis(50));
            let said = stderr.lock().map(|s| s.clone()).unwrap_or_default();
            let reason = said
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map_or_else(|| status.to_string(), |l| l.trim().to_owned());
            return Err(format!("ssh {dest}: {reason}"));
        }
        if accepts(&addr) {
            tracing::info!(dest, local_port, "ssh tunnel open");
            return Ok(tunnel);
        }
        if started.elapsed() > OPEN_TIMEOUT {
            return Err(format!(
                "ssh {dest}: no tunnel after {}s",
                OPEN_TIMEOUT.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What opening another connection like an open one takes (the
/// dashboard's, ADR 0020): the settings as they were used (`${env:…}`
/// read, the tunnel's local address in place of the server's), the
/// secrets it was opened with, and the tunnel and before-connect
/// processes it goes through. So a second connection runs no command
/// again, asks no keychain or password command again, and goes through
/// the same tunnel.
pub(crate) struct Again {
    adapter: &'static dyn Adapter,
    values: OptionValues,
    secrets: BTreeMap<String, SecretString>,
    /// The first connection's processes, held by it, not here: once it is
    /// closed they stop, and the way to its server is gone.
    keep: Option<Weak<Vec<Tunnel>>>,
}

impl std::fmt::Debug for Again {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // No values or secrets: a password may be in either.
        f.debug_struct("Again")
            .field("adapter", &self.adapter.info().id)
            .finish_non_exhaustive()
    }
}

impl Again {
    /// Opens another connection, through the same tunnel.
    pub(crate) async fn connect(&self) -> Result<Arc<dyn Connection>, String> {
        let keep = match &self.keep {
            None => None,
            Some(weak) => Some(
                weak.upgrade()
                    .ok_or("its connection was closed, and its tunnel with it")?,
            ),
        };
        let secrets = crate::connections::clone_secrets(&self.secrets);
        let config = ConnectConfig::new(self.adapter.options(), self.values.clone(), secrets)
            .map_err(|e| e.to_string())?;
        let inner = self
            .adapter
            .connect(config)
            .await
            .map_err(|e| e.to_string())?;
        Ok(match keep {
            None => inner,
            Some(keep) => Arc::new(Tunneled { inner, _keep: keep }),
        })
    }
}

/// Connects with `adapter`, through a tunnel when `values` has an `ssh`
/// destination. Used for connecting and for the form's Test button.
pub(crate) async fn connect(
    adapter: &'static dyn Adapter,
    values: OptionValues,
    secrets: BTreeMap<String, SecretString>,
) -> Result<Arc<dyn Connection>, String> {
    connect_again(adapter, values, secrets)
        .await
        .map(|(conn, _)| conn)
}

/// [`connect`], also returning how to open another connection like it.
pub(crate) async fn connect_again(
    adapter: &'static dyn Adapter,
    mut values: OptionValues,
    mut secrets: BTreeMap<String, SecretString>,
) -> Result<(Arc<dyn Connection>, Again), String> {
    // `${env:NAME}` in any setting (also for the form's Test button).
    crate::connections::interpolate_all(&mut values, &mut secrets)?;
    // A command to run first (port-forward, VPN, `docker compose up -d`).
    let mut keep = Vec::new();
    if let Some(cmd) = values
        .remove(BEFORE_OPTION)
        .map(|c| c.trim().to_owned())
        .filter(|c| !c.is_empty())
    {
        if !supports(adapter) {
            return Err(format!(
                "{} connections can't run a command before connecting",
                adapter.info().name
            ));
        }
        let config = ConnectConfig::new(adapter.options(), values.clone(), BTreeMap::new())
            .map_err(|e| e.to_string())?;
        let host = config.get("host").unwrap_or("localhost").to_owned();
        let port: u16 = config
            .parse("port")
            .map_err(|e| e.to_string())?
            .ok_or("running a command before connecting needs the database's port")?;
        let (process, host, port) =
            tokio::task::spawn_blocking(move || run_before(&cmd, &host, port))
                .await
                .map_err(|e| e.to_string())??;
        values.insert("host".into(), host);
        values.insert("port".into(), port.to_string());
        keep.extend(process);
    }
    let dest = values
        .remove(SSH_OPTION)
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty());
    let Some(dest) = dest else {
        return connect_with(adapter, values, secrets, keep).await;
    };
    if !supports(adapter) {
        return Err(format!(
            "{} connections can't use an SSH tunnel",
            adapter.info().name
        ));
    }
    // Defaults (host, port) come from the adapter's options.
    let config = ConnectConfig::new(adapter.options(), values, BTreeMap::new())
        .map_err(|e| e.to_string())?;
    let host = config.get("host").unwrap_or("localhost").to_owned();
    if host.starts_with('/') {
        return Err("an SSH tunnel needs a host name, not a socket path".into());
    }
    let port: u16 = config
        .parse("port")
        .map_err(|e| e.to_string())?
        .ok_or("an SSH tunnel needs the database's port")?;
    let mut values = config.values().clone();
    let tunnel = tokio::task::spawn_blocking(move || open(&dest, &host, port))
        .await
        .map_err(|e| e.to_string())??;
    values.insert("host".into(), "127.0.0.1".into());
    values.insert("port".into(), tunnel.local_port.to_string());
    keep.push(tunnel);
    connect_with(adapter, values, secrets, keep).await
}

/// Connects with the settings as they are to be used, wrapping the
/// connection with the processes it needs, and keeps what connecting
/// again takes.
async fn connect_with(
    adapter: &'static dyn Adapter,
    values: OptionValues,
    secrets: BTreeMap<String, SecretString>,
    keep: Vec<Tunnel>,
) -> Result<(Arc<dyn Connection>, Again), String> {
    let kept = crate::connections::clone_secrets(&secrets);
    let config = ConnectConfig::new(adapter.options(), values.clone(), secrets)
        .map_err(|e| e.to_string())?;
    let inner = adapter.connect(config).await.map_err(|e| e.to_string())?;
    let mut again = Again {
        adapter,
        values,
        secrets: kept,
        keep: None,
    };
    if keep.is_empty() {
        return Ok((inner, again));
    }
    let keep = Arc::new(keep);
    again.keep = Some(Arc::downgrade(&keep));
    Ok((Arc::new(Tunneled { inner, _keep: keep }), again))
}

/// A connection and the processes it needs (ssh, a port-forward), which
/// stop when the last connection holding them is dropped.
struct Tunneled {
    inner: Arc<dyn Connection>,
    _keep: Arc<Vec<Tunnel>>,
}

impl std::fmt::Debug for Tunneled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} (ssh tunnel)", self.inner)
    }
}

#[async_trait]
impl Connection for Tunneled {
    async fn execute(&self, sql: &str, sink: RowSink) -> tablecli_core::Result<ExecSummary> {
        self.inner.execute(sql, sink).await
    }

    async fn children(&self, parent: &ObjectPath) -> tablecli_core::Result<Vec<CatalogEntry>> {
        self.inner.children(parent).await
    }

    async fn ddl(&self, path: &ObjectPath) -> tablecli_core::Result<Option<String>> {
        self.inner.ddl(path).await
    }

    async fn plan(&self, sql: &str, analyze: bool) -> tablecli_core::Result<Option<Vec<String>>> {
        self.inner.plan(sql, analyze).await
    }

    async fn dashboard(
        &self,
    ) -> tablecli_core::Result<Option<tablecli_core::dashboard::Dashboard>> {
        self.inner.dashboard().await
    }

    fn canceller(&self) -> Option<Canceller> {
        self.inner.canceller()
    }

    fn transport(&self) -> Option<tablecli_core::Transport> {
        self.inner.transport()
    }

    async fn close(&self) -> tablecli_core::Result<()> {
        self.inner.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket connected to its own address: TCP does that if asked to,
    /// and the system now and then asks without being told (see
    /// [`to_itself`]). On `::1` first: macOS refuses it on IPv4. `None`
    /// where neither is to be had.
    #[cfg(unix)]
    async fn connected_to_itself() -> Option<TcpStream> {
        use std::net::Ipv6Addr;
        use tokio::net::TcpSocket;
        for (own, socket) in [
            (
                SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
                TcpSocket::new_v6(),
            ),
            (
                SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                TcpSocket::new_v4(),
            ),
        ] {
            let Ok(socket) = socket else { continue };
            if socket.bind(own).is_err() {
                continue;
            }
            let Ok(own) = socket.local_addr() else {
                continue;
            };
            if let Ok(stream) = socket.connect(own).await {
                return stream.into_std().ok();
            }
        }
        None
    }

    /// A connection to itself is told apart from one somebody took, and a
    /// port is open only when somebody takes the connection.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_connection_to_itself_is_not_an_open_port() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let addr = listener.local_addr().expect("address");
        let taken = TcpStream::connect(addr).expect("connects");
        assert!(!to_itself(&taken));
        assert!(accepts(&addr));
        drop((taken, listener));
        // A process another test starts at the moment the listener is made
        // can be given it (on macOS a new socket is marked not to be
        // inherited a moment after it is made) and keeps it while it runs.
        let deadline = Instant::now() + Duration::from_secs(5);
        while accepts(&addr) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!accepts(&addr), "nobody listens any more");

        let Some(alone) = connected_to_itself().await else {
            eprintln!("skipping: no socket can be connected to itself here");
            return;
        };
        assert_eq!(alone.peer_addr().ok(), alone.local_addr().ok());
        assert!(to_itself(&alone));
    }

    #[test]
    fn destinations_cannot_inject_options() {
        assert!(check_destination("user@bastion").is_ok());
        assert!(check_destination("prod-jump").is_ok());
        assert!(check_destination("-oProxyCommand=evil").is_err());
        assert!(check_destination("a b").is_err());
        assert!(check_destination("").is_err());
    }

    #[test]
    fn args_forward_to_the_database() {
        let args = ssh_args("me@jump", 40000, "db.internal", 5432);
        assert!(args.contains(&"127.0.0.1:40000:db.internal:5432".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("me@jump"));
        assert_eq!(args[args.len() - 2], "--");
        let v6 = ssh_args("j", 1, "::1", 3306);
        assert!(v6.contains(&"127.0.0.1:1:[::1]:3306".to_owned()));
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_and_not_sqlite() {
        assert!(supports(crate::registry::by_id("postgres").expect("pg")));
        #[cfg(feature = "sqlite")]
        assert!(!supports(crate::registry::by_id("sqlite").expect("sqlite")));
    }

    /// Through a real tunnel: `TABLECLI_TEST_SSH` is a destination the
    /// system `ssh` reaches without prompting; the test Postgres
    /// (`crate::testdb`) must be reachable from there. Closing the connection
    /// stops ssh.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn postgres_through_a_tunnel() {
        let Ok(dest) = std::env::var("TABLECLI_TEST_SSH") else {
            return;
        };
        let Some(db) = tablecli_testdb::postgres().await else {
            return;
        };
        let url = db.url.clone();
        let adapter = crate::registry::by_id("postgres").expect("pg");
        let mut parsed = adapter.parse_target(&url).expect("url");
        parsed.values.insert(SSH_OPTION.into(), dest);
        let conn = connect(adapter, parsed.values, parsed.secrets)
            .await
            .expect("connects through the tunnel");
        let (sink, mut rx) = tablecli_core::RowSink::channel(None);
        conn.execute("select inet_client_addr() is not null or true", sink)
            .await
            .expect("query");
        let mut got = false;
        while let Some(ev) = rx.recv().await {
            got |= matches!(ev, tablecli_core::ResultEvent::Rows(_));
        }
        assert!(got);
        drop(conn);

        // The tunnel itself: its port answers while ssh runs, not after.
        let tunnel = tokio::task::spawn_blocking(|| open("tunneltest-unused", "x", 1));
        assert!(tunnel.await.expect("join").is_err(), "unknown host fails");
        let dest = std::env::var("TABLECLI_TEST_SSH").expect("set");
        let port: u16 = url
            .rsplit(':')
            .next()
            .and_then(|p| p.split('/').next())
            .and_then(|p| p.parse().ok())
            .unwrap_or(5432);
        let tunnel = tokio::task::spawn_blocking(move || open(&dest, "127.0.0.1", port))
            .await
            .expect("join")
            .expect("opens");
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, tunnel.local_port));
        assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_ok());
        drop(tunnel);
        assert!(
            TcpStream::connect_timeout(&addr, Duration::from_secs(1)).is_err(),
            "ssh stopped with the tunnel"
        );

        let bad = adapter.parse_target(&url).expect("url");
        let mut values = bad.values;
        values.insert(SSH_OPTION.into(), "-oProxyCommand=x".into());
        let err = connect(adapter, values, bad.secrets)
            .await
            .expect_err("refused");
        assert!(err.contains("invalid SSH destination"), "{err}");
    }

    /// A command that opens a port (here a tiny listener) is waited for,
    /// kept running while connected, and stopped after.
    #[cfg(unix)]
    #[test]
    fn runs_a_command_before_connecting() {
        // `nc -l` listens on {port} until killed.
        let (keep, host, port) = match run_before("exec nc -l 127.0.0.1 {port}", "db", 5432) {
            Ok(r) => r,
            // Some systems lack `nc`: nothing to test there.
            Err(e) if e.contains("not found") || e.contains("didn't open") => return,
            Err(e) => panic!("{e}"),
        };
        assert_eq!(host, "127.0.0.1");
        assert_ne!(port, 5432, "the free port replaces the address");
        let tunnel = keep.expect("still running");
        drop(tunnel);
        // A failing command reports why.
        let err = run_before("echo nope >&2; exit 3", "127.0.0.1", 1).expect_err("fails");
        assert!(err.contains("nope"), "{err}");
    }

    /// The panic hook's stop waits for no lock: not for the list of
    /// processes held by the thread that panicked (or poisoned), nor for a
    /// process another thread is stopping, which is signalled by its id.
    #[cfg(unix)]
    #[test]
    fn stopping_from_the_panic_hook_waits_for_no_lock() {
        let list: Mutex<Vec<Weak<Process>>> = Mutex::new(Vec::new());
        let held = list.lock().expect("not poisoned");
        let started = Instant::now();
        assert!(take_now(&list).is_empty());
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(held);

        let spawn = || {
            let child = Command::new("sh")
                .args(["-c", "sleep 300 | sleep 300"])
                .spawn_quiet()
                .expect("sh runs");
            let id = child.id();
            Arc::new(Process {
                id,
                state: Mutex::new(State {
                    child,
                    stage: Stage::Running,
                }),
            })
        };
        let free = spawn();
        let busy = spawn();
        // Poisoned by a panic while held: still taken.
        let _ = std::panic::catch_unwind(|| {
            let mut l = list.lock().expect("not poisoned");
            l.push(Arc::downgrade(&free));
            l.push(Arc::downgrade(&busy));
            panic!("poisons the list");
        });
        assert!(list.is_poisoned());
        let taken = take_now(&list);
        assert_eq!(taken.len(), 2);

        let state = busy.lock();
        let started = Instant::now();
        stop_now(&taken);
        assert!(started.elapsed() < Duration::from_secs(2));
        // Killed, the group's last members are collected by the system, a
        // moment later on a busy machine.
        let gone = |id| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !group_gone(id) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            group_gone(id)
        };
        assert!(gone(free.id), "the free one is stopped");
        assert_eq!(free.lock().stage, Stage::Done);
        // The busy one was killed by its id; its leader waits to be
        // collected by whoever holds it.
        drop(state);
        let mut state = busy.lock();
        assert!(state.child.wait().is_ok());
        assert!(gone(busy.id), "the busy one is stopped too");
    }

    /// A command seen to end by itself (one that is then not kept, like
    /// `docker compose up -d`) is not stopped: what it put in the
    /// background stays, as before.
    #[cfg(unix)]
    #[test]
    fn a_command_that_ended_by_itself_keeps_its_background() {
        let dir =
            std::env::temp_dir().join(format!("tablecli-before-ended-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("pids");
        let cmd = format!(
            "sh -c 'echo $$ >> {}; exec sleep 300' >/dev/null 2>&1 & exit 0",
            file.display()
        );
        let child = Command::new("sh")
            .args(["-c", &cmd])
            .spawn_quiet()
            .expect("sh runs");
        let tunnel = Tunnel::new(child, 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        while (tunnel.try_wait().is_none() || pids_in(&file).is_empty())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(tunnel);
        let pids = pids_in(&file);
        let stayed = pids.len() == 1 && still_there(pids[0], Duration::from_millis(300));
        for pid in &pids {
            let _ = rustix::process::kill_process(*pid, rustix::process::Signal::KILL);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(stayed, "{pids:?}");
    }

    /// A command the system stops, as it stops one that reads from the
    /// terminal from outside the foreground (`SIGTTIN`), is reported at
    /// once rather than waited for, and stopped.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_command_stopped_by_the_terminal_is_reported_at_once() {
        let started = Instant::now();
        // Port 1 on this machine: nothing answers there.
        let err = run_before("kill -TTIN $$; exit 0", "127.0.0.1", 1).expect_err("stopped");
        assert!(err.contains("wants to read from the terminal"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// The processes a test's command wrote to `file`, one per line.
    #[cfg(unix)]
    fn pids_in(file: &std::path::Path) -> Vec<rustix::process::Pid> {
        std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .filter_map(rustix::process::Pid::from_raw)
            .collect()
    }

    /// Whether process `pid` is still there within `limit` (an orphan's
    /// end is collected by the system, not at once).
    #[cfg(unix)]
    fn still_there(pid: rustix::process::Pid, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while rustix::process::test_kill_process(pid).is_ok() {
            if Instant::now() > deadline {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// A command that starts more than one process (a pipeline, `a && b`,
    /// a child in the background): stopping it stops all of them, not the
    /// shell alone, whose children would otherwise keep running (and keep
    /// their port).
    #[cfg(unix)]
    #[test]
    fn stopping_a_command_stops_what_it_started() {
        // Something takes connections at the address, so the command is
        // kept running as soon as it has started its processes.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("address").port();
        let dir =
            std::env::temp_dir().join(format!("tablecli-before-group-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Each `sleep` says which process it is before it starts.
        let file = dir.join("pids");
        let sleeper = format!("sh -c 'echo $$ >> {}; exec sleep 300'", file.display());
        let mut failed = Vec::new();
        for (cmd, started) in [
            (format!("{sleeper} | {sleeper}"), 2),
            (format!("true && {sleeper} && true"), 1),
            (format!("{sleeper} & {sleeper}; wait"), 2),
            // Asked to end, a shell that ignores it is killed.
            (format!("trap '' TERM; {sleeper} & wait; wait"), 1),
        ] {
            let _ = std::fs::remove_file(&file);
            let (keep, _, _) = run_before(&cmd, "127.0.0.1", port).expect("runs");
            let tunnel = keep.expect("still running");
            let deadline = Instant::now() + Duration::from_secs(10);
            while pids_in(&file).len() < started && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            let pids = pids_in(&file);
            assert_eq!(pids.len(), started, "{cmd}: not started");
            drop(tunnel);
            let left: Vec<_> = pids
                .into_iter()
                .filter(|p| still_there(*p, Duration::from_secs(3)))
                .collect();
            // Nothing is left behind, also when the test fails.
            for pid in &left {
                let _ = rustix::process::kill_process(*pid, rustix::process::Signal::KILL);
            }
            if !left.is_empty() {
                failed.push(format!("{cmd}: still running: {left:?}"));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failed.is_empty(), "{failed:#?}");
    }
}
