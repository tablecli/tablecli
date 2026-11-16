# Milestone 14 — loose ends, then what users ask for

Goal: finish SQL Server and the small known issues, cut a release
candidate for testing, then the most requested result and catalog
features.

| # | Task | Status |
|---|---|---|
| 14.1 | SQL Server: `GO` batch separator, EXPLAIN (estimated plan), a smaller binary (no second TLS crypto library) | Planned |
| 14.2 | Plugins: a slow first start (macOS scanning a new binary) doesn't fail the probe | Done |
| 14.3 | Postgres: `timestamptz` shown in the session time zone | Done |
| 14.4 | Release candidate 0.1.0-rc.3 (on the maintainer's signal) | Planned |
| 14.5 | Compare two result sets: rows only in one, rows that differ | Done |
| 14.6 | Export to Parquet | Planned |
| 14.7 | Reorder columns, remembered per table (with hiding, 12.5) | Done |
| 14.8 | Foreign keys as a Mermaid diagram (`:erd`), to paste into docs | Done |
| 14.9 | Catalog cache on disk per connection: a big schema opens instantly, refreshed in the background | Done |

Notes:

- 14.1: `GO` splits a script into batches only for SQL Server (a line
  holding just `GO`, optionally with a count), so procedure bodies with
  `;` run whole.
  Done: once a `GO` line appears, batches are cut at `GO` only; without
  one, `;` splits as before. EXPLAIN reads showplan XML (estimated, and
  actual with `analyze`) through the new optional `Connection::plan`.
  aws-lc-rs can't be removed without changing tiberius (it enables
  `tokio-rustls`' defaults and calls aws-lc-rs in its code); it costs
  1.8 MB, see ADR 0012.
- 14.6 must not pull a large dependency into the default build; if
  Parquet needs Arrow, it ships behind a feature or through the DuckDB
  plugin.
