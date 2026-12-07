# 19. A row limit stops the query on MySQL; SQL Server still reads the rest

Amends [0012](0012-sqlserver-driver.md) (its "Rows past the limit" and the
rejected `SET ROWCOUNT`), with the experiment that decides it.

## Context

The grid keeps at most the row limit (10,000 by default). Postgres reads a
limited statement through a server-side cursor, so the server stops at the
limit ([0013](0013-postgres-server-side-cursors.md)). The MySQL and SQL
Server adapters stopped keeping rows at the limit but went on reading:
the session can't take the next statement until the reply has been read to
its end, so the whole result crossed the network. Measured on local
containers with a debug build, `select * from big` (1,000,000 rows) with
`--limit 10000`: MySQL 8.4 and MariaDB 11 took 1.55 s and sent 45.2 MB;
SQL Server 2022 (emulated on arm64) took 6.1 s, against 0.17 s for the same
query with `TOP 10001`.

## Decision

### MySQL and MariaDB: `sql_select_limit`

Before a statement runs with a row limit, the adapter sets the session's
`sql_select_limit` to the limit plus one (the row that tells "exactly the
limit" from "more"); before one without a limit (headless export, the
re-run for export) it sets it back to `DEFAULT`. It remembers what it set,
so an unchanged limit costs no round trip. The side connection for the
catalog is not touched.

Checked on MySQL 8.4 and MariaDB 11 with the variable at 6 and a 100-row
table, the variable caps only the rows a top-level `SELECT` sends:

- capped: a plain `SELECT`, `WITH … SELECT`, a `UNION ALL`, a view, a
  prepared statement run with `EXECUTE`;
- not capped, same answer as without it: `COUNT(*)` and other aggregates,
  a subquery in the select list or in `FROM` or `IN`, a stored function
  (also one reading through a subquery), a `SELECT` inside a procedure (a
  `CALL` returns all its rows, and a cursor loop in a procedure counts all
  100), `INSERT … SELECT`, `CREATE TABLE … AS SELECT`, `SELECT … INTO
  @var`, window functions, `SHOW`;
- `UPDATE` and `DELETE` are not limited by it;
- a statement's own `LIMIT` wins, above or below the variable (`LIMIT 50`
  returns 50 rows, `LIMIT 3` returns 3).

A statement that names `sql_select_limit` (setting or reading it) hands it
to the user: the adapter sets it back to `DEFAULT` once, before that
statement, and leaves it alone for the rest of the session.

### SQL Server: unchanged

`SET ROWCOUNT n` around plain reads was tried on SQL Server 2022 with
`n = 6` and a 100-row table. It changes answers:

| Read | Answer |
|---|---|
| `SELECT COUNT(*) FROM t` | 100 |
| `SELECT COUNT(*)` from an inline table-valued function, a view, a subquery, `IN (subquery)`, a window function, `STRING_AGG`, `FOR JSON` | 100 (right) |
| `SELECT COUNT(*) FROM mstvf()`, a multi-statement table-valued function whose body inserts the rows | **6** |
| `SELECT COUNT(*) FROM v` where the view counts over that function, or a CTE over it | **6** |
| `SELECT dbo.f()`, a scalar function that inserts into a table variable and counts it | **6** |
| `SELECT dbo.f()`, a scalar function that adds up rows with `SELECT @n = @n + 1 FROM t` | **6** |

`ROWCOUNT` applies inside function bodies, to their inserts and variable
assignments, so a read's answer depends on the row limit without any sign
of it. A wrong count is worse than a slow query: `SET ROWCOUNT` is not
used. The integration test checks that a limited read of these functions
counts everything, so it fails if `ROWCOUNT` is ever set around a read.

Another way that keeps the session was tried by hand: an API server cursor
(`sp_cursoropen` with a fast-forward cursor, then `sp_cursorfetch` of the
limit plus one rows, then `sp_cursorclose`, all in one batch). It counts the
function right (100), and on a plain scan it stops early (0.66 s against
6.4 s for 1,000,000 rows in `sqlcmd`). But the server may run a cursor with
a different plan: `ORDER BY` on an unindexed column took 22.5 s through the
cursor against 12.1 s as a plain query (and 3.9 s with `TOP`). It also
takes a single `SELECT` only, reports errors and metadata its own way, and
would be a second execution path for every limited read. Not adopted: it
trades a slow query for another slow query, chosen by the plan, and the
gain is for an experimental adapter.

So SQL Server keeps reading and dropping the rows past the limit, as 0012
decided; opening a table still adds `TOP`, so browsing isn't affected.

## Alternatives

- **Appending `LIMIT n+1` or `TOP n+1` to the user's SQL:** rejected as in
  0013; it breaks statements that have one, `UNION`s, `ORDER BY` with
  `OFFSET`, and changes the plan the user is looking at.
- **Cancelling at the limit** (`KILL QUERY` on MySQL, an attention on SQL
  Server): the server has already done much of the work; on SQL Server an
  attention costs the session (0012).
