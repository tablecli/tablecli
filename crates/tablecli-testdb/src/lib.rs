//! Real database servers for integration tests.
//!
//! Each function returns a [`TestDb`] with a URL to connect to, or `None`
//! when the test should be skipped:
//!
//! 1. If the server's `TABLECLI_TEST_*` variable is set (for example
//!    `TABLECLI_TEST_POSTGRES_URL`), that server is used.
//! 2. Otherwise a throwaway container is started with
//!    [testcontainers](https://docs.rs/testcontainers) and removed when the
//!    `TestDb` is dropped.
//!
//! `TABLECLI_TEST_CONTAINERS` controls step 2: unset means "if Docker is
//! running" (skipped otherwise), `0` turns containers off, and `1` makes them
//! required, so CI fails instead of silently skipping.
//!
//! Also [`write_executable`], for tests that write a program and run it.

#[cfg(unix)]
mod executable;
#[cfg(unix)]
pub use executable::write_executable;

use std::future::Future;
use std::time::Duration;

use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

/// A server for one test. Keep it alive for as long as the test connects.
#[derive(Debug)]
pub struct TestDb {
    /// Where to connect, in the adapter's URL syntax.
    pub url: String,
    _container: Option<ContainerAsync<GenericImage>>,
    /// The server a proxy container forwards to ([`pgbouncer`]), kept
    /// running as long as the proxy.
    _upstream: Option<Box<TestDb>>,
}

impl TestDb {
    /// Runs `cmd` inside the server's container (the image's own tools,
    /// such as `mongoimport`) and returns what it printed on stdout.
    /// `None` when the server isn't a container this test started (a URL
    /// from the environment); panics if the command fails.
    pub async fn exec(&self, cmd: &[&str]) -> Option<String> {
        let container = self._container.as_ref()?;
        let mut result = container
            .exec(testcontainers::core::ExecCommand::new(
                cmd.iter().map(|s| (*s).to_owned()),
            ))
            .await
            .unwrap_or_else(|e| panic!("could not run {cmd:?} in the container: {e}"));
        let out = result.stdout_to_vec().await.unwrap_or_default();
        let err = result.stderr_to_vec().await.unwrap_or_default();
        // Known once Docker has seen the process end, a moment after its
        // output closes.
        let mut code = None;
        for _ in 0..100 {
            code = result.exit_code().await.ok().flatten();
            if code.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            code,
            Some(0),
            "{cmd:?} failed in the container: {}",
            String::from_utf8_lossy(&err)
        );
        Some(String::from_utf8_lossy(&out).into_owned())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Off,
    Auto,
    Required,
}

fn mode() -> Mode {
    match std::env::var("TABLECLI_TEST_CONTAINERS").as_deref() {
        Ok("0" | "false" | "off") => Mode::Off,
        Ok("1" | "true" | "required") => Mode::Required,
        _ => Mode::Auto,
    }
}

fn from_env(var: &str) -> Option<TestDb> {
    std::env::var(var).ok().map(|url| TestDb {
        url,
        _container: None,
        _upstream: None,
    })
}

async fn start(
    what: &str,
    var: &str,
    image: impl Into<testcontainers::ContainerRequest<GenericImage>>,
    port: u16,
) -> Option<(ContainerAsync<GenericImage>, String, u16)> {
    let mode = mode();
    if mode == Mode::Off {
        eprintln!("skipping: {var} is not set and TABLECLI_TEST_CONTAINERS=0");
        return None;
    }
    let started = async {
        let c = image.into().start().await?;
        let host = ipv4_host(c.get_host().await?.to_string());
        let port = c.get_host_port_ipv4(port.tcp()).await?;
        Ok::<_, testcontainers::TestcontainersError>((c, host, port))
    }
    .await;
    match started {
        Ok(started) => Some(started),
        Err(e) if mode == Mode::Required => panic!("could not start {what} in Docker: {e}"),
        Err(e) => {
            eprintln!("skipping: {var} is not set and Docker is unavailable ({e})");
            None
        }
    }
}

/// `localhost` as the IPv4 address the port is published on. The name
/// means `::1` first, where nothing listens, and the port is one the
/// system also hands out to outgoing connections: about once in 16,000 a
/// connection there gets the port it is connecting to as its own, and
/// connects to itself (TCP allows it). The driver then waits for ever for
/// a server's answer to its own greeting, and the test with it.
fn ipv4_host(host: String) -> String {
    if host == "localhost" {
        "127.0.0.1".to_owned()
    } else {
        host
    }
}

/// Postgres 17, or the image in `TABLECLI_TEST_POSTGRES_IMAGE` (for
/// example `postgres:15-alpine`). `TABLECLI_TEST_POSTGRES_URL` to use your
/// own server.
pub async fn postgres() -> Option<TestDb> {
    postgres_with(&[]).await
}

/// [`postgres`], its server started with `settings` (`-c name=value`
/// each, for example `shared_preload_libraries=pg_stat_statements`). A
/// server of your own (`TABLECLI_TEST_POSTGRES_URL`) is used as it is.
pub async fn postgres_with(settings: &[&str]) -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_POSTGRES_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    let spec = std::env::var("TABLECLI_TEST_POSTGRES_IMAGE")
        .unwrap_or_else(|_| "postgres:17-alpine".into());
    let (name, tag) = spec.split_once(':').unwrap_or((spec.as_str(), "latest"));
    let mut cmd = vec!["postgres".to_owned()];
    for s in settings {
        cmd.push("-c".into());
        cmd.push((*s).to_owned());
    }
    // The image starts a temporary server (logging to stdout) to run its
    // init scripts, then the real one (logging to stderr).
    let ready = "database system is ready to accept connections";
    let image = GenericImage::new(name, tag)
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::message_on_stdout(ready))
        .with_wait_for(WaitFor::message_on_stderr(ready))
        .with_env_var("POSTGRES_USER", "tablecli")
        .with_env_var("POSTGRES_PASSWORD", "tablecli")
        .with_env_var("POSTGRES_DB", "tablecli_test")
        .with_cmd(cmd);
    let (c, host, port) = start("Postgres", VAR, image, 5432).await?;
    Some(TestDb {
        url: format!("postgres://tablecli:tablecli@{host}:{port}/tablecli_test?sslmode=disable"),
        _container: Some(c),
        _upstream: None,
    })
}

