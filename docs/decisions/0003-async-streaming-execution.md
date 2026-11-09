# 0003 — Tokio + streaming `RowSink`; sync drivers on dedicated threads

- **Status:** Accepted (2026-11-09)

## Context
Neither another terminal SQL IDE nor other tools streams results: both materialise up to 100k rows
before showing anything. simple browsers runs queries on the UI thread. Some drivers are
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
