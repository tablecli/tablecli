//! Transport warnings (ADR 0018): after connecting to another machine, say
//! once when the connection isn't encrypted, or is encrypted without the
//! server's certificate being checked, and name the setting that fixes it.
//!
//! The defaults stay those of each database's own client (`prefer` for
//! Postgres and MySQL, plain HTTP for ClickHouse): right for a local or
//! tunnelled database, worth a word for a remote one.

use std::net::IpAddr;

use tablecli_core::{Encryption, OptionValues, Transport};

/// Whether `host` is this machine: empty (the default), `localhost`, a
/// loopback or unspecified address, or a socket path (a Postgres socket
/// directory, a SQL Server `.` / `(local)`).
pub(crate) fn is_local_host(host: &str) -> bool {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let lower = host.to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "."
        || lower == "(local)"
        || lower.starts_with('/')
        || lower.starts_with('@')
    {
        return true;
    }
    match lower.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        }
        Err(_) => false,
    }
}

/// The warning for a connection named `label` with settings `values`
/// (`default_host` when it has no `host`), or `None`: local, through an SSH
/// tunnel or a command run before connecting, encrypted and verified, or
/// not known (`transport` is `None`).
pub(crate) fn warning(
    label: &str,
    values: &OptionValues,
    default_host: &str,
    transport: Option<Transport>,
) -> Option<String> {
    let transport = transport?;
    let set = |key: &str| values.get(key).is_some_and(|v| !v.trim().is_empty());
    if set(crate::tunnel::SSH_OPTION) || set(crate::tunnel::BEFORE_OPTION) {
        return None;
    }
    let host = values.get("host").map_or(default_host, String::as_str);
    if is_local_host(host) {
        return None;
    }
    let what = match transport.encryption {
        Encryption::Verified => return None,
        Encryption::None => "is not encrypted: passwords and data cross the network in clear",
        Encryption::Unverified => {
            "is encrypted, but the server's certificate wasn't checked: \
             someone in between could read it"
        }
    };
    Some(format!("{label} {what}. Fix: {}", transport.fix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_hosts() {
        for host in [
            "",
            "localhost",
            "LocalHost",
            "app.localhost",
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
            "::ffff:127.0.0.1",
            "0.0.0.0",
            "/var/run/postgresql",
            "/tmp",
            ".",
            "(local)",
        ] {
            assert!(is_local_host(host), "{host}");
        }
        for host in [
            "db.example.com",
            "10.0.3.7",
            "192.168.1.20",
            "::ffff:10.0.0.1",
            "2001:db8::1",
            "[2001:db8::1]",
            "localhost.example.com",
            "host.docker.internal",
        ] {
            assert!(!is_local_host(host), "{host}");
        }
    }

    fn values(pairs: &[(&str, &str)]) -> OptionValues {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn which_mode_and_outcome_pairs_warn() {
        let t = |encryption| {
            Some(Transport {
                encryption,
                fix: "SSL mode: Verify full (sslmode=verify-full)",
            })
        };
        let remote = values(&[("host", "db.example.com")]);
        let plain = warning("prod", &remote, "localhost", t(Encryption::None)).expect("warns");
        assert!(
            plain.starts_with("prod is not encrypted") && plain.contains("sslmode=verify-full"),
            "{plain}"
        );
        let unverified =
            warning("prod", &remote, "localhost", t(Encryption::Unverified)).expect("warns");
        assert!(
            unverified.contains("certificate wasn't checked"),
            "{unverified}"
        );
        assert_eq!(
            warning("prod", &remote, "localhost", t(Encryption::Verified)),
            None
        );
        // Not known (plugins): nothing to say.
        assert_eq!(warning("prod", &remote, "localhost", None), None);
        // Local, by its own host or the adapter's default.
        let local = values(&[("host", "127.0.0.1")]);
        assert_eq!(
            warning("dev", &local, "localhost", t(Encryption::None)),
            None
        );
        assert_eq!(
            warning("dev", &values(&[]), "localhost", t(Encryption::None)),
            None
        );
        assert!(warning("dev", &values(&[]), "db.example.com", t(Encryption::None)).is_some());
        // Through a tunnel or a port-forward: the hop is already protected.
        for key in [crate::tunnel::SSH_OPTION, crate::tunnel::BEFORE_OPTION] {
            let tunnelled = values(&[("host", "db.internal"), (key, "bastion")]);
            assert_eq!(
                warning("prod", &tunnelled, "localhost", t(Encryption::None)),
                None,
                "{key}"
            );
        }
        // An empty tunnel setting doesn't count.
        let empty = values(&[("host", "db.example.com"), (crate::tunnel::SSH_OPTION, " ")]);
        assert!(warning("prod", &empty, "localhost", t(Encryption::None)).is_some());
    }

    /// A connection that only reports its transport.
    struct Reports(Encryption);

    #[tablecli_core::async_trait]
    impl tablecli_core::Connection for Reports {
        async fn execute(
            &self,
            _sql: &str,
            sink: tablecli_core::RowSink,
        ) -> tablecli_core::Result<tablecli_core::ExecSummary> {
            Ok(sink.finish(None).await)
        }

        async fn children(
            &self,
            _parent: &tablecli_core::ObjectPath,
        ) -> tablecli_core::Result<Vec<tablecli_core::CatalogEntry>> {
            Ok(Vec::new())
        }

        fn transport(&self) -> Option<Transport> {
            Some(Transport {
                encryption: self.0,
                fix: "SSL mode: Verify full (sslmode=verify-full)",
            })
        }
    }

    /// In the app: the status line says it once after connecting, not
    /// again at a reconnect, and not for a verified connection.
    #[tokio::test]
    async fn the_status_line_warns_once() {
        use crate::app::{App, Outcome, Session};
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        for (label, host) in [("remote", "db.example.com"), ("local", "localhost")] {
            app.sessions.push(Session {
                adapter: crate::registry::by_id("sqlite").expect("sqlite"),
                label: label.into(),
                profile_id: None,
                values: values(&[("host", host)]),
                adhoc_secrets: std::collections::BTreeMap::new(),
                conn: None,
                connecting: true,
                removed: false,
                tabs_restored: true,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            });
        }
        app.on_connected(0, Ok(std::sync::Arc::new(Reports(Encryption::None))));
        assert!(
            matches!(&app.status, Some(Outcome::Error(m))
                if m.contains("remote is not encrypted") && m.contains("sslmode=verify-full")),
            "{:?}",
            app.status
        );
        app.sessions[0].conn = None;
        app.sessions[0].connecting = true;
        app.on_connected(0, Ok(std::sync::Arc::new(Reports(Encryption::None))));
        assert!(
            matches!(&app.status, Some(Outcome::Info(_))),
            "once: {:?}",
            app.status
        );
        app.on_connected(1, Ok(std::sync::Arc::new(Reports(Encryption::None))));
        assert!(
            matches!(&app.status, Some(Outcome::Info(_))),
            "local: {:?}",
            app.status
        );
    }
}