- **MySQL: `SET STATEMENT sql_select_limit = n FOR …`** per statement:
  MariaDB only, and it is SQL text wrapped around the user's.
- **SQL Server: `SET ROWCOUNT`:** changes answers, above.
- **SQL Server: API server cursors:** slower for some queries, above.

## Consequences

- On MySQL and MariaDB a limited `select * from big` over 1,000,000 rows
  returns in 80 ms instead of 1.55 s, and the server sends 0.43 MB instead
  of 45.2 MB.
- One extra round trip the first time a session runs with a limit, and
  when the limit changes (a headless export after limited statements).
- A `SELECT … FOR UPDATE` run with a limit stops like any other `SELECT`,
  so it may lock only the rows it reads up to the limit, as a cursor on
  Postgres does.
- A statement with its own `LIMIT` above the row limit, or a procedure's
  result sets, are still read to the end.
- A procedure that sets `sql_select_limit` itself goes unseen: its value
  stays until the row limit of a statement changes, and is then replaced
  by the adapter's.
- On SQL Server a hand-written query far past the row limit still
  transfers its whole result before the next statement runs.

## Amended 2026-11-20: only plain reads are capped

Found when the change was checked again before merging. The list above
is about the rows a statement returns; the variable does more than that.
With `sql_select_limit` at 6 and the same 100-row table, on MySQL 8.4:

| Statement | With the cap |
|---|---|
| `SELECT * FROM t INTO OUTFILE '…'` | the file has **6** rows |
| `EXPLAIN FORMAT=TREE SELECT …`, `EXPLAIN ANALYZE SELECT …` | the plan starts with **`Limit: 6 row(s)`**, and the sort under it is a top-6 sort |
| `SELECT id FROM t FOR UPDATE` | **6** row locks, not one for every row |
| `SELECT f(id) FROM t`, `f` a function that writes | `f` runs **6** times |
| `SELECT … ; SELECT FOUND_ROWS()` | **6** |

A file cut short without a word is the kind of wrong answer this record
refused for SQL Server, and a plan with a `Limit` the statement doesn't
have misleads whoever reads it. So the adapter now sorts statements three
ways before it runs them with a row limit:

- **Capped:** a statement that starts with `SELECT`, `WITH`, `TABLE` or
  `VALUES` (after parentheses) and has none of the bare words `INTO`,
  `UPDATE`, `SHARE` and `DELETE` anywhere in it: no `SELECT … INTO`, no
  locking read, no `WITH … UPDATE` or `WITH … DELETE`. One that uses such
  a word as an unquoted name isn't capped: slower, never wrong. Nor is
  one with an executable comment (`/*! … */`), which is code the
  tokenizer doesn't read.
- **Left as the session is:** `INSERT`, `UPDATE`, `DELETE`, `REPLACE`,
  the transaction statements and `USE`. The cap has no effect on them
  (the integration test runs each kind of DML right after a capped read), so an edit
  between two reads costs no round trip.
- **Everything else runs with the cap lifted:** `EXPLAIN`, `CALL`,
  `EXECUTE`, `SHOW`, `SET`, DDL and whatever isn't known. This replaces
  "a prepared statement run with `EXECUTE`" in the capped list above.

What stays: a capped read that calls a function with side effects calls
it for the rows up to the limit only, and `FOUND_ROWS()` after a capped
read counts those rows; a cursor on Postgres does the same (0013). The
"`SELECT … FOR UPDATE` may lock only the rows up to the limit" under
Consequences no longer holds: a locking read is read to its end.

## Amended 2026-11-20: a read that changes something is not capped

"What stays" above left one thing changed for a statement written before
the cap: `SELECT f(id) FROM t`, with `f` a function that writes, ran `f`
for every row and then ran it for the rows up to the limit. That is a
write cut short, and nothing said so. Where the statement shows that it
changes something for each row, it now runs with the cap lifted:

- it assigns a user variable (`@n := …`);
- it takes a sequence's next value (`NEXTVAL(s)`, `NEXT VALUE FOR s`,
  `s.nextval`, `SETVAL`) or calls `GET_LOCK`, `RELEASE_LOCK`,
  `RELEASE_ALL_LOCKS`, or `LAST_INSERT_ID` with an argument;
- it calls a stored function, unless the function is declared `NO SQL` or
  `READS SQL DATA`. A function declared nothing is `CONTAINS SQL`, which
  says nothing either way, so it counts. (`DETERMINISTIC`, which a server
  with a binary log asks for, says nothing about writing.)

