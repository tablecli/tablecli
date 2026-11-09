# 06 — DuckDB adapter

## Scope
- `duckdb` crate (`bundled`), `BlockingConnection` like SQLite.
- Options: path (or `:memory:`), read_only.
- Catalog via `duckdb_databases()`, `duckdb_schemas()`, `duckdb_tables()`,
  `duckdb_views()`, `duckdb_columns()`.
- Values from DuckDB's typed API, including lists, structs (as JSON-ish text),
  decimals, hugeint, intervals.
- Cancellation via `InterruptHandle`.

## Done when
Integration tests against an in-memory database pass; release binary size noted in
the changelog.
