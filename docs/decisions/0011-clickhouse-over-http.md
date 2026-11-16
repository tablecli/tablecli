# 11. ClickHouse over the HTTP interface

## Context

ClickHouse offers a native TCP protocol (port 9000) and an HTTP interface
(8123, 8443 with TLS). Rust clients exist for both; the native ones are
large, async-runtime specific and track server versions closely.

## Decision

The adapter speaks HTTP with `ureq` (blocking, rustls + ring, run on Tokio's
blocking pool), one request per statement, results as
`JSONCompactEachRowWithNamesAndTypes` read line by line. No session is
used. Cancelling sends `KILL QUERY` for the statement's `query_id`.

## Alternatives

- The native protocol: faster for very large results, but a heavy, less
  stable dependency, and blocked by many proxies and managed services.
- The official `clickhouse` crate (HTTP, RowBinary): built around typed
  structs known at compile time, not ad-hoc queries.
- HTTP sessions (`session_id`): keep `USE`/`SET`, but a session runs one
  query at a time, so catalog loads would wait for (or fail during) a
  running query.

## Consequences

- Works with ClickHouse Cloud and behind HTTP proxies; small binary cost.
- JSON is slower to decode than RowBinary; fine for a browser that shows
  thousands of rows, not for bulk export of billions.
- `USE db` and `SET x = y` don't persist between statements; settings can
  go in the statement (`SETTINGS …`), the database in the connection.