/// PgBouncer in transaction pooling mode with protocol-level prepared
/// statements (`max_prepared_statements`), as hosted poolers run it, in
/// front of a [`postgres`] container of its own. The URL is PgBouncer's.
/// `TABLECLI_TEST_PGBOUNCER_URL` to use your own pooler; skipped when
/// Postgres itself comes from `TABLECLI_TEST_POSTGRES_URL` (there is no
/// container to put PgBouncer in front of).
pub async fn pgbouncer() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_PGBOUNCER_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    let upstream = postgres().await?;
    let Some(pg) = upstream._container.as_ref() else {
        eprintln!("skipping: {VAR} is not set and Postgres is not a container started here");
        return None;
    };
    // Containers on Docker's default network reach each other by address.
    let pg_host = match pg.get_bridge_ip_address().await {
        Ok(ip) => ip.to_string(),
        Err(e) if mode() == Mode::Required => {
            panic!("could not find the Postgres container's address: {e}")
        }
        Err(e) => {
            eprintln!("skipping: {VAR} is not set and the Postgres container has no address ({e})");
            return None;
        }
    };
    // The image writes its configuration from these. One server connection
    // (`DEFAULT_POOL_SIZE`), so every transaction of a test lands on the
    // same one, as it would on a quiet pooler.
    let image = GenericImage::new("edoburu/pgbouncer", "latest")
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::message_on_stderr("process up"))
        .with_env_var("DB_HOST", pg_host)
        .with_env_var("DB_USER", "tablecli")
        .with_env_var("DB_PASSWORD", "tablecli")
        .with_env_var("AUTH_TYPE", "scram-sha-256")
        .with_env_var("POOL_MODE", "transaction")
        .with_env_var("MAX_PREPARED_STATEMENTS", "200")
        .with_env_var("DEFAULT_POOL_SIZE", "1");
    let (c, host, port) = start("PgBouncer", VAR, image, 5432).await?;
    Some(TestDb {
        url: format!("postgres://tablecli:tablecli@{host}:{port}/tablecli_test?sslmode=disable"),
        _container: Some(c),
        _upstream: Some(Box::new(upstream)),
    })
}

