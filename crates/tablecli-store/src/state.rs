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
/// How long a statement waits for another process's lock before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_secs(1);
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
    "
    -- Open editor tabs per connection, restored when it reopens.
    CREATE TABLE tabs (
        id             INTEGER PRIMARY KEY,
        connection_key TEXT NOT NULL,       -- same keys as recent_connections
        position       INTEGER NOT NULL,
        name           TEXT NOT NULL,
        sql            TEXT NOT NULL,
        cursor_row     INTEGER NOT NULL,
        cursor_col     INTEGER NOT NULL,
        active         INTEGER NOT NULL
    );
    CREATE INDEX tabs_connection ON tabs (connection_key, position);
",
    "
    -- UI preferences the app remembers by itself (pane sizes, …).
    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
",
    "
    -- Queries saved by name (:save), kept until deleted.
    CREATE TABLE saved_queries (
        name       TEXT PRIMARY KEY,
        sql        TEXT NOT NULL,
        adapter    TEXT,                    -- the adapter it was written for
        connection TEXT,                    -- that connection's label
        saved_at   INTEGER NOT NULL
    );
",
    "
    CREATE TABLE hidden_columns (
        source  TEXT PRIMARY KEY,            -- connection key + table path
        columns TEXT NOT NULL                -- column names, one per line
    );
",
    "
    CREATE TABLE history_pins (
        sql       TEXT PRIMARY KEY,          -- a statement kept at the top
        pinned_at INTEGER NOT NULL
    );
",
    "
    CREATE TABLE column_order (
        source  TEXT PRIMARY KEY,            -- connection key + table path
        columns TEXT NOT NULL                -- column names in display order, one per line
    );
",
    "
    CREATE TABLE catalog_cache (
        connection TEXT NOT NULL,            -- connection key
        path       TEXT NOT NULL,            -- catalog path, as JSON
        entries    TEXT NOT NULL,            -- its children, as JSON
        saved_at   INTEGER NOT NULL,
        PRIMARY KEY (connection, path)
    );
",
    "
    -- How to rebuild a tab's results pane (a diagram…), as JSON the
    -- application defines; NULL for a plain query tab.
    ALTER TABLE tabs ADD COLUMN view TEXT;
",
    "
    -- Project folders the user trusted, with the exact connections.toml
    -- they trusted: a changed file is untrusted again.
    CREATE TABLE trusted_projects (
        dir        TEXT PRIMARY KEY,        -- canonical path of the .tablecli folder
        content    TEXT NOT NULL,           -- its connections.toml, as trusted
        trusted_at INTEGER NOT NULL
    );
",
];

/// A query saved by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedQuery {
    pub name: String,
    pub sql: String,
    /// Adapter id it was written for, if known.
    pub adapter: Option<String>,
    /// That connection's label, if known.
    pub connection: Option<String>,
    /// Unix seconds.
    pub saved_at: u64,
}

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
    /// Kept at the top of the list (not stored with the entry: pins are
    /// per statement text).
    pub pinned: bool,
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
        connection_key(self.profile_id.as_deref(), &self.adapter, &self.options)
    }
}

/// Stable key for a connection in `state.db`: `profile:<id>` for saved
/// connections, else `adhoc:<adapter>:<k=v&…>` from the non-secret options
/// (two `app.db` files in different folders share a label but not a path).
pub fn connection_key(profile_id: Option<&str>, adapter: &str, options: &OptionValues) -> String {
    match profile_id {
        Some(id) => format!("profile:{id}"),
        None => format!(
            "adhoc:{adapter}:{}",
            options
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("&")
        ),
    }
}

/// An editor tab saved for a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedTab {
    /// Tab name.
    pub name: String,
    /// Editor text.
    pub sql: String,
    /// Cursor (row, column).
    pub cursor: (usize, usize),
    /// Whether it was the selected tab.
    pub active: bool,
    /// What its results pane showed and how to rebuild it, as JSON the
    /// application defines (opaque here); `None` for a plain query tab.
    pub view: Option<String>,
}

/// The open state database.
#[derive(Debug)]
pub struct StateDb {
    conn: Connection,
}

fn db_error(e: rusqlite::Error) -> StoreError {
    StoreError::State(e.to_string())
}

