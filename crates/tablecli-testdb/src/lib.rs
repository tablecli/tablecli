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
    })
}

/// ClickHouse over HTTP (`TABLECLI_TEST_CLICKHOUSE_URL` to use your own).
pub async fn clickhouse() -> Option<TestDb> {
    const VAR: &str = "TABLECLI_TEST_CLICKHOUSE_URL";
    if let Some(db) = from_env(VAR) {
        return Some(db);
    }
    // Readiness is checked by connecting (see `eventually`).
    let image = GenericImage::new("clickhouse/clickhouse-server", "25.8-alpine")
        .with_exposed_port(8123.tcp())
        .with_env_var("CLICKHOUSE_USER", "tablecli")
        .with_env_var("CLICKHOUSE_PASSWORD", "tablecli")
        .with_env_var("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1");
    let (c, host, port) = start("ClickHouse", VAR, image, 8123).await?;
    Some(TestDb {
        url: format!("clickhouse://tablecli:tablecli@{host}:{port}/default"),
        _container: Some(c),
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