The statement can't say which of the names it calls are stored functions,
so the adapter asks: the names of the functions that may change something
come from `information_schema.ROUTINES` on the side connection, all
schemas together, and are kept for a minute. A statement that may change
them (`CREATE`, `ALTER`, `DROP`, `CALL`, `EXECUTE`, `GRANT`, `REVOKE`, one
with an executable comment, anything that can't be told) forgets them, so
a function created in the session is seen by the next read. If the names
can't be read within three seconds, a read that calls anything runs
uncapped, and they are tried again ten seconds later.

Checked on MySQL 8.4 and MariaDB 11 with a 100-row table and a row limit
of 5: a function that inserts a row per call has been called 100 times,
a counter in a user variable is at 100, 100 locks are held; each was 6
before. A read calling a function declared `NO SQL` still stops at the
limit.

Alternatives:

- **Leave it**, as Postgres, SQLite and DuckDB do: there the rows past
  the limit are never computed either (a cursor, or rows made on demand),
  and never were. On MySQL they were computed until 22.1, so leaving
  it changes what existing statements do. This makes MySQL the adapter
  that runs such a read to its end.
- **Lift the cap for any function the adapter doesn't know as built in:**
  no query, but a list of several hundred names that differs by server
  and version, and wrong the day one is missing.
- **Trust nothing declared:** every stored function lifts the cap. Then
  a schema with pure helper functions loses the cap on most of its reads.

Consequences:

- A read that calls such a function over a large table is as slow as
  before 22.1: the whole result crosses the network and is dropped past
  the limit.
- One small query a minute on the side connection while reads that call
  functions are being run with a limit.
- Not seen: a function called inside a view the statement reads, a
  function created in another session less than a minute ago, a function
  that writes though declared `READS SQL DATA` or `NO SQL`, and loadable
  functions (UDFs). Those stop at the limit, as in 22.1.
- `FOUND_ROWS()` after a capped read still counts the rows up to the
  limit.

## Amended (2026-11-22): a new session when the old one is closed

The MySQL adapter kept one session for statements for its whole life: once
the server closed it (`KILL`, `wait_timeout`, a restart), every later
statement failed until the connection was opened again by hand. It now
opens a new session for the statement after the one that found the old
one closed (milestone 26). The new session has the server's default
`sql_select_limit`, and the adapter's record of it starts over; a session
setting of the user's (`USE`, `SET`, a temporary table) is gone with the
old session, as in the `mysql` client's reconnect. A transaction open on
the old session is reported with `Error::TransactionLost` by the
statement that finds out; a statement not yet sent when the session was
found closed (only `sql_select_limit` had been set) runs on the new
session when no transaction was open, and isn't run when one was.
`KILL QUERY` names the new session.

Rejected: retrying the statement that met the closed session (it may have
run); a `COM_PING` before each statement to find a closed session before
sending anything (a round trip a statement).

## Amended 2026-12-07: what asks about the statement before keeps the session's cap

The adapter's `SET SESSION sql_select_limit` is a statement of its own.
Checked on MySQL 8.4 and MariaDB 11: it sets `ROW_COUNT()` to 0, and on
MySQL it also clears the warnings and errors, so `SHOW WARNINGS`, `SHOW
ERRORS`, `@@warning_count` and `GET DIAGNOSTICS` after it say nothing
(MariaDB keeps those, but `GET DIAGNOSTICS … ROW_COUNT` is 0 there too).
Sent between an edit and the statement that asks about it, it answered
for itself. So these statements get no `SET` before them:

- `SHOW WARNINGS`, `SHOW ERRORS`, `SHOW COUNT(*) WARNINGS`, `SHOW
  COUNT(*) ERRORS` and `GET [CURRENT | STACKED] DIAGNOSTICS` run at
  whatever cap the session has: the cap has no effect on them
  (`SHOW WARNINGS` lists five warnings with the variable at 1).
- A `SET` or `DO` that calls `ROW_COUNT()` or reads `@@warning_count` or
  `@@error_count` (`SET @n = ROW_COUNT()`), the same: a subquery in a
  `SET` is not capped.
- A capped read that does (`SELECT ROW_COUNT()`, `SELECT
  @@SESSION.warning_count`) keeps the session's cap when that cuts no
  row this read's cap wouldn't: no cap (a new session, or after a
  statement that lifted it), or one at least as high. It is then read
  uncapped or under the higher cap, which is never wrong. Only a lower
  cap (the row limit raised during the session) still gets its `SET`.

`FOUND_ROWS()` is not among them: a `SET` leaves it as it was, on both
servers, so the `SET` between `SELECT SQL_CALC_FOUND_ROWS … LIMIT 2` and
`SELECT FOUND_ROWS()` never changed the count (and with the cap at 3 and
no `LIMIT`, `SQL_CALC_FOUND_ROWS` still counts every row). Nor is the
rest of `SHOW`: the cap does cut some of it (`SHOW TABLES` with the
variable at 1 lists one of two tables, on both servers), so the
"not capped: `SHOW`" in the list above holds only for some, and other
`SHOW` statements still run with the cap lifted. Still not seen: a read
that asks and must run uncapped (`SELECT ROW_COUNT() INTO OUTFILE …`, or
`INTO @v`, which is lifted with the other `INTO`s) right after an edit
that followed a capped read gets the `SET` before it.
