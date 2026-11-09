//! `state.db`: a SQLite database for application *state* (ADR 0008).
//!
//! Configuration (connections, later settings/keymaps/themes) stays in TOML
//! files people can edit and version. Everything the app records by itself —
//! query history now; recent connections, catalog cache and editor buffers
//! later — lives here, where it can be indexed, searched, and written safely
//! by several tablecli processes at once (WAL mode + busy timeout).
//!
//! The schema is versioned with `PRAGMA user_version`; [`MIGRATIONS`] holds
//! one SQL script per version and only ever grows.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use tablecli_core::OptionValues;

use crate::{Result, StoreError};

const FILE_NAME: &str = "state.db";
/// History rows kept when pruning on open.
const HISTORY_RETAIN: i64 = 10_000;

/// Schema migrations; index `i` upgrades from version `i` to `i + 1`.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE history (
        id         INTEGER PRIMARY KEY,
        at         INTEGER NOT NULL,          -- unix seconds
        profile_id TEXT,                      -- saved connection id, NULL if ad hoc
        connection TEXT NOT NULL,             -- connection label at the time
        adapter    TEXT NOT NULL,
        sql        TEXT NOT NULL,
        ok         INTEGER NOT NULL,
        ms         INTEGER NOT NULL
    );
    CREATE INDEX history_at ON history (at DESC);
    CREATE INDEX history_profile ON history (profile_id, at DESC);
",
    "
    -- Connections opened recently: saved ones by profile id, ad-hoc targets
    -- by adapter + non-secret option values (never secrets).
    CREATE TABLE recent_connections (
        key        TEXT PRIMARY KEY,          -- 'profile:<id>' or 'adhoc:<adapter>:<options>'
        profile_id TEXT,
        adapter    TEXT NOT NULL,
        label      TEXT NOT NULL,
        options    TEXT NOT NULL,             -- TOML table of non-secret values
        opened_at  INTEGER NOT NULL
    );
",
];

/// One executed statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Unix time in seconds.
    pub at: u64,
    /// Saved connection id, if it ran on a saved connection.
    pub profile_id: Option<String>,
    /// Connection label at the time.
    pub connection: String,
    /// Adapter id.
    pub adapter: String,
    /// Statement text.
    pub sql: String,
    /// Whether it succeeded.
    pub ok: bool,
    /// Duration in milliseconds.
    pub ms: u64,
}

/// A connection opened recently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentConnection {
    /// Saved connection id; `None` for an ad-hoc file/URL target.
    pub profile_id: Option<String>,
    /// Adapter id.
    pub adapter: String,
    /// Display label.
    pub label: String,
    /// Non-secret option values (to reopen ad-hoc targets).
    pub options: OptionValues,
    /// Unix seconds.
    pub opened_at: u64,
}

impl RecentConnection {
    fn key(&self) -> String {
        match &self.profile_id {
            Some(id) => format!("profile:{id}"),
            // By the full option values: two `app.db` files in different
            // folders share a label but not a path.
            None => format!(
                "adhoc:{}:{}",
                self.adapter,
                self.options
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("&")
            ),
        }
    }
}

/// The open state database.
#[derive(Debug)]
pub struct StateDb {
    conn: Connection,
}

fn db_error(e: rusqlite::Error) -> StoreError {
    StoreError::State(e.to_string())
}