/// MySQL 8.4, or the image in `TABLECLI_TEST_MYSQL_IMAGE` (for example
/// `mariadb:11`). `TABLECLI_TEST_MYSQL_URL` to use your own server.
pub async fn mysql() -> Option<TestDb> {
    mysql_with(&[]).await
}

/// [`mysql`], its server started with `options` (each a server option,
/// for example `--performance-schema=OFF`: both images pass options to
/// the server). A server of your own (`TABLECLI_TEST_MYSQL_URL`) is used
/// as it is.
pub async fn mysql_with(options: &[&str]) -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_MYSQL_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    let spec = std::env::var("TABLECLI_TEST_MYSQL_IMAGE").unwrap_or_else(|_| "mysql:8.4".into());
    let (name, tag) = spec.split_once(':').unwrap_or((spec.as_str(), "latest"));
    // Both print "port: 3306  <distribution>" once the real server is up
    // (the init server listens on port 0).
    let image = GenericImage::new(name, tag)
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::message_on_stderr("port: 3306  "))
        .with_env_var("MYSQL_ROOT_PASSWORD", "tablecli")
        .with_env_var("MARIADB_ROOT_PASSWORD", "tablecli");
    // Without options the image's own command (the server) is kept.
    let image = if options.is_empty() {
        image
    } else {
        image.with_cmd(options.iter().map(|o| (*o).to_owned()))
    };
    let (c, host, port) = start("MySQL", VAR, image, 3306).await?;
    Some(TestDb {
        url: format!("mysql://root:tablecli@{host}:{port}/mysql?tls=disable"),
        _container: Some(c),
        _upstream: None,
    })
}

/// DynamoDB Local (`TABLECLI_TEST_DYNAMODB_ENDPOINT` to use your own). The
/// URL is the HTTP endpoint.
pub async fn dynamodb() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_DYNAMODB_ENDPOINT";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    let image = GenericImage::new("amazon/dynamodb-local", "latest")
        .with_exposed_port(8000.tcp())
        .with_wait_for(WaitFor::message_on_stdout("CorsParams"));
    let (c, host, port) = start("DynamoDB Local", VAR, image, 8000).await?;
    Some(TestDb {
        url: format!("http://{host}:{port}"),
        _container: Some(c),
        _upstream: None,
    })
}

/// An S3-compatible store: SeaweedFS's S3 gateway, which accepts any
/// credentials (`TABLECLI_TEST_S3_ENDPOINT` to use your own). The URL is
/// the HTTP endpoint; tests create their buckets.
pub async fn s3() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_S3_ENDPOINT";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    let image = GenericImage::new("chrislusf/seaweedfs", "latest")
        .with_exposed_port(8333.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Start Seaweed S3 API Server"))
        .with_cmd(["server", "-s3"]);
    let (c, host, port) = start("SeaweedFS (S3)", VAR, image, 8333).await?;
    Some(TestDb {
        url: format!("http://{host}:{port}"),
        _container: Some(c),
        _upstream: None,
    })
}

/// ClickHouse over HTTP (`TABLECLI_TEST_CLICKHOUSE_URL` to use your own).
pub async fn clickhouse() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_CLICKHOUSE_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    clickhouse_container(VAR, None).await
}

/// The configuration that makes a single ClickHouse server replicate: the
/// embedded ClickHouse Keeper (one member, itself), the server's Keeper
/// client pointed at it, and macros and default paths so that
/// `ENGINE = ReplicatedMergeTree` needs no arguments.
const CLICKHOUSE_KEEPER_XML: &str = "<clickhouse>
    <keeper_server>
        <tcp_port>9181</tcp_port>
        <server_id>1</server_id>
        <log_storage_path>/var/lib/clickhouse/coordination/log</log_storage_path>
        <snapshot_storage_path>/var/lib/clickhouse/coordination/snapshots</snapshot_storage_path>
        <raft_configuration>
            <server>
                <id>1</id>
                <hostname>127.0.0.1</hostname>
                <port>9234</port>
            </server>
        </raft_configuration>
    </keeper_server>
    <zookeeper>
        <node>
            <host>127.0.0.1</host>
            <port>9181</port>
        </node>
    </zookeeper>
    <macros>
        <shard>01</shard>
        <replica>replica_1</replica>
    </macros>
    <default_replica_path>/clickhouse/tables/{database}/{table}</default_replica_path>
    <default_replica_name>{replica}</default_replica_name>
