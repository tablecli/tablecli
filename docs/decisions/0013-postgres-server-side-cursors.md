# 13. Postgres reads limited results through a server-side cursor

## Context

The grid keeps at most a set number of rows (10,000 by default). The
Postgres adapter streamed every query with the extended protocol and
stopped reading at the limit, but the protocol has no way to stop a
running `Execute` short of cancelling it: the driver had to read and throw
away the rest of the result before the session could run anything else.
`SELECT * FROM events` on a hundred-million-row table kept the server, the
network and the session busy long after the grid was full.

## Decision

A statement that returns rows (`SELECT`, `WITH`, `VALUES`, `TABLE`) and
runs with a row limit is wrapped in `DECLARE tablecli_cursor NO SCROLL
CURSOR FOR …` and read with `FETCH FORWARD 1000`, until the cursor is
exhausted or the grid is full; then `CLOSE`.

- Outside a transaction the cursor gets its own `BEGIN … COMMIT` (a
  cursor needs a transaction block), sent in the same round trip as the
  `DECLARE`. Committing keeps autocommit semantics for statements with side
  effects (`SELECT nextval(…)`); an error rolls back, as autocommit would.
- Inside the user's transaction (tracked from the `BEGIN`/`COMMIT`
  statements the session runs) a savepoint goes around the `DECLARE`, so a
  statement the server refuses as a cursor doesn't abort the user's
  transaction.
- If `DECLARE` fails (a data-modifying `WITH`, `SELECT … INTO`, or an
  error in the statement), the statement runs on the plain path, which
  also reports a genuine error. `DECLARE` only plans the query, so nothing
  runs twice.
- Without a limit (exports, browsing, which adds its own `LIMIT`), the
  plain path is used.

## Alternatives

- Protocol-level portals with a row count (`Execute` with `max_rows`):
  the same effect without SQL text, but `tokio-postgres` only exposes them
  on a `Transaction`, which needs exclusive access to the client that the
  adapter shares with catalog loads.
- Cancelling the query when the limit is reached: the session recovers
  sooner, but the server has already done much of the work, and a cancel
  races with the next statement.
- Appending `LIMIT n+1` to the user's SQL: breaks on statements that
  already have one, on `UNION`s and `FOR UPDATE`, and changes the plan the
  user is looking at.

## Consequences

- A limited query on a huge table returns as soon as the grid is full,
  and the server stops producing rows.
- Two to three extra round trips per query (open + declare, prepare the
  fetch, close + commit): unnoticeable locally, a few milliseconds more on
  a distant server.
- A `SELECT` with side effects in autocommit mode commits at the end
  instead of statement by statement; the result is the same.
- If a transaction is opened in a way the adapter doesn't see (inside a
  function), a cursor's `COMMIT` would end it; `BEGIN` inside a function
  isn't allowed in Postgres, so this doesn't arise in practice.