impl StateDb {
    /// Opens (creating if needed) `state.db` in `dir`, applies migrations and
    /// prunes old history.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).map_err(|source| StoreError::Io {
            path: dir.to_owned(),
            source,
        })?;
        Self::init(Connection::open(dir.join(FILE_NAME)).map_err(db_error)?)
    }

    /// An in-memory database (tests, or when no state dir is available).
    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db_error)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        // WAL lets several tablecli processes read while one writes; a short
        // busy timeout covers concurrent writers without freezing the UI.
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(db_error)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(db_error)?;
        conn.busy_timeout(Duration::from_secs(1))
            .map_err(db_error)?;
        let db = Self { conn };
        db.migrate()?;
        db.conn
            .execute(
                "DELETE FROM history WHERE id <= (SELECT id FROM history ORDER BY id DESC \
                 LIMIT 1 OFFSET ?1)",
                [HISTORY_RETAIN],
            )
            .map_err(db_error)?;
        Ok(db)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        let version = usize::try_from(version).unwrap_or(usize::MAX);
        if version > MIGRATIONS.len() {
            return Err(StoreError::State(format!(
                "state.db was written by a newer tablecli (schema {version}, this build knows {})",
                MIGRATIONS.len()
            )));
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = self.conn.unchecked_transaction().map_err(db_error)?;
            tx.execute_batch(sql).map_err(db_error)?;
            tx.pragma_update(
                None,
                "user_version",
                i64::try_from(i + 1).unwrap_or(i64::MAX),
            )
            .map_err(db_error)?;
            tx.commit().map_err(db_error)?;
        }
        Ok(())
    }

    /// Records an executed statement.
    pub fn record_query(&self, e: &HistoryEntry) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO history (at, profile_id, connection, adapter, sql, ok, ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    i64::try_from(e.at).unwrap_or(i64::MAX),
                    e.profile_id,
                    e.connection,
                    e.adapter,
                    e.sql,
                    e.ok,
                    i64::try_from(e.ms).unwrap_or(i64::MAX),
                ],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// History newest first, optionally filtered by a case-insensitive
    /// substring of the SQL or connection label.
    pub fn history(&self, filter: &str, limit: usize) -> Result<Vec<HistoryEntry>> {
        // instr() instead of LIKE: no escaping of % and _ needed.
        let mut stmt = self
            .conn
            .prepare(
                "SELECT at, profile_id, connection, adapter, sql, ok, ms FROM history \
                 WHERE ?1 = '' OR instr(lower(sql), lower(?1)) > 0 \
                    OR instr(lower(connection), lower(?1)) > 0 \
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map(
                params![filter, i64::try_from(limit).unwrap_or(i64::MAX)],
                |r| {
                    Ok(HistoryEntry {
                        at: u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                        profile_id: r.get(1)?,
                        connection: r.get(2)?,
                        adapter: r.get(3)?,
                        sql: r.get(4)?,
                        ok: r.get(5)?,
                        ms: u64::try_from(r.get::<_, i64>(6)?).unwrap_or(0),
                    })
                },
            )
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    /// Records that a connection was opened now (upsert by key).
    pub fn record_opened(&self, recent: &RecentConnection) -> Result<()> {
        let options =
            toml::to_string(&recent.options).map_err(|e| StoreError::State(e.to_string()))?;
        self.conn
            .execute(
                "INSERT INTO recent_connections (key, profile_id, adapter, label, options, opened_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT (key) DO UPDATE SET label = excluded.label, \
                   options = excluded.options, opened_at = excluded.opened_at",
                params![
                    recent.key(),
                    recent.profile_id,
                    recent.adapter,
                    recent.label,
                    options,
                    i64::try_from(recent.opened_at).unwrap_or(i64::MAX),
                ],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Recently opened connections, newest first.
    pub fn recent_connections(&self, limit: usize) -> Result<Vec<RecentConnection>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT profile_id, adapter, label, options, opened_at FROM recent_connections \
                 ORDER BY opened_at DESC LIMIT ?1",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(db_error)?;
        let mut out = Vec::new();
        for row in rows {
            let (profile_id, adapter, label, options, at) = row.map_err(db_error)?;
            out.push(RecentConnection {
                profile_id,
                adapter,
                label,
                // A row we can't parse is skipped rather than failing the list.
                options: toml::from_str(&options).unwrap_or_default(),
                opened_at: u64::try_from(at).unwrap_or(0),
            });
        }
        Ok(out)
    }

    /// Forgets a saved connection's recency (when it is deleted).
    pub fn forget_profile(&self, profile_id: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM recent_connections WHERE profile_id = ?1",
                [profile_id],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Most recent statement run on a saved connection, if any.
    pub fn last_query_for(&self, profile_id: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT sql FROM history WHERE profile_id = ?1 ORDER BY id DESC LIMIT 1",
                [profile_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(i: u64, sql: &str) -> HistoryEntry {
        HistoryEntry {
            at: 1_700_000_000 + i,
            profile_id: i.is_multiple_of(2).then(|| "p1".to_owned()),
            connection: if i.is_multiple_of(2) {
                "Prod PG"
            } else {
                "local.db"
            }
            .into(),
            adapter: "postgres".into(),
            sql: sql.into(),
            ok: i != 2,
            ms: i,
        }
    }

    #[test]
    fn records_and_searches_history() {
        let db = StateDb::in_memory().expect("open");
        db.record_query(&entry(0, "select 1")).expect("insert");
        db.record_query(&entry(1, "SELECT * FROM users WHERE name LIKE '50%'"))
            .expect("insert");
        db.record_query(&entry(2, "delete from users"))
            .expect("insert");

        let all = db.history("", 10).expect("all");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].sql, "delete from users", "newest first");
        assert!(!all[0].ok);

        let users = db.history("USERS", 10).expect("filter");
        assert_eq!(users.len(), 2);
        let pct = db.history("50%", 10).expect("literal %");
        assert_eq!(pct.len(), 1);
        let by_conn = db.history("prod", 10).expect("by connection");
        assert_eq!(by_conn.len(), 2);
        assert_eq!(db.history("", 1).expect("limit").len(), 1);
        assert_eq!(
            db.last_query_for("p1").expect("last").as_deref(),
            Some("delete from users")
        );
        assert_eq!(db.last_query_for("nope").expect("last"), None);
    }

    #[test]
    fn reopening_keeps_data_and_schema_version() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-state-{}-{}",
            std::process::id(),
            crate::new_profile_id()
        ));
        {
            let db = StateDb::open(&dir).expect("open");
            db.record_query(&entry(0, "select 42")).expect("insert");
        }
        let db = StateDb::open(&dir).expect("reopen");
        assert_eq!(db.history("", 10).expect("read")[0].sql, "select 42");
        let v: i64 = db
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("version");
        assert_eq!(v, MIGRATIONS.len() as i64);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recent_connections_upsert_and_order() {
        let db = StateDb::in_memory().expect("open");
        let mut opts = OptionValues::new();
        opts.insert("path".into(), "/tmp/a.db".into());
        let adhoc = RecentConnection {
            profile_id: None,
            adapter: "sqlite".into(),
            label: "a.db".into(),
            options: opts,
            opened_at: 10,
        };
        let saved = RecentConnection {
            profile_id: Some("p1".into()),
            adapter: "postgres".into(),
            label: "prod".into(),
            options: OptionValues::new(),
            opened_at: 20,
        };
        db.record_opened(&adhoc).expect("adhoc");
        db.record_opened(&saved).expect("saved");
        db.record_opened(&RecentConnection {
            opened_at: 30,
            ..adhoc.clone()
        })
        .expect("again");
        let list = db.recent_connections(10).expect("list");
        assert_eq!(list.len(), 2, "upserted, not duplicated");
        assert_eq!(list[0].label, "a.db");
        assert_eq!(
            list[0].options.get("path").map(String::as_str),
            Some("/tmp/a.db")
        );
        db.forget_profile("p1").expect("forget");
        assert_eq!(db.recent_connections(10).expect("list").len(), 1);

        let mut other = adhoc.clone();
        other
            .options
            .insert("path".into(), "/elsewhere/a.db".into());
        db.record_opened(&other).expect("same label, other path");
        assert_eq!(db.recent_connections(10).expect("list").len(), 2);
    }

    #[test]
    fn refuses_newer_schema() {
        let db = StateDb::in_memory().expect("open");
        db.conn
            .pragma_update(None, "user_version", 99)
            .expect("bump");
        assert!(db.migrate().is_err());
    }
}
