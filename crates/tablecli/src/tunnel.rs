//! SSH tunnels: `ssh = "user@bastion"` on a connection forwards a local
//! port to the database's host and port through the system `ssh`
//! (`ssh -N -L`), so the user's own `~/.ssh/config`, keys and agent apply
//! and no SSH library ships in the binary.
//!
//! The tunnel lives as long as the connection: [`connect`] wraps the
//! adapter's connection, and dropping it stops `ssh`. [`close_all`] stops
//! every tunnel still running when tablecli exits, also those whose
//! connection a task still holds (a running statement, a signal).

use std::collections::BTreeMap;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, Weak};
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
    child: Arc<Mutex<Child>>,
    pub(crate) local_port: u16,
}

/// Every tunnel's process, for [`close_all`].
static RUNNING: Mutex<Vec<Weak<Mutex<Child>>>> = Mutex::new(Vec::new());

impl Tunnel {
    /// Takes charge of `child`, which is stopped when the tunnel is dropped
    /// or by [`close_all`].
    fn new(child: Child, local_port: u16) -> Self {
        let child = Arc::new(Mutex::new(child));
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|c| c.strong_count() > 0);
        running.push(Arc::downgrade(&child));
        Self { child, local_port }
    }

    /// The process's exit status, if it has finished.
    fn try_wait(&self) -> Option<std::process::ExitStatus> {
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        child.try_wait().ok().flatten()
    }
}

/// Stops every tunnel's process still running (on exit: a task may still
/// hold a connection, and its drop wouldn't run before the process ends).
pub(crate) fn close_all() {
    let running = std::mem::take(&mut *RUNNING.lock().unwrap_or_else(PoisonError::into_inner));
    for child in running.iter().filter_map(Weak::upgrade) {
        stop(&child);
    }
}

fn stop(child: &Mutex<Child>) {
    let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = child.kill();
    let _ = child.wait();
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
    let mut child = if cfg!(windows) {
        Command::new("cmd").args(["/C", &cmd]).spawn_quiet()
    } else {
        Command::new("sh").args(["-c", &cmd]).spawn_quiet()
    }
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
    fn spawn_quiet(&mut self) -> std::io::Result<Child> {
        self.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        stop(&self.child);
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
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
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

/// Connects with `adapter`, through a tunnel when `values` has an `ssh`
/// destination. Used for connecting and for the form's Test button.
pub(crate) async fn connect(
    adapter: &'static dyn Adapter,
    mut values: OptionValues,
    mut secrets: BTreeMap<String, SecretString>,
) -> Result<Arc<dyn Connection>, String> {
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
        let config =
            ConnectConfig::new(adapter.options(), values, secrets).map_err(|e| e.to_string())?;
        let inner = adapter.connect(config).await.map_err(|e| e.to_string())?;
        if keep.is_empty() {
            return Ok(inner);
        }
        return Ok(Arc::new(Tunneled { inner, _keep: keep }));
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
    let config =
        ConnectConfig::new(adapter.options(), values, secrets).map_err(|e| e.to_string())?;
    let inner = adapter.connect(config).await.map_err(|e| e.to_string())?;
    keep.push(tunnel);
    Ok(Arc::new(Tunneled { inner, _keep: keep }))
}

/// A connection and the processes it needs (ssh, a port-forward), which
/// stop when it is dropped.
struct Tunneled {
    inner: Arc<dyn Connection>,
    _keep: Vec<Tunnel>,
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
}
