//! Minimal parser for database server URLs:
//! `scheme://[user[:password]@][host][:port][/database][?key=value&…]`.
//!
//! Hand-written instead of depending on the `url` crate (which pulls in IDNA
//! tables) because server adapters only need these few parts. Components are
//! percent-decoded; IPv6 hosts use brackets (`[::1]:5432`).

use crate::error::{Error, Result};

/// The parts of a server URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerUrl {
    /// Lower-cased scheme (`postgres`).
    pub scheme: String,
    /// User name.
    pub user: Option<String>,
    /// Password. Treat as a secret.
    pub password: Option<String>,
    /// Host name or address, without IPv6 brackets.
    pub host: Option<String>,
    /// Port.
    pub port: Option<u16>,
    /// Path without the leading `/` (usually the database name).
    pub database: Option<String>,
    /// Query parameters, in order.
    pub params: Vec<(String, String)>,
}

impl ServerUrl {
    /// Parses `url`. Returns [`Error::Config`] for malformed input; the error
    /// message never includes the password.
    pub fn parse(url: &str) -> Result<Self> {
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| Error::config("URL must start with scheme://"))?;
        let mut out = Self {
            scheme: scheme.to_ascii_lowercase(),
            ..Self::default()
        };
        let (rest, query) = match rest.split_once('?') {
            Some((r, q)) => (r, Some(q)),
            None => (rest, None),
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        // The last `@` separates credentials (passwords may contain `@` if
        // not encoded).
        let (creds, hostport) = match authority.rfind('@') {
            Some(i) => (Some(&authority[..i]), &authority[i + 1..]),
            None => (None, authority),
        };
        if let Some(creds) = creds {
            let (user, password) = match creds.split_once(':') {
                Some((u, p)) => (u, Some(p)),
                None => (creds, None),
            };
            out.user = non_empty(decode(user)?);
            out.password = password.map(decode).transpose()?;
        }
        let (host, port) = split_host_port(hostport)?;
        out.host = non_empty(decode(host)?);
        out.port = port;
        out.database = path.map(decode).transpose()?.and_then(non_empty);
        if let Some(query) = query {
            for pair in query.split('&').filter(|p| !p.is_empty()) {
                let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                out.params.push((decode(k)?, decode(v)?));
            }
        }
        Ok(out)
    }

    /// Value of the first query parameter named `key`.
    pub fn param(&self, key: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// A note naming the query parameters whose keys are not in `known`,
    /// each once, in the order they first appear: `URL options ignored:
    /// a, b`. `None` when every key is known. Only keys are named, never
    /// values (a value may be a secret); control characters in a key are
    /// shown as `?`. For [`crate::ParsedTarget::notes`].
    pub fn ignored_params_note(&self, known: &[&str]) -> Option<String> {
        let mut ignored: Vec<String> = Vec::new();
        for (key, _) in &self.params {
            if known.contains(&key.as_str()) {
                continue;
            }
            let key: String = key
                .chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect();
            if !ignored.contains(&key) {
                ignored.push(key);
            }
        }
        (!ignored.is_empty()).then(|| format!("URL options ignored: {}", ignored.join(", ")))
    }
}

fn non_empty(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

fn split_host_port(s: &str) -> Result<(&str, Option<u16>)> {
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let end = rest
            .find(']')
            .ok_or_else(|| Error::config("unterminated IPv6 address in URL"))?;
        let port = rest[end + 1..].strip_prefix(':');
        (&rest[..end], port)
    } else {
        match s.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (s, None),
        }
    };
    let port = match port {
        Some("") | None => None,
        Some(p) => Some(
            p.parse::<u16>()
                .map_err(|_| Error::config(format!("invalid port `{p}` in URL")))?,
        ),
    };
    Ok((host, port))
}

/// Percent-decodes `s` (`+` is left as is: it is only special in forms).
fn decode(s: &str) -> Result<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| Error::config("invalid percent-encoding in URL"))?;
            out.push(hex);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| Error::config("URL is not valid UTF-8 after decoding"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_ignored_params_by_key_once() {
        let u = ServerUrl::parse(
            "postgres://h/db?sslmode=require&options=s3cret&target_session_attrs=any&options=x&a%0Ab=1",
        )
        .expect("a URL");
        let note = u.ignored_params_note(&["sslmode"]).expect("a note");
        assert_eq!(
            note,
            "URL options ignored: options, target_session_attrs, a?b"
        );
        assert!(!note.contains("s3cret"));
        assert_eq!(
            u.ignored_params_note(&["sslmode", "options", "target_session_attrs", "a\nb"]),
            None
        );
        assert_eq!(
            ServerUrl::parse("postgres://h/db")
                .expect("a URL")
                .ignored_params_note(&[]),
            None
        );
    }

    #[test]
    fn parses_full_url() {
        let u = ServerUrl::parse(
            "Postgres://al%40ice:p%3Ass@db.example.com:6543/app%20db?sslmode=require&x",
        )
        .expect("parse");
        assert_eq!(u.scheme, "postgres");
        assert_eq!(u.user.as_deref(), Some("al@ice"));
        assert_eq!(u.password.as_deref(), Some("p:ss"));
        assert_eq!(u.host.as_deref(), Some("db.example.com"));
        assert_eq!(u.port, Some(6543));
        assert_eq!(u.database.as_deref(), Some("app db"));
        assert_eq!(u.param("sslmode"), Some("require"));
        assert_eq!(u.param("x"), Some(""));
    }

    #[test]
    fn parses_minimal_and_ipv6() {
        let u = ServerUrl::parse("mysql://localhost").expect("parse");
        assert_eq!(u.host.as_deref(), Some("localhost"));
        assert_eq!((u.port, u.user, u.database), (None, None, None));

        let u = ServerUrl::parse("postgres://u@[::1]:5432/db").expect("parse");
        assert_eq!(u.host.as_deref(), Some("::1"));
        assert_eq!(u.port, Some(5432));

        let u = ServerUrl::parse("postgres:///db").expect("parse");
        assert_eq!(u.host, None);
        assert_eq!(u.database.as_deref(), Some("db"));
    }

    #[test]
    fn unencoded_at_in_password_uses_last_at() {
        let u = ServerUrl::parse("postgres://u:p@ss@h/db").expect("parse");
        assert_eq!(u.password.as_deref(), Some("p@ss"));
        assert_eq!(u.host.as_deref(), Some("h"));
    }

    #[test]
    fn errors_do_not_leak_passwords() {
        let err = ServerUrl::parse("postgres://u:hunter2@h:notaport/db").expect_err("bad port");
        assert!(!err.to_string().contains("hunter2"));
        assert!(ServerUrl::parse("no-scheme").is_err());
        assert!(ServerUrl::parse("x://u:%zz@h").is_err());
    }
}