/// Puts the database in WAL mode. Switching a new file to WAL raises a
/// read lock to an exclusive one, and when another connection is doing the
/// same SQLite answers "busy" at once rather than wait (waiting could
/// deadlock), so the busy timeout doesn't cover it: it is retried here, for
/// as long.
fn set_wal(conn: &Connection) -> rusqlite::Result<()> {
    let deadline = std::time::Instant::now() + BUSY_TIMEOUT;
    loop {
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            other => return other,
        }
    }
}

impl StateDb {
    /// Opens (creating if needed) `state.db` in `dir`, applies migrations and
    /// prunes old history.
    ///
    /// The directory and the database files are readable by the user only
    /// (`0700` and `0600` on Unix), corrected if an older version created
    /// them with the default mode: the history holds every query run.
    pub fn open(dir: &Path) -> Result<Self> {
        let io = |path: &Path| {
            let path = path.to_owned();
            move |source| StoreError::Io { path, source }
        };
        crate::private::create_private_dir(dir).map_err(io(dir))?;
        let path = dir.join(FILE_NAME);
        // Created here rather than by SQLite so it starts out `0600`; SQLite
        // gives the `-wal` and `-shm` files the database file's mode. Never
        // truncated: another process starting at the same moment may have
        // created and filled it since the check.
        if !path.exists() {
            match crate::private::create_new_private_file(&path) {
                Ok(file) => drop(file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io(&path)(e)),
            }
        }
        let files = [
            path.clone(),
            dir.join(format!("{FILE_NAME}-wal")),
            dir.join(format!("{FILE_NAME}-shm")),
        ];
        for file in &files {
            crate::private::make_private(file).map_err(io(file))?;
        }
        let db = Self::init(Connection::open(&path).map_err(db_error)?)?;
        for file in &files {
            crate::private::make_private(file).map_err(io(file))?;
        }
        Ok(db)
    }

