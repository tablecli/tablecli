# 02 — SQLite adapter (reference implementation)

**Goal:** the first real adapter, written as the template every other adapter
copies.

## Scope
- `tablecli-sqlite` using `rusqlite` (`bundled`), implemented as a
  `BlockingConnection`.
- Options: `path` (Path, required; `:memory:` allowed), `read_only` (Bool).
- URL parsing: `sqlite:path`, `sqlite://path`, bare `*.db`/`*.sqlite`/`*.sqlite3`
  paths handled by the CLI.
- Execution streams rows through the sink; column types from declared types;
  DML reports affected rows.
- Catalog: databases (`main`, attached, `temp`) → tables / views → columns
  (type, PK, not null) and indexes.
- Cancellation via `InterruptHandle`.
- DDL from `sqlite_master.sql`; preview SQL `SELECT * FROM "t" LIMIT n`.
- An "Adding an adapter" guide in `docs/adapters.md` based on this crate.

## Done when
Integration tests against an in-memory database cover execute, truncation,
cancellation, catalog and DDL.