</clickhouse>
";

/// [`clickhouse`] as one node that replicates: the embedded ClickHouse
/// Keeper runs in the server, so `ReplicatedMergeTree` tables work, each
/// with one replica. Keeper may take a moment after start to accept a
/// replicated table (see [`eventually`]).
/// `TABLECLI_TEST_CLICKHOUSE_KEEPER_URL` to use your own server, which
/// must have Keeper (or ZooKeeper) and the `{replica}` macro.
pub async fn clickhouse_with_keeper() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_CLICKHOUSE_KEEPER_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    clickhouse_container(VAR, Some(CLICKHOUSE_KEEPER_XML)).await
}

/// A ClickHouse container, with `config` as a file in its `config.d`.
async fn clickhouse_container(var: &str, config: Option<&str>) -> Option<TestDb> {
    // Readiness is checked by connecting (see `eventually`).
    let image = GenericImage::new("clickhouse/clickhouse-server", "25.8-alpine")
        .with_exposed_port(8123.tcp())
        .with_env_var("CLICKHOUSE_USER", "tablecli")
        .with_env_var("CLICKHOUSE_PASSWORD", "tablecli")
        .with_env_var("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1");
    let image = match config {
        Some(xml) => image.with_copy_to(
            "/etc/clickhouse-server/config.d/tablecli-test.xml",
            xml.as_bytes().to_vec(),
        ),
        None => image,
    };
    let (c, host, port) = start("ClickHouse", var, image, 8123).await?;
    Some(TestDb {
        url: format!("clickhouse://tablecli:tablecli@{host}:{port}/default"),
        _container: Some(c),
        _upstream: None,
    })
}

/// SQL Server 2022 (`TABLECLI_TEST_SQLSERVER_URL` to use your own). The
/// image is amd64 only: on Apple Silicon Docker emulates it, which works but
/// takes a minute or more to start, hence the long timeout. The `sa`
/// password is generated per container.
pub async fn sqlserver() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_SQLSERVER_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    // Meets the server's policy: 8+ characters from 3 of 4 classes.
    let password = format!("Test-{:x}-{nanos:x}-pw", std::process::id());
    // "Ready for client connections" comes before the system databases are
    // upgraded, and `sa` can't log in until they are: a few seconds
    // usually, minutes on a loaded machine under emulation. "Recovery is
    // complete" comes once they are.
    let image = GenericImage::new("mcr.microsoft.com/mssql/server", "2022-latest")
        .with_exposed_port(1433.tcp())
        .with_wait_for(WaitFor::message_on_stdout(
            "SQL Server is now ready for client connections",
        ))
        .with_wait_for(WaitFor::message_on_stdout("Recovery is complete"))
        .with_platform("linux/amd64")
        .with_startup_timeout(Duration::from_secs(600))
        .with_env_var("ACCEPT_EULA", "Y")
        .with_env_var("MSSQL_SA_PASSWORD", password.as_str());
    let (c, host, port) = start("SQL Server", VAR, image, 1433).await?;
    Some(TestDb {
        url: format!("sqlserver://sa:{password}@{host}:{port}/master?trustServerCertificate=true"),
        _container: Some(c),
        _upstream: None,
    })
}

/// The MongoDB user of the servers started here (defined in `admin`, with
/// the `root` role); its password is the same word.
pub const MONGODB_USER: &str = "tablecli";

/// MongoDB `version` (`6.0`, `7.0`, `8.0`), standalone, with
/// authentication ([`MONGODB_USER`]). `TABLECLI_TEST_MONGODB_URL` to use
/// your own server (for every version). The server may take a moment
/// after start to accept the user (see [`eventually`]).
pub async fn mongodb(version: &str) -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_MONGODB_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    // The image starts a server for its init scripts (the user), stops
    // it, then starts the real one; both log this, and tests connect with
    // `eventually`.
    let image = GenericImage::new("mongo", version)
        .with_exposed_port(27017.tcp())
        .with_wait_for(WaitFor::message_on_stdout("Waiting for connections"))
        .with_env_var("MONGO_INITDB_ROOT_USERNAME", MONGODB_USER)
        .with_env_var("MONGO_INITDB_ROOT_PASSWORD", MONGODB_USER);
    let (c, host, port) = start("MongoDB", VAR, image, 27017).await?;
    Some(TestDb {
        url: format!("mongodb://{MONGODB_USER}:{MONGODB_USER}@{host}:{port}/?authSource=admin"),
        _container: Some(c),
        _upstream: None,
    })
}

