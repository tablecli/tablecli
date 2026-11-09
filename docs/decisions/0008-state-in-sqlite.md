# 0008 — Application state in SQLite (`state.db`), configuration in TOML

- **Status:** Accepted (2026-11-09). Supersedes the `history.toml` approach
  shipped earlier the same day (never released).

## Context
Query history was first stored as `[[query]]` blocks appended to
`history.toml`. More state is coming: recent connections, catalog cache,
editor buffers, expanded nodes. Several tablecli processes may run at once,
and history needs filtering and search.

## Decision
- **Configuration stays in TOML** in the config dir: `connections.toml` now;
  settings, keymaps and themes later. It is hand-editable, dotfile-friendly
  and diffable, and remains the single source of truth for connections
  (no copy of names/ids in the database, so nothing to keep in sync).
- **State goes in one SQLite database**, `state.db` in the state dir
  (`~/.local/state/tablecli`), opened in WAL mode with a 1 s busy timeout.
  It references saved connections by profile id only.
- **Schema versioned with `PRAGMA user_version`**; migrations are an
  append-only list of SQL scripts. A database from a newer tablecli is
  refused rather than modified.
- **History** table with indexes on time and profile; pruned to 10,000 rows on
  open; searched with `instr(lower(..))` (no LIKE escaping issues).
- Later schema versions added `recent_connections` (v2) and `tabs` (v3),
  keyed by `profile:<id>` or the ad-hoc target's non-secret options.

## Alternatives
- **Append-only TOML/JSON lines:** simple but unsafe with concurrent
  processes (interleaved appends, racing compaction) and needs a full load to
  search.
- **Everything in SQLite, including connections:** loses hand-editing and
  versioning of config; partial duplication (names/ids) creates two sources
  of truth.
- **sled/redb or other embedded KV stores:** no SQL for ad-hoc queries and an
  extra dependency, while `rusqlite` (bundled) is already in the build.

## Consequences
- `tablecli-store` depends on `rusqlite` (bundled) even in builds without the
  SQLite adapter (~1.5 MB).
- History writes run on the UI task; they are single-row inserts (sub-ms) and
  the busy timeout bounds the worst case.
