# 0003 — Tokio + streaming `RowSink`; sync drivers on dedicated threads

- **Status:** Accepted (2026-11-09)

## Context
Comparable tools often don't stream results: they materialise up to 100k rows
before showing anything, or run queries on the UI thread. Some drivers are
async (tokio-postgres, mysql_async), others blocking and `!Sync` (rusqlite, duckdb).

## Decision
- A small multi-threaded Tokio runtime hosts the UI loop and database tasks.
- `Connection::execute(sql, sink)` pushes rows into a `RowSink`, which batches rows
  over a bounded channel, applies the row limit with a `limit + 1` probe, and tells
  the adapter to stop (`ControlFlow::Break`) when the limit is reached or the
  consumer went away. Back-pressure comes from the bounded channel.
- Blocking drivers implement a synchronous `BlockingConnection`; core runs it on a
  dedicated OS thread that owns the connection and exposes it as an async
  `Connection`. Cancellation uses each driver's interrupt mechanism through a
  `Canceller` that is callable from any thread.
- Whether a statement produced rows is decided by the driver (column metadata), not
  by inspecting the first SQL keyword.

## Alternatives
- **`execute -> Vec<Row>`:** simplest, but blocks first paint on large results and
  forces a hard memory cap.
- **Pull-based cursor (`fetch_batch(n)`):** natural for async drivers, but a
  rusqlite `Statement` borrows its `Connection`, so a cursor cannot outlive the call
  without self-referential types. A push sink works for both models.
- **`async fn` in traits without `async-trait`:** native AFIT is not yet
  dyn-compatible, and the registry needs `dyn Adapter`. `async-trait` costs one box
  per call, which is negligible next to a network round trip.

## Consequences
- Results render as they arrive, memory is bounded by the row limit.
- Adapters must check the sink's return value and stop fetching on `Break`.

## Amended 2026-11-22 (milestone 25.11): the rows a statement changed

`ExecSummary::rows_affected` is "when the driver reports it". In practice
every SQL adapter with transactions (SQLite, Postgres, MySQL, SQL Server,
DuckDB) reports counts above zero only, so that a `CREATE TABLE` shows
`OK` rather than `0 rows affected`; ClickHouse's count is what the server
says it wrote, DynamoDB reports none. Applying grid edits now relies on
the count: each generated statement must change exactly one row, or the
transaction the apply opened is rolled back. On a connection with
transactions a missing count is read as zero; on one without, as unknown,
and the statement as applied (nothing could be rolled back there anyway).
Reporting `Some(0)` for every statement that writes was the cleaner
contract, but no adapter can tell a write from DDL by itself without
classifying statements, which is the app's job, not each driver's. MySQL
counts matched rows (`CLIENT_FOUND_ROWS`), like the others: by default it
counts only the rows whose value differed, so an `UPDATE` to an equal
value (`1.5` for `1.50`) looked like a row that was gone. The status line
after a hand-written `UPDATE` on MySQL now says how many rows matched.
