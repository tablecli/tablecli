//! Databases running in local Docker containers, listed in the connections
//! picker so they open in one key.
//!
//! Opening the picker runs `docker ps` and `docker inspect` in the
//! background (nothing happens without Docker). A container is recognised
//! by its image; its environment gives the user, password and database the
//! image was started with (`POSTGRES_PASSWORD`, `MYSQL_ROOT_PASSWORD`…), and
//! its published port the address. The connection is made from a URL that
//! the adapter parses itself, so adapters need no Docker code.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};
use std::time::Duration;

/// A database found in a running container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// The container's name.
    pub(crate) name: String,
    pub(crate) image: String,
    pub(crate) adapter: &'static str,
    /// Where to connect, without the password.
    pub(crate) url: String,
    pub(crate) password: Option<String>,
}

/// How an image family runs: adapter, container port, URL template, and
/// which environment variables hold the user, password and database.
struct Kind {
    images: &'static [&'static str],
    adapter: &'static str,
    port: u16,
    url: fn(&Env, &str, u16) -> String,
    password: fn(&Env) -> Option<String>,
}

type Env = BTreeMap<String, String>;

fn get<'a>(env: &'a Env, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| env.get(*k).map(String::as_str))
        .filter(|v| !v.is_empty())
}

const KINDS: &[Kind] = &[
    Kind {
        images: &[
            "postgres",
            "postgis",
            "pgvector",
            "timescale",
            "supabase/postgres",
        ],
        adapter: "postgres",
        port: 5432,
        url: |env, host, port| {
            let user = get(env, &["POSTGRES_USER"]).unwrap_or("postgres");
            let db = get(env, &["POSTGRES_DB"]).unwrap_or(user);
            format!("postgres://{user}@{host}:{port}/{db}?sslmode=disable")
        },
        password: |env| get(env, &["POSTGRES_PASSWORD"]).map(str::to_owned),
    },
    Kind {
        images: &["mysql", "mariadb", "percona"],
        adapter: "mysql",
        port: 3306,
        url: |env, host, port| {
            let user = get(env, &["MYSQL_USER", "MARIADB_USER"]).unwrap_or("root");
            let db = get(env, &["MYSQL_DATABASE", "MARIADB_DATABASE"]).unwrap_or("");
            format!("mysql://{user}@{host}:{port}/{db}?tls=disable")
        },
        password: |env| {
            if get(env, &["MYSQL_USER", "MARIADB_USER"]).is_some() {
                get(env, &["MYSQL_PASSWORD", "MARIADB_PASSWORD"]).map(str::to_owned)
            } else {
                get(env, &["MYSQL_ROOT_PASSWORD", "MARIADB_ROOT_PASSWORD"]).map(str::to_owned)
            }
        },
    },
    Kind {
        images: &["clickhouse"],
        adapter: "clickhouse",
        port: 8123,
        url: |env, host, port| {
            let user = get(env, &["CLICKHOUSE_USER"]).unwrap_or("default");
            let db = get(env, &["CLICKHOUSE_DB"]).unwrap_or("default");
            format!("clickhouse://{user}@{host}:{port}/{db}")
        },
        password: |env| get(env, &["CLICKHOUSE_PASSWORD"]).map(str::to_owned),
    },
    Kind {
        images: &["mssql/server", "azure-sql-edge"],
        adapter: "sqlserver",
        port: 1433,
        // The image's certificate is self-signed: encrypt, trusting it.
        url: |_, host, port| format!("sqlserver://sa@{host}:{port}?trustServerCertificate=true"),
        password: |env| get(env, &["MSSQL_SA_PASSWORD", "SA_PASSWORD"]).map(str::to_owned),
    },
];

/// Runs `cmd` with a time limit; its stdout, or `None`.
fn run(cmd: &mut Command, limit: Duration) -> Option<String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out)
}

/// Databases in running containers (blocking; call off the UI thread).
/// Empty without Docker.
pub(crate) fn discover() -> Vec<Found> {
    let limit = Duration::from_secs(3);
    let Some(ids) = run(Command::new("docker").args(["ps", "-q"]), limit) else {
        return Vec::new();
    };
    let ids: Vec<&str> = ids.split_whitespace().collect();
    if ids.is_empty() {
        return Vec::new();
    }
    let Some(json) = run(Command::new("docker").arg("inspect").args(&ids), limit) else {
        return Vec::new();
    };
    parse(&json)
}

