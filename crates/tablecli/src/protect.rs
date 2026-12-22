//! Write protection per connection: an environment (development, staging,
//! production) shown as a coloured badge, and which statements need a
//! confirmation before they run. Stored with the connection's options.
//!
//! - `confirm_writes = "auto"` (default): every write on production,
//!   destructive statements on staging, nothing elsewhere.
//! - `"destructive"`: `DROP`, `TRUNCATE`, `ALTER … DROP`, `DELETE`, and
//!   `UPDATE` without `WHERE` (see `tablecli_core::destructive`).
//! - `"all"`: any statement that writes; `"off"`: none.
//!
//! `--read-only` remains the hard stop; this is the everyday guard rail.

use tablecli_core::{Dialect, OptionKind, OptionSpec, OptionValues};

pub(crate) const ENVIRONMENT_OPTION: &str = "environment";
pub(crate) const CONFIRM_OPTION: &str = "confirm_writes";

pub(crate) static ENVIRONMENT_SPEC: OptionSpec = OptionSpec::new(
    ENVIRONMENT_OPTION,
    "Environment",
    OptionKind::Select(&[
        ("none", "None"),
        ("dev", "Development"),
        ("staging", "Staging"),
        ("prod", "Production (badge in red)"),
    ]),
)
.default("none")
.help("Shown as a badge while connected; production asks before writes");

pub(crate) static CONFIRM_SPEC: OptionSpec = OptionSpec::new(
    CONFIRM_OPTION,
    "Confirm writes",
    OptionKind::Select(&[
        (
            "auto",
            "Auto (production: all writes, staging: destructive)",
        ),
        ("off", "Never"),
        (
            "destructive",
            "Destructive: drops, deletes, updates without WHERE",
        ),
        ("all", "Every statement that writes"),
    ]),
)
.default("auto")
.help("Ask before running these statements");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Env {
    Dev,
    Staging,
    Prod,
}

impl Env {
    pub(crate) fn of(values: &OptionValues) -> Option<Self> {
        match values.get(ENVIRONMENT_OPTION).map(String::as_str) {
            Some("dev") => Some(Self::Dev),
            Some("staging") => Some(Self::Staging),
            Some("prod") => Some(Self::Prod),
            _ => None,
        }
    }

    /// The value stored under [`ENVIRONMENT_OPTION`].
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Staging => "staging",
            Self::Prod => "prod",
        }
    }

    pub(crate) fn badge(self) -> &'static str {
        match self {
            Self::Dev => " DEV ",
            Self::Staging => " STAGING ",
            Self::Prod => " PROD ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Off,
    Destructive,
    All,
}

fn level(values: &OptionValues) -> Level {
    match values.get(CONFIRM_OPTION).map(String::as_str) {
        Some("off") => Level::Off,
        Some("destructive") => Level::Destructive,
        Some("all") => Level::All,
        _ => match Env::of(values) {
            Some(Env::Prod) => Level::All,
            Some(Env::Staging) => Level::Destructive,
            _ => Level::Off,
        },
    }
}

/// Why `statements` need a confirmation on a connection with `values`:
/// one line per statement that does (at most 5), or `None`.
pub(crate) fn needs_confirmation(
    values: &OptionValues,
    dialect: Dialect,
    statements: &[String],
) -> Option<String> {
    let level = level(values);
    if level == Level::Off {
        return None;
    }
    let reasons: Vec<String> = statements
        .iter()
        .filter_map(|s| {
            let why = match level {
                Level::All => tablecli_core::destructive(s, dialect).or_else(|| {
                    tablecli_core::read_only_violation(s, dialect).map(|_| "writes".to_owned())
                }),
                _ => tablecli_core::destructive(s, dialect),
            }?;
            let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = one_line.chars().take(60).collect();
            let more = if one_line.chars().count() > 60 {
                "…"
            } else {
                ""
            };
            Some(format!("  {why}: {short}{more}"))
        })
        .collect();
    if reasons.is_empty() {
        return None;
    }
    let mut text = reasons
        .iter()
        .take(5)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if reasons.len() > 5 {
        text.push_str(&format!("\n  … and {} more", reasons.len() - 5));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(env: &str, confirm: Option<&str>) -> OptionValues {
        let mut v = OptionValues::new();
        v.insert(ENVIRONMENT_OPTION.into(), env.into());
        if let Some(c) = confirm {
            v.insert(CONFIRM_OPTION.into(), c.into());
        }
        v
    }

    #[test]
    fn levels_follow_the_environment() {
        let stmts = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let insert = stmts(&["insert into t values (1)"]);
        let delete = stmts(&["select 1", "delete from t"]);
        let d = Dialect::Postgres;
        assert!(needs_confirmation(&values("prod", None), d, &insert).is_some());
        assert!(needs_confirmation(&values("staging", None), d, &insert).is_none());
        let why = needs_confirmation(&values("staging", None), d, &delete).expect("asks");
        assert!(why.contains("DELETE without WHERE: delete from t"), "{why}");
        assert!(needs_confirmation(&values("none", None), d, &delete).is_none());
        assert!(needs_confirmation(&values("prod", Some("off")), d, &delete).is_none());
        assert!(needs_confirmation(&values("none", Some("all")), d, &insert).is_some());
        assert!(needs_confirmation(&values("prod", None), d, &stmts(&["select 1"])).is_none());
    }

    /// MongoDB's statements are read by their dialect (ADR 0022): a read
    /// is never confirmed, a write command is on production, and one that
    /// drops is on staging too.
    #[test]
    fn mongodb_statements_by_their_dialect() {
        let stmts = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let d = Dialect::MongoDb;
        let reads = stmts(&[
            "db.orders.find({status: 'open'}).sort({at: -1})",
            "{count: 'orders'}",
            "show dbs",
        ]);
        let insert = stmts(&["db.runCommand({insert: 'orders', documents: [{}]})"]);
        let drop = stmts(&["db.runCommand({drop: 'orders'})"]);
        assert!(needs_confirmation(&values("prod", None), d, &reads).is_none());
        let why = needs_confirmation(&values("prod", None), d, &insert).expect("asks");
        assert!(why.contains("writes: db.runCommand({insert"), "{why}");
        assert!(needs_confirmation(&values("staging", None), d, &insert).is_none());
        let why = needs_confirmation(&values("staging", None), d, &drop).expect("asks");
        assert!(why.contains("drop: db.runCommand"), "{why}");
    }
}
