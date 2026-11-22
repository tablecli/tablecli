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

## Amended 2026-11-22 (milestone 26.3): one run at a time on a connection

Each tab runs in a task of its own, and tabs on one connection share it.
On Postgres the statements of two tabs went down the one session
interleaved: a query wrapped in a cursor's own `BEGIN … COMMIT`, run in
one tab while another applied grid edits, committed half of the edits,
and the apply then said nothing was changed (reproduced). MySQL and SQLite
already ran one statement at a time inside the adapter, but between the
statements of a run, and `Esc` in the second tab cancelled the first
tab's statement.

The application now gives each connection to one thing at a time: a run
(every statement of it, the `BEGIN` it opens and the `ROLLBACK` after a
failure), an import, an export that reads the rows again, a plan. A run
asked for while the connection is busy waits in a queue kept by the UI
state (`App::queued`), visibly; `Esc` takes it out of the queue. When the
turn is given back (the run's `Finished` message, the end of the import),
the oldest waiting run starts, and only then decides whether it opens a
transaction (manual commit, or an apply's own `BEGIN … COMMIT`): the state
may have changed while it waited. An import, an export or a plan asked for
while the connection is busy is refused with a message rather than queued.
A transaction left open between runs doesn't hold the connection. Catalog
loads, counts and structure reads don't take a turn: they are single reads
that tablecli writes, and making the catalog wait for a long query would
freeze it.

Alternatives:

- **An async lock per connection, held by the run's task.** The task
  would wait for the lock, so a closed tab's run would free it by
  ending, whatever happened. But the run's statements (its `BEGIN`, an
  apply's wrapping) are decided before the task starts: after the wait
  they may be wrong (a second `BEGIN` commits the open transaction on
  MySQL). Asking the UI again from the task when the lock is taken is a
  round trip through the message loop for the same result.
- **Serialising inside each adapter.** It would keep statements whole but
  not runs: a run is several statements, and the transaction around them
  is the application's.
- **Refusing a second run on a busy connection.** Simpler, but a tab
  browsing a table while another runs a long query would fail instead of
  waiting a moment.

Consequences: a run's tab changes (results cleared, a browse step taken)
only when it starts, not when it is asked for. A turn is held by a run
until its task reports `Finished`, even if its tab is closed meanwhile
(the cancel sent then ends it sooner where the adapter can cancel). A
waiting run on a connection closed meanwhile doesn't start; its tab says
so.