/// The databases in `docker inspect` output.
fn parse(json: &str) -> Vec<Found> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in &items {
        let image = c
            .pointer("/Config/Image")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let base = image.rsplit('/').next().unwrap_or(image);
        let repo = image.split(':').next().unwrap_or(image);
        let Some(kind) = KINDS.iter().find(|k| {
            k.images.iter().any(|i| {
                base.starts_with(i) || repo.ends_with(i) || repo.contains(&format!("{i}-"))
            })
        }) else {
            continue;
        };
        let env: Env = c
            .pointer("/Config/Env")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str()?.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        // The published host port for the database's port; containers
        // that don't publish it can't be reached from here (on macOS).
        let Some(binding) = c
            .pointer(&format!("/NetworkSettings/Ports/{}~1tcp", kind.port))
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        else {
            continue;
        };
        let Some(port) = binding
            .get("HostPort")
            .and_then(|p| p.as_str())
            .and_then(|p| p.parse::<u16>().ok())
        else {
            continue;
        };
        let host = match binding.get("HostIp").and_then(|h| h.as_str()) {
            Some(ip) if !ip.is_empty() && ip != "0.0.0.0" && ip != "::" => ip.to_owned(),
            _ => "127.0.0.1".to_owned(),
        };
        let name = c
            .get("Name")
            .and_then(|n| n.as_str())
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_owned();
        out.push(Found {
            name,
            image: image.to_owned(),
            adapter: kind.adapter,
            url: (kind.url)(&env, &host, port),
            password: (kind.password)(&env),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_databases_and_their_settings() {
        let json = r#"[
          {"Name": "/shop-db", "Config": {"Image": "postgres:17-alpine",
            "Env": ["POSTGRES_USER=shop", "POSTGRES_PASSWORD=pw", "PATH=/usr/bin"]},
           "NetworkSettings": {"Ports": {"5432/tcp": [{"HostIp": "0.0.0.0", "HostPort": "55432"}]}}},
          {"Name": "/legacy", "Config": {"Image": "mariadb:11",
            "Env": ["MARIADB_ROOT_PASSWORD=root"]},
           "NetworkSettings": {"Ports": {"3306/tcp": [{"HostIp": "127.0.0.1", "HostPort": "3307"}]}}},
          {"Name": "/hidden", "Config": {"Image": "postgres:16", "Env": []},
           "NetworkSettings": {"Ports": {"5432/tcp": null}}},
          {"Name": "/web", "Config": {"Image": "nginx:1", "Env": []},
           "NetworkSettings": {"Ports": {"80/tcp": [{"HostIp": "", "HostPort": "8080"}]}}}
        ]"#;
        let found = parse(json);
        assert_eq!(
            found.len(),
            2,
            "unpublished and non-database containers are skipped"
        );
        assert_eq!(found[0].name, "legacy");
        assert_eq!(found[0].url, "mysql://root@127.0.0.1:3307/?tls=disable");
        assert_eq!(found[0].password.as_deref(), Some("root"));
        assert_eq!(
            found[1].url,
            "postgres://shop@127.0.0.1:55432/shop?sslmode=disable"
        );
        assert_eq!(found[1].password.as_deref(), Some("pw"));
    }

    #[test]
    fn recognises_sql_server() {
        let json = r#"[
          {"Name": "/mssql", "Config": {"Image": "mcr.microsoft.com/mssql/server:2022-latest",
            "Env": ["ACCEPT_EULA=Y", "MSSQL_SA_PASSWORD=Example-pw1"]},
           "NetworkSettings": {"Ports": {"1433/tcp": [{"HostIp": "0.0.0.0", "HostPort": "14330"}]}}},
          {"Name": "/edge", "Config": {"Image": "mcr.microsoft.com/azure-sql-edge",
            "Env": ["SA_PASSWORD=Other-pw1"]},
           "NetworkSettings": {"Ports": {"1433/tcp": [{"HostIp": "", "HostPort": "1433"}]}}}
        ]"#;
        let found = parse(json);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].name, "edge");
        assert_eq!(found[0].adapter, "sqlserver");
        assert_eq!(found[0].password.as_deref(), Some("Other-pw1"));
        assert_eq!(
            found[1].url,
            "sqlserver://sa@127.0.0.1:14330?trustServerCertificate=true"
        );
        assert_eq!(found[1].password.as_deref(), Some("Example-pw1"));
    }

    /// Against the real Docker: `cargo test -p tablecli docker -- --ignored`.
    #[test]
    #[ignore = "needs Docker with a database container running"]
    fn discovers_running_containers() {
        let found = discover();
        println!("{found:#?}");
        assert!(!found.is_empty());
    }
}