/// MongoDB `version` as a replica set of one member, `rs0`, with
/// authentication ([`MONGODB_USER`]; members of a set with users
/// authenticate to each other with a key file). The URL names the set
/// (`replicaSet=rs0`), so the driver finds its members from the server's
/// own list: the member is named `127.0.0.1:<port>` and the server listens
/// on the same port number inside the container as outside, which needs
/// Docker on this machine. `TABLECLI_TEST_MONGODB_REPLICA_SET_URL` to use
/// your own set.
pub async fn mongodb_replica_set(version: &str) -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_MONGODB_REPLICA_SET_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    if mode() == Mode::Off {
        eprintln!("skipping: {VAR} is not set and TABLECLI_TEST_CONTAINERS=0");
        return None;
    }
    // A free port, the same inside and outside, so the member's name is
    // one this machine reaches. Another program may take it in between:
    // unlikely, and the start then fails with a clear error.
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(27018);
    // The key file is test data, not a secret: the container is
    // reachable from this machine only for the length of a test.
    let script = format!(
        "echo tablecliTestReplicaSetKeyFile0123456789 > /tmp/keyfile && chmod 400 /tmp/keyfile && \
         exec mongod --replSet rs0 --bind_ip_all --port {port} --keyFile /tmp/keyfile"
    );
    let image = GenericImage::new("mongo", version)
        .with_exposed_port(port.tcp())
        .with_wait_for(WaitFor::message_on_stdout("Waiting for connections"))
        .with_mapped_port(port, port.tcp())
        .with_cmd(["bash", "-c", script.as_str()]);
    let started = image.start().await;
    let c = match started {
        Ok(c) => c,
        Err(e) if mode() == Mode::Required => {
            panic!("could not start a MongoDB replica set in Docker: {e}")
        }
        Err(e) => {
            eprintln!("skipping: {VAR} is not set and Docker is unavailable ({e})");
            return None;
        }
    };
    // From inside the container, before any user exists (the localhost
    // exception): start the set, wait for it to elect its member, add the
    // user.
    let init = format!(
        "rs.initiate({{_id: 'rs0', members: [{{_id: 0, host: '127.0.0.1:{port}'}}]}}); \
         while (!db.hello().isWritablePrimary) {{ sleep(100); }} \
         db.getSiblingDB('admin').createUser({{user: '{MONGODB_USER}', pwd: '{MONGODB_USER}', roles: ['root']}});"
    );
    let cmd = testcontainers::core::ExecCommand::new([
        "mongosh",
        "--quiet",
        "--port",
        &port.to_string(),
        "--eval",
        &init,
    ])
    .with_cmd_ready_condition(testcontainers::core::CmdWaitFor::exit_code(0));
    if let Err(e) = c.exec(cmd).await {
        panic!("could not start the MongoDB replica set: {e}");
    }
    Some(TestDb {
        url: format!(
            "mongodb://{MONGODB_USER}:{MONGODB_USER}@127.0.0.1:{port}/?authSource=admin&replicaSet=rs0"
        ),
        _container: Some(c),
        _upstream: None,
    })
}

/// How long a test waits for a server it started to answer. Generous: on
/// a loaded machine (the whole suite and its containers at once) a MySQL
/// container took more than 30 s between logging that it was ready and
/// accepting connections. A server that answers ends the wait at once.
pub const SERVER_WAIT: Duration = Duration::from_secs(180);

/// Retries `attempt` until it succeeds, for up to [`SERVER_WAIT`]: a
/// container can log that it is ready a while before it accepts
/// connections. Panics with how long it waited and the last error.
pub async fn eventually<T, E: std::fmt::Display, F, Fut>(mut attempt: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let started = tokio::time::Instant::now();
    let mut tries = 0u32;
    loop {
        tries += 1;
        match attempt().await {
            Ok(v) => return v,
            Err(e) if started.elapsed() >= SERVER_WAIT => panic!(
                "the test server did not accept connections in {} s ({tries} tries); the last: {e}",
                started.elapsed().as_secs()
            ),
            Err(_) => tokio::time::sleep(Duration::from_millis(250)).await,
        }
    }
}
