# Milestone 13 — measured, and bigger servers

Goal: numbers that back "fast and light", the most requested database we
don't speak yet, queries on huge Postgres tables that stop when the grid is
full, and JSON that can be explored instead of read.

| # | Task | Status |
|---|---|---|
| 13.1 | Shortcuts that reach the app on macOS (Ctrl everywhere, ⌘ where it arrives); a click outside a dialog closes it | Done |
| 13.2 | Benchmarks: startup time, memory, time to the first rows and to a million rows, binary size; a script anyone can rerun | Planned |
| 13.3 | SQL Server adapter (TDS, pure Rust): catalog, DDL, cancel, read-only, tests in a container | Planned |
| 13.4 | Postgres: queries with a row limit read through a server-side cursor, so the server stops sending at the limit | Planned |
| 13.5 | JSON tree in the cell viewer: fold and unfold objects and arrays, copy a value or its path | Planned |

Notes:

- 13.2 measures the release binary against generated SQLite and Postgres
  data; results live in `docs/benchmarks.md` with the machine and versions,
  and the script in `scripts/bench.sh` so they can be reproduced. No
  comparison with other tools yet (that waits for going public).
- 13.3 follows `docs/adapters.md`: its own crate, a feature, one registry
  line. The driver must be MIT/Apache-2.0 and use rustls.
- 13.4 applies only to `SELECT`/`WITH`/`VALUES`/`TABLE` statements with a
  row limit. Outside a transaction the cursor runs in its own
  `BEGIN … COMMIT`; inside the user's transaction it uses a savepoint so a
  statement that can't be a cursor falls back to the plain path without
  aborting the user's transaction.
