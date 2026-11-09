# 05 — Postgres adapter

## Scope
- `tokio-postgres` with `rustls` (pure Rust TLS, platform roots via
  `rustls-native-certs`).
- Options: host, port (5432), database, user, password (Secret), sslmode
  (`disable`/`prefer`/`require`), application name.
- URL parsing for `postgres://` / `postgresql://`.
- Execution with the simple query protocol for multi-type text results, or the
  extended protocol with typed decoding for common types (bool, ints, floats,
  numeric, text, bytea, date/time/timestamp(tz), uuid, json(b), arrays). Decide in
  the plan's ADR after a spike.
- Catalog: databases → schemas → tables / views / materialized views / functions /
  sequences → columns, indexes.
- Cancellation via `CancelToken`. DDL for tables reconstructed from the catalog,
  views via `pg_get_viewdef`, functions via `pg_get_functiondef`.

## Done when
Integration tests run against a local Postgres when `TABLECLI_TEST_POSTGRES_URL`
is set.
