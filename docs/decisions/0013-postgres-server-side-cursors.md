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

## Amended (2026-11-22): a session lost inside a transaction

The transaction state tracked here also decides what a reconnect may do.
The adapter used to open a closed session again on the next statement
whatever the state; inside a transaction that ran the rest of the user's
transaction, `COMMIT` included, on a new session in autocommit, and the
first part was silently gone.

Decision: when the session is found closed while a transaction was open,
the statement is not run and fails with `Error::TransactionLost` (a new
core variant); the transaction is no longer tracked as open, and the next
statement reconnects as before. A statement interrupted by the loss
(closed socket, or a `FATAL` from the server) fails with the same error.
A catalog load may still reconnect first; it leaves a flag so the next
statement reports the loss. The application resets its own "transaction
open" mark when it sees this error.

Alternatives: a `Query` error with a recognisable message (the app would
have to match text to reset its state); refusing to reconnect until the
user reconnects by hand (no gain: the transaction can't be recovered);
asking the server for the transaction status of each statement (the
driver doesn't expose the `ReadyForQuery` status).

Consequences: after a loss inside a transaction exactly one statement
fails before the session is usable again, and nothing of the user's runs
on the new session before they've been told. A transaction opened in a
way the adapter doesn't see (see above) is still lost silently. If the
loss is noticed only after a statement already failed for it with the
driver's own error (the socket closed a moment later), the next statement
reports it instead.