    /// An in-memory database (tests, or when no state dir is available).
    pub fn in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db_error)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        // WAL lets several tablecli processes read while one writes; a short
        // busy timeout covers concurrent writers without freezing the UI.
        // The timeout comes first: switching to WAL takes a lock another
        // process opening the file at the same moment may hold.
        conn.busy_timeout(BUSY_TIMEOUT).map_err(db_error)?;
        set_wal(&conn).map_err(db_error)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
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

    /// Brings the schema to the latest version. The version is read inside
    /// an immediate transaction, which holds the write lock from its start:
    /// of several processes opening the file at once, one migrates and the
    /// others, waiting on the busy timeout, then find nothing left to do.
    fn migrate(&self) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(db_error)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        let version = usize::try_from(version).unwrap_or(usize::MAX);
        if version > MIGRATIONS.len() {
            return Err(StoreError::State(format!(
                "state.db was written by a newer tablecli (schema {version}, this build knows {})",
                MIGRATIONS.len()
            )));
        }
        if version == MIGRATIONS.len() {
            return Ok(());
        }
        for sql in &MIGRATIONS[version..] {
            tx.execute_batch(sql).map_err(db_error)?;
        }
        tx.pragma_update(
            None,
            "user_version",
            i64::try_from(MIGRATIONS.len()).unwrap_or(i64::MAX),
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    /// Saves (or replaces) a query by name.
    /// Columns hidden in the grid for `source` (a connection and table).
    pub fn hidden_columns(&self, source: &str) -> Result<Vec<String>> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT columns FROM hidden_columns WHERE source = ?1",
                params![source],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        Ok(text
            .map(|t| t.lines().map(str::to_owned).collect())
            .unwrap_or_default())
    }

    /// Remembers the hidden columns of `source`; an empty list forgets it.
    pub fn set_hidden_columns(&self, source: &str, columns: &[String]) -> Result<()> {
        if columns.is_empty() {
            self.conn
                .execute(
                    "DELETE FROM hidden_columns WHERE source = ?1",
                    params![source],
                )
                .map_err(db_error)?;
        } else {
            self.conn
                .execute(
                    "INSERT INTO hidden_columns (source, columns) VALUES (?1, ?2) \
                     ON CONFLICT (source) DO UPDATE SET columns = excluded.columns",
                    params![source, columns.join("\n")],
                )
                .map_err(db_error)?;
        }
        Ok(())
    }

    /// The column order remembered for `source` (empty: the table's own).
    pub fn column_order(&self, source: &str) -> Result<Vec<String>> {
        let text: Option<String> = self
            .conn
            .query_row(
                "SELECT columns FROM column_order WHERE source = ?1",
                params![source],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        Ok(text
            .map(|t| t.lines().map(str::to_owned).collect())
            .unwrap_or_default())
    }

    /// Remembers the column order of `source`; an empty list forgets it.
    pub fn set_column_order(&self, source: &str, columns: &[String]) -> Result<()> {
        if columns.is_empty() {
            self.conn
                .execute(
                    "DELETE FROM column_order WHERE source = ?1",
                    params![source],
                )
                .map_err(db_error)?;
        } else {
            self.conn
                .execute(
                    "INSERT INTO column_order (source, columns) VALUES (?1, ?2) \
                     ON CONFLICT (source) DO UPDATE SET columns = excluded.columns",
                    params![source, columns.join("\n")],
                )
                .map_err(db_error)?;
        }
        Ok(())
    }

    /// The catalog children cached for `path` of `connection` (JSON).
    pub fn catalog_cache(&self, connection: &str, path: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT entries FROM catalog_cache WHERE connection = ?1 AND path = ?2",
                params![connection, path],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)
    }

    /// Caches the catalog children of `path` of `connection`.
    pub fn set_catalog_cache(&self, connection: &str, path: &str, entries: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO catalog_cache (connection, path, entries, saved_at) \
                 VALUES (?1, ?2, ?3, CAST(strftime('%s', 'now') AS INTEGER)) \
                 ON CONFLICT (connection, path) DO UPDATE SET entries = excluded.entries, \
                 saved_at = excluded.saved_at",
                params![connection, path, entries],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Forgets the cached catalog of `connection` (e.g. when it's deleted).
    pub fn clear_catalog_cache(&self, connection: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM catalog_cache WHERE connection = ?1",
                params![connection],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn save_query(&self, q: &SavedQuery) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO saved_queries (name, sql, adapter, connection, saved_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT (name) DO UPDATE SET sql = excluded.sql, adapter = excluded.adapter, \
                 connection = excluded.connection, saved_at = excluded.saved_at",
                params![
                    q.name,
                    q.sql,
                    q.adapter,
                    q.connection,
                    i64::try_from(q.saved_at).unwrap_or(i64::MAX)
                ],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Saved queries by name, filtered by a case-insensitive substring of
    /// the name or SQL.
    pub fn saved_queries(&self, filter: &str) -> Result<Vec<SavedQuery>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT name, sql, adapter, connection, saved_at FROM saved_queries \
                 WHERE ?1 = '' OR instr(lower(name), lower(?1)) > 0 \
                    OR instr(lower(sql), lower(?1)) > 0 \
                 ORDER BY lower(name)",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map(params![filter], |r| {
                Ok(SavedQuery {
                    name: r.get(0)?,
                    sql: r.get(1)?,
                    adapter: r.get(2)?,
                    connection: r.get(3)?,
                    saved_at: u64::try_from(r.get::<_, i64>(4)?).unwrap_or(0),
                })
            })
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    /// Deletes a saved query.
    pub fn delete_saved_query(&self, name: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM saved_queries WHERE name = ?1", params![name])
            .map_err(db_error)?;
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
                // The latest run of each statement; pinned ones first.
                "SELECT h.at, h.profile_id, h.connection, h.adapter, h.sql, h.ok, h.ms, \
                        p.sql IS NOT NULL \
                 FROM history h LEFT JOIN history_pins p ON p.sql = h.sql \
                 WHERE h.id IN (SELECT max(id) FROM history GROUP BY sql) \
                   AND (?1 = '' OR instr(lower(h.sql), lower(?1)) > 0 \
                    OR instr(lower(h.connection), lower(?1)) > 0) \
                 ORDER BY p.sql IS NOT NULL DESC, h.id DESC LIMIT ?2",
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
                        pinned: r.get(7)?,
                    })
                },
            )
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    /// Pins `sql` to the top of the history, or unpins it; returns whether
    /// it is pinned now.
    pub fn toggle_pin(&self, sql: &str, now: u64) -> Result<bool> {
        let removed = self
            .conn
            .execute("DELETE FROM history_pins WHERE sql = ?1", params![sql])
            .map_err(db_error)?;
        if removed > 0 {
            return Ok(false);
        }
        self.conn
            .execute(
                "INSERT INTO history_pins (sql, pinned_at) VALUES (?1, ?2)",
                params![sql, i64::try_from(now).unwrap_or(i64::MAX)],
            )
            .map_err(db_error)?;
        Ok(true)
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

    /// A remembered setting.
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_error)
    }

    /// Remembers a setting.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Tabs saved for a connection, in order.
    pub fn load_tabs(&self, key: &str) -> Result<Vec<SavedTab>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT name, sql, cursor_row, cursor_col, active, view FROM tabs \
                 WHERE connection_key = ?1 ORDER BY position",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([key], |r| {
                Ok(SavedTab {
                    name: r.get(0)?,
                    sql: r.get(1)?,
                    cursor: (
                        usize::try_from(r.get::<_, i64>(2)?).unwrap_or(0),
                        usize::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                    ),
                    active: r.get(4)?,
                    view: r.get(5)?,
                })
            })
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db_error)
    }

    /// Replaces the tabs saved for a connection (an empty list deletes them).
    pub fn save_tabs(&self, key: &str, tabs: &[SavedTab]) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        tx.execute("DELETE FROM tabs WHERE connection_key = ?1", [key])
            .map_err(db_error)?;
        for (i, t) in tabs.iter().enumerate() {
            tx.execute(
                "INSERT INTO tabs (connection_key, position, name, sql, cursor_row, cursor_col, \
                 active, view) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    key,
                    i64::try_from(i).unwrap_or(i64::MAX),
                    t.name,
                    t.sql,
                    i64::try_from(t.cursor.0).unwrap_or(0),
                    i64::try_from(t.cursor.1).unwrap_or(0),
                    t.active,
                    t.view,
                ],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }

    /// Removes an entry from the recent connections (and its saved tabs).
    /// The file or server itself is untouched.
    pub fn forget_recent(&self, recent: &RecentConnection) -> Result<()> {
        let key = recent.key();
        self.conn
            .execute("DELETE FROM recent_connections WHERE key = ?1", [&key])
            .map_err(db_error)?;
        self.conn
            .execute("DELETE FROM tabs WHERE connection_key = ?1", [&key])
            .map_err(db_error)?;
        Ok(())
    }

    /// Whether the user trusted the project folder `dir` (a canonical path)
    /// with exactly this `content` of its `connections.toml`.
    pub fn project_trusted(&self, dir: &str, content: &str) -> Result<bool> {
        let trusted: Option<String> = self
            .conn
            .query_row(
                "SELECT content FROM trusted_projects WHERE dir = ?1",
                [dir],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        Ok(trusted.as_deref() == Some(content))
    }

    /// Records that the user trusts the project folder `dir` with this
    /// `content` of its `connections.toml` (replacing an earlier one).
    pub fn trust_project(&self, dir: &str, content: &str) -> Result<()> {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.conn
            .execute(
                "INSERT INTO trusted_projects (dir, content, trusted_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (dir) DO UPDATE SET content = excluded.content, \
                 trusted_at = excluded.trusted_at",
                params![dir, content, i64::try_from(at).unwrap_or(i64::MAX)],
            )
            .map_err(db_error)?;
        Ok(())
    }

    /// Forgets a saved connection's recency (when it is deleted).
    pub fn forget_profile(&self, profile_id: &str) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM recent_connections WHERE profile_id = ?1",
                [profile_id],
            )
            .map_err(db_error)?;
        self.conn
            .execute(
                "DELETE FROM tabs WHERE connection_key = ?1",
                [format!("profile:{profile_id}")],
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
    #[test]
    fn hidden_columns_round_trip() {
        let db = StateDb::in_memory().expect("db");
        assert!(db.hidden_columns("k/t").expect("read").is_empty());
        db.set_hidden_columns("k/t", &["a".into(), "b c".into()])
            .expect("save");
        assert_eq!(db.hidden_columns("k/t").expect("read"), ["a", "b c"]);
        db.set_hidden_columns("k/t", &[]).expect("forget");
        assert!(db.hidden_columns("k/t").expect("read").is_empty());
        db.set_column_order("k/t", &["b".into(), "a".into()])
            .expect("order");
        assert_eq!(db.column_order("k/t").expect("read"), ["b", "a"]);
        db.set_column_order("k/t", &[]).expect("forget");
        assert!(db.column_order("k/t").expect("read").is_empty());
        assert_eq!(db.catalog_cache("k", "[]").expect("read"), None);
        db.set_catalog_cache("k", "[]", "[1]").expect("cache");
        db.set_catalog_cache("k", "[]", "[2]").expect("replace");
        assert_eq!(
            db.catalog_cache("k", "[]").expect("read").as_deref(),
            Some("[2]")
        );
        db.clear_catalog_cache("k").expect("clear");
        assert_eq!(db.catalog_cache("k", "[]").expect("read"), None);
    }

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
            pinned: false,
        }
    }

    #[test]
    fn history_lists_each_statement_once_pinned_first() {
        let db = StateDb::in_memory().expect("open");
        db.record_query(&entry(0, "select 1")).expect("insert");
        db.record_query(&entry(1, "select 2")).expect("insert");
        db.record_query(&entry(3, "select 1")).expect("insert");
        let sqls = |db: &StateDb| -> Vec<String> {
            db.history("", 10)
                .expect("read")
                .into_iter()
                .map(|e| e.sql)
                .collect()
        };
        assert_eq!(sqls(&db), ["select 1", "select 2"], "latest run of each");
        assert!(db.toggle_pin("select 2", 5).expect("pin"));
        assert_eq!(sqls(&db), ["select 2", "select 1"]);
        assert!(db.history("", 10).expect("read")[0].pinned);
        assert!(!db.toggle_pin("select 2", 6).expect("unpin"));
        assert_eq!(sqls(&db), ["select 1", "select 2"]);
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

        db.forget_recent(&adhoc).expect("forget one");
        let list = db.recent_connections(10).expect("list");
        assert_eq!(list.len(), 1, "only that path is forgotten");
        assert_eq!(
            list[0].options.get("path").map(String::as_str),
            Some("/elsewhere/a.db")
        );
    }

    #[test]
    fn tabs_round_trip_per_connection() {
        let db = StateDb::in_memory().expect("open");
        let tab = |name: &str, active| SavedTab {
            name: name.into(),
            sql: format!("select '{name}';"),
            cursor: (0, 3),
            active,
            view: None,
        };
        db.save_tabs("profile:a", &[tab("one", false), tab("two", true)])
            .expect("save");
        db.save_tabs("profile:b", &[tab("other", true)])
            .expect("save");
        let a = db.load_tabs("profile:a").expect("load");
        assert_eq!(a, vec![tab("one", false), tab("two", true)]);
        db.save_tabs("profile:a", &[tab("two", true)])
            .expect("replace");
        assert_eq!(db.load_tabs("profile:a").expect("load").len(), 1);
        assert_eq!(
            db.load_tabs("profile:b").expect("load").len(),
            1,
            "other connection untouched"
        );
        db.forget_profile("a").expect("forget");
        assert!(db.load_tabs("profile:a").expect("load").is_empty());
    }

    /// A tab's view description comes back exactly as saved (opaque JSON,
    /// unicode, NULL).
    #[test]
    fn tab_views_round_trip() {
        let db = StateDb::in_memory().expect("open");
        let tab = |view: Option<&str>| SavedTab {
            name: "t".into(),
            sql: "erDiagram".into(),
            cursor: (0, 0),
            active: true,
            view: view.map(str::to_owned),
        };
        let tabs = [
            tab(Some(
                r#"{"kind":"diagram","parent":[{"kind":"schema","name":"café"}]}"#,
            )),
            tab(None),
            tab(Some(r#"{"kind":"from_the_future"}"#)),
        ];
        db.save_tabs("profile:a", &tabs).expect("save");
        assert_eq!(db.load_tabs("profile:a").expect("load"), tabs);
    }

    #[test]
    fn settings_round_trip() {
        let db = StateDb::in_memory().expect("open");
        assert_eq!(db.setting("layout.catalog_width").expect("get"), None);
        db.set_setting("layout.catalog_width", "40").expect("set");
        db.set_setting("layout.catalog_width", "44")
            .expect("replace");
        assert_eq!(
            db.setting("layout.catalog_width").expect("get").as_deref(),
            Some("44")
        );
    }

    #[cfg(unix)]
    #[test]
    fn state_files_are_private_and_corrected_on_open() {
        use std::os::unix::fs::PermissionsExt;

        use crate::private::mode;
        let dir = std::env::temp_dir().join(format!(
            "tablecli-state-mode-{}-{}",
            std::process::id(),
            crate::new_profile_id()
        ));
        let db = StateDb::open(&dir).expect("open");
        db.record_query(&entry(0, "select 1")).expect("insert");
        assert_eq!(mode(&dir), 0o700);
        for name in ["state.db", "state.db-wal", "state.db-shm"] {
            assert_eq!(mode(&dir.join(name)), 0o600, "{name}");
        }
        drop(db);

        // A state.db (and folder) from before, readable by everyone.
        let lax = std::fs::Permissions::from_mode(0o644);
        std::fs::set_permissions(dir.join("state.db"), lax).expect("chmod");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let db = StateDb::open(&dir).expect("reopen");
        assert_eq!(mode(&dir.join("state.db")), 0o600);
        assert_eq!(mode(&dir), 0o700);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn projects_are_trusted_for_one_content() {
        let db = StateDb::in_memory().expect("open");
        assert!(!db.project_trusted("/p/.tablecli", "a").expect("read"));
        db.trust_project("/p/.tablecli", "a").expect("trust");
        assert!(db.project_trusted("/p/.tablecli", "a").expect("read"));
        assert!(
            !db.project_trusted("/p/.tablecli", "a ").expect("read"),
            "changed"
        );
        assert!(
            !db.project_trusted("/q/.tablecli", "a").expect("read"),
            "another folder"
        );
        db.trust_project("/p/.tablecli", "b").expect("trust again");
        assert!(!db.project_trusted("/p/.tablecli", "a").expect("read"));
        assert!(db.project_trusted("/p/.tablecli", "b").expect("read"));
    }

    /// Opens `dir` from `threads` threads released together; returns the
    /// errors.
    fn open_at_once(dir: &Path, threads: usize) -> Vec<String> {
        let barrier = std::sync::Barrier::new(threads);
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        StateDb::open(dir).map(drop).map_err(|e| e.to_string())
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().expect("thread").err())
                .collect()
        })
    }

    fn temp_state_dir(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "tablecli-{name}-{}-{}",
            std::process::id(),
            crate::new_profile_id()
        ))
    }

    /// Several tablecli processes starting at the same moment on a state
    /// folder that doesn't exist yet: every one opens it.
    #[test]
    fn many_openers_of_a_new_folder_all_succeed() {
        for _ in 0..10 {
            let dir = temp_state_dir("state-race");
            let errors = open_at_once(&dir, 16);
            assert!(errors.is_empty(), "{} failed: {errors:?}", errors.len());
            let db = StateDb::open(&dir).expect("open");
            let v: i64 = db
                .conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .expect("version");
            assert_eq!(usize::try_from(v).ok(), Some(MIGRATIONS.len()));
            drop(db);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// The same on a `state.db` one migration behind (a new version's first
    /// start, twice at once): the migration runs once.
    #[test]
    fn many_openers_of_an_older_schema_all_succeed() {
        for _ in 0..10 {
            let dir = temp_state_dir("state-migrate-race");
            {
                let db = StateDb::open(&dir).expect("open");
                db.record_query(&entry(0, "select 42")).expect("insert");
                // Undo the last migration, as an older tablecli left it.
                db.conn
                    .execute_batch(&format!(
                        "DROP TABLE trusted_projects; PRAGMA user_version = {};",
                        MIGRATIONS.len() - 1
                    ))
                    .expect("downgrade");
            }
            let errors = open_at_once(&dir, 16);
            assert!(errors.is_empty(), "{} failed: {errors:?}", errors.len());
            let db = StateDb::open(&dir).expect("open");
            assert_eq!(db.history("", 10).expect("read")[0].sql, "select 42");
            assert!(!db.project_trusted("/p", "a").expect("migrated"));
            drop(db);
            let _ = std::fs::remove_dir_all(&dir);
        }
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
