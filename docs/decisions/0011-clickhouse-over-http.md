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

## Strings that aren't UTF-8, and wide integers (2026-11-22)

A ClickHouse `String` is bytes, and the JSON formats write them as they
are, UTF-8 or not; integers of 128 and 256 bits are written as bare
numbers that a JSON library reads as `f64`. The adapter reads response
lines as bytes and splits each row into its cells' raw text itself,
without a JSON library: a `String` that is UTF-8 is text, one that isn't
is shown as bytes; a number keeps the digits the server wrote, also
inside arrays, tuples and maps, which are shown as the server's own JSON
text (with the parts of a string that aren't UTF-8 marked, as there the
value is text). Bytes rather than text with the invalid parts marked,
because a String that isn't UTF-8 is mostly a hash or another binary
value, which marking would destroy, while text with a stray byte is
still legible as bytes and loses nothing. The catalog, which needs text,
marks what isn't UTF-8.
