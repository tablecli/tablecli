# Milestone 28 — the server at a glance

Goal: what an administrator or a data engineer asks a database first is
one click away, on every database tablecli is not experimental for: who
is connected, what runs, who blocks whom, how busy and how big it is, and
the usual maintenance next to it, each action saying what it does.

Today all of it is typed SQL, different on each database, and the
messages a server sends back (`NOTICE`, `RAISE`, the lines of
`VACUUM VERBOSE`) are dropped. A reader of the announcement on
r/PostgreSQL (2026-12-03) said they use such a tool where they have no
pgAdmin; this is the part of pgAdmin they would miss first.

Three rules for the whole milestone:

- **Visible, not behind a key.** Every page and action can be reached with
  the mouse from something that is on screen all the time. Keys and
  `:` commands exist too, and are never the only way.
- **Nothing runs on its own.** A page asks the server when it is opened or
  refreshed, and repeats only while it is the page shown. No connection is
  polled in the background.
- **What comes from the server is data.** A value of a row that goes into
  a statement (a process ID to cancel) is written as a literal by
  `sql_literal`, never pasted in. Text from the server is shown with
  control characters made harmless, as cells are.

| # | Task | Status |
|---|---|---|
| 28.1 | Messages from the server are shown | Done |
| 28.2 | An adapter says what its dashboard has | Done |
| 28.3 | The dashboard: where it is and how it behaves | Done |
| 28.4 | Postgres | Done |
| 28.5 | Maintenance, with what each action does | Done |
| 28.6 | MySQL and MariaDB | Done |
| 28.7 | SQLite and DuckDB | Done |
| 28.8 | Docs, and a recording | Done |

## 28.1 Messages from the server are shown

First, because maintenance is of little use without it: `VACUUM VERBOSE`
answers in notices, and so does a function that calls `RAISE NOTICE`.

What is wrong today: the Postgres adapter hands the driver's connection
to the runtime (`tokio::spawn(connection)`) and never reads the messages
it yields.

- **Core.** A run can carry messages: a severity as the server names it
  (`NOTICE`, `WARNING`, `INFO`…) and a text. They travel in the stream of
  result events, in the order they came, so a sink has one more method
  and `ResultEvent` one more case. `collect_rows` ignores them.
- **Postgres.** The adapter polls the connection's messages itself and
  gives the notices to the statement that is running: the message, and
  its detail and hint when the server sends them.
- **A limit.** A function can raise a million notices. A statement keeps
  the first 1,000 messages and at most 1 MiB of text, and then says how
  many more came. This is a test.
- **In the app.** A statement without a result set shows its messages
  under its outcome (`VACUUM` and its lines). A statement with rows gets
  a page of its own in the results pane's strip, right after its rows,
  labelled with the count (`#2 · 3 messages`), so the strip is there even
  for a single statement. Nothing is hidden behind a key.
- **Headless.** Messages go to standard error, one per line, with the
  severity first; standard output stays the result.
- **Plugins.** A plugin may send a `message` event during `execute`. A
  host that knows the event says so in `hello`, and a plugin sends it
  only then, so a plugin built for this version still works with 0.1.0.
- **Other databases.** MySQL's warnings (the count in the reply, then
  `SHOW WARNINGS`) and SQL Server's `PRINT` lines follow where the driver
  gives them. Where it does not, the task says so and the backlog gets a
  line.

Tests that fail without the change: a `DO` block that raises a notice
shows it; `VACUUM VERBOSE` shows lines; a statement with rows and a
notice has both pages; a loop of 100,000 notices ends with the count and
bounded memory; a notice with an escape sequence is shown harmless.

Done: as planned for Postgres. For MySQL and MariaDB, one message with
the warning count from the reply (`2 warnings; SHOW WARNINGS lists them`):
the plan's `SHOW WARNINGS` was tried and dropped, because a statement run
for the user changes what their next one answers (`ROW_COUNT()`,
`FOUND_ROWS()`). SQL Server's `PRINT`
lines are not: tiberius doesn't pass them on (a backlog line in
[README.md](README.md)). Where it differs or adds to the plan:

- How many more messages came is `ExecSummary::messages_dropped`, not a
  second kind of event; a plugin says it with `messages_dropped` in its
  reply. A statement that fails after more than 1,000 messages shows the
  first 1,000 without the count (there is no summary for a failure).
- Messages are shown when the statement ends, not as they come.
- A failed statement shows the messages it raised before the error under
  it; in a script, each statement without rows keeps its messages under
  its own outcome, and once the script has rows, they are a page where
  that statement ran.
- The `hello` parameter that says a host takes the event is
  `"messages": true`.

## 28.2 An adapter says what its dashboard has

Pages are data an adapter returns, not code in the app, so a new adapter
gets a dashboard without touching the binary (rule 5), and a plugin can
have one. The decision and what was weighed against it go in ADR 0020.

`Connection::dashboard()` returns, after looking at the server's version
and at what is installed, whether the dashboard wants a connection of its
own (below) and its pages. A page has a short name, a title, one line
saying what it shows, and one of:

- **Figures**: a query that returns one row. For each figure: the column
  it reads, a label, a unit (a count, bytes, a percentage, seconds), an
  optional column holding its maximum (connections of `max_connections`),
  and whether it is a counter. A counter is shown as a rate between two
  readings (queries per second), never as its raw value.
- **Rows**: a query whose result is shown in the grid, with the grid's
  sort, filter, copy and export. It is the same grid, not a second table
  widget. Actions on a row: a label, a line of description, a statement
  with `{column}` places filled from the row as literals, and whether it
  writes (cancel a query, end a session).
- **Actions**: a list of maintenance actions (28.5).
- **A note**: what is needed for this page and how to get it
  (`CREATE EXTENSION pg_stat_statements`, the role `pg_monitor`).

Every query is a read that passes the read-only guard as it is. A page
whose query fails shows the server's message in place of the page, not an
empty table, and the other pages still work.

The plugin protocol gets an optional `dashboard` method behind a
capability of the same name. It is an addition, so the protocol stays at
version 1; `docs/plugins.md` describes the pages as JSON.

**A connection of its own.** On a server, a session runs one statement at
a time. A dashboard on the tab's connection would wait behind the very
query one opens it to look at. So an adapter for a server asks for a
second connection: it is opened with the same settings (through the same
tunnel, without running the commands before a connection again) when the
dashboard is first shown, and closed with its tab. The Sessions page
marks it as tablecli's own. If it cannot be opened (the server is at its
limit of connections), the dashboard says so and uses the tab's
connection. A file database (SQLite, DuckDB) uses the tab's connection.

Done: as planned (ADR 0020), except that whether the dashboard wants a
connection of its own is a capability (`Capabilities::dashboard`: none,
the tab's connection, its own) rather than part of `dashboard()`'s
answer: the application must know before asking, since on a server the
question itself goes over that connection. The plugin capabilities are
`dashboard` and `dashboard_own_connection`. Without a connection of its
own, a page takes the tab's connection's turn, like a plan. An Actions
page is shown as a list (name, what it does, what it locks, the
statement), not run yet (28.5).

## 28.3 The dashboard: where it is and how it behaves

Where it is:

- a **Dashboard** button in the top bar, after History, for the connection
  in use. The bar still shows every button at 80 columns (the test that
  checks this is extended);
- a **Dashboard** row as the first entry under each connected connection
  in the catalog, opened like a table (`Enter`, a double-click). It is
  not there for an adapter without a dashboard;
- the connection's actions menu, `:dashboard`, the `?` menu, and a key
  that is free in both key presets.

It opens a tab named after the connection, one per connection (asking
again shows the one that is open). The results pane shows the pages as
labels in its strip, as it does for the result sets of a script:
`Overview · Sessions · Locks · Tables · Indexes · Queries · Maintenance`.
A click on a label or `J`/`K` switches. The editor of the tab holds the
SQL of the page shown, as `:erd` holds the Mermaid text: it can be read,
copied and run changed (running it gives an ordinary result in the tab,
and the dashboard comes back with its button).

How it behaves:

- A page runs when first shown and on Refresh (`r`, and a clickable `↻`
  at the end of the strip). The overview reads twice, a second apart, for
  its rates, and shows `…` for a rate until the second reading.
- A clickable switch at the end of the strip (`every 5 s`, off at first)
  repeats the page shown. It stops when another tab is in front, when the
  window loses the connection, and after an error.
- Pages are not runs: they do not wait for the tab's statement and do not
  show in the history. The query timeout applies. A rows page loads at
  most 1,000 rows and says so when there are more.
- The overview draws each figure as a label, a value in a readable unit
  (`412 MiB`, `87 %`, `23 /s`), and a bar where there is a maximum. At 80
  columns and 24 rows it is readable; narrower, figures wrap.
- On a rows page the row's actions are listed in the hint bar and in a
  menu on the row (`m`, a right-click), as in the catalog. An action
  shows its statement and its description and asks before it runs.
  Actions that write are not offered in read-only mode, and follow
  Confirm writes on a production connection.
- A dashboard tab is saved with the others (`SavedView` gets a case). At
  the next start it asks nothing of the server until it is shown.
- Closing the tab closes the dashboard's connection. A signal that ends
  tablecli closes it like the others.

Done: as planned. The keys: `F10` opens it (free in both presets), `r`
refreshes, `R` switches the repeat, `m` opens the row's actions; on a
rows page `r` is the dashboard's, not the grid's View row (still in the
`?` menu). The repeat stops (it doesn't resume when the tab comes back
in front). On an 80-column top bar the buttons drop their keys, so all
of them and the connection show. When a long status message leaves no
room, the hint bar drops the row actions before `Keys` and `Quit`; they
stay in the row's menu. Its timers are deadlines of the event loop, not
tasks, so a test settles while the repeat is on.

## 28.4 Postgres

| Page | What it shows |
|---|---|
| Overview | version and uptime; connections used of `max_connections`, by state (active, idle, idle in transaction); transactions per second; cache hit ratio; size of the database; deadlocks and temporary files; the oldest open transaction; the distance to transaction ID wraparound |
| Sessions | `pg_stat_activity`: user, application, client, state, what it waits for, for how long, the query. Actions: cancel the query, end the session |
| Locks | who waits for whom (`pg_blocking_pids`), the longest wait first, with both queries |
| Tables | size with indexes, estimated rows, dead rows, sequential against index scans, last vacuum and analyze |
| Indexes | size and scans; never used, invalid |
| Queries | `pg_stat_statements`: calls, total and mean time, rows. Without the extension: how to add it |
| Replication | senders, slots and lag; left out on a server that has none |
| Roles | who can log in, superusers, memberships |

Each query is written against the oldest Postgres version still supported
upstream and the newest, and runs in the integration tests on both (the
test server's image can already be chosen for MySQL; Postgres gets the
same variable). A managed server that hides a view from its users gives a
page that says so.

Done: the pages above, but Maintenance (28.5). On 2026-12-03 the
versions supported upstream are 15 to 19; the integration tests
(`tests/dashboard.rs`) ran on both, and CI runs them on both
(`TABLECLI_TEST_POSTGRES_IMAGE`, the default image staying 17). Where it
differs or adds: deadlocks and temporary files are totals for this
database since the statistics were reset, not rates; the wraparound
figure is the oldest database's transaction ID age as a percentage of
2³¹. Without `pg_read_all_stats` the Overview, Sessions, Locks, Queries
and Replication pages say in their line what the role can't see (the
server itself shows `<insufficient privilege>`); without
`pg_stat_statements`, or with it installed and not loaded, Queries is a
note saying what to run. A view the server hides fails with its message
in place of the page, as any page does. Locks has actions too (end or
cancel the blocking session, cancel the waiting query). Checkpoint
statistics aren't shown, so `pg_stat_checkpointer` wasn't needed.

## 28.5 Maintenance, with what each action does

The last page of the dashboard, and a **Maintenance…** entry in the menu
of a table, which opens the same list for that table. Each action has a
name, what it does in a sentence, what it locks, and the statement it
runs, shown before it runs. For Postgres:

| Action | Says |
|---|---|
| Analyze | refreshes the planner's statistics; reads only, no lock that blocks |
| Vacuum | makes dead rows reusable; does not block reads or writes |
| Vacuum and analyze | both in one pass |
| Vacuum full | rewrites the table and gives the space back to the system; locks the table until done |
| Reindex concurrently | rebuilds indexes without blocking writes; slower, needs free space |
| Refresh materialized view | on a materialized view; concurrently when it has a unique index |

An action runs as a statement in a tab on the connection's own session,
verbose where the database has it, so its messages (28.1), its duration
and a cancel are there, and it waits for its turn like any run. None is
offered in read-only mode. `VACUUM` cannot run inside a transaction: with
one open in manual commit, the action says so and runs nothing. An
action on the whole database names the database it will work on.

Done: as planned. An action runs in a tab named Maintenance on the
connection's session, reused while idle and a new one opened when it is
busy, so actions run one after another don't pile up tabs and each still
waits its turn, is cancelled and is in the history like any run. The
core's `Maintenance` gained `scope` (database, table, materialized view),
`outside_transaction` and `only_if` (a query saying whether it is
offered for an object), with `{object}` / `{object_text}` in the
statement for the object's quoted name; they are optional fields in the
plugin protocol, version 1 still. The table's actions come from the
dashboard's pages (asked of the tab's connection when no dashboard is
open). Postgres' concurrent refresh is offered by an `only_if` on a
unique index on columns without `WHERE`; a materialized view also has
Analyze. Tested on Postgres 15, 17 and 19.

## 28.6 MySQL and MariaDB

Overview (version, uptime, threads connected of `max_connections`,
queries per second from `Questions`, slow queries, buffer pool hit ratio),
Sessions (the process list; actions `KILL QUERY` and `KILL`), Locks
(InnoDB lock waits), Tables (size of data and indexes, rows, engine),
Queries (statement digests of the performance schema, when it is on),
Replication. Maintenance: `ANALYZE TABLE`, `OPTIMIZE TABLE`,
`CHECK TABLE`, each with what it locks on InnoDB. Where MariaDB differs,
the page is written for both and tested on both.

Done: as planned, tested on MySQL 8.4 and MariaDB 11 (and 10.11).
Where it differs or adds: the overview also shows threads running, the
most connections since start, the buffer pool's data of its size, row
lock waits, refused connections, and bytes in and out per second; slow
queries are a total since start. Replication is two pages, each left
out when it doesn't apply: Replication (this server as a replica) and
Replicas (the replicas reading its binary log). Locks is a note on MySQL
with the performance schema off, where `data_lock_waits` stays empty.
The maintenance statements work on a table, so they are in a table's
Maintenance… menu, and they are refused while a transaction is open
(each would commit it). On a MariaDB without
`information_schema.SLAVE_STATUS` the Replication page is
`SHOW ALL SLAVES STATUS`, the one `SHOW` among the pages.

## 28.7 SQLite and DuckDB

No server, so the dashboard is about the file. SQLite: what Database info
shows today (file, size, pages, free pages, journal mode), tables by
size where `dbstat` is compiled in, and Maintenance: integrity check,
foreign key check, analyze, `PRAGMA optimize`, WAL checkpoint, vacuum.
DuckDB: database size, memory in use, loaded extensions, settings that
differ from their default, and checkpoint. The entries the catalog menu
has today stay and open the same things.

Done: as planned. The dashboard is about SQLite's `main` database (an
attached one keeps its Database info in the catalog). The bundled SQLite
has `dbstat`, so Tables is a page; a build without it would get a note.
SQLite's Maintenance also has the WAL checkpoint as `TRUNCATE`. DuckDB's
defaults are read from a new in-memory DuckDB of the same build, since
`duckdb_settings()` has none; an in-memory database (and a Files
connection, which is one) has no size and no Checkpoint. `VACUUM` isn't
offered on DuckDB: it reclaims no space there. Core's
`BlockingConnection` got a `dashboard` method, the one addition outside
the adapters.

## 28.8 Docs, and a recording

`docs/usage.md` (the dashboard, its pages per database, maintenance,
messages), the README's feature list, `docs/adapters.md` and
`docs/plugins.md` (how an adapter gives its pages), and a recording of the
Postgres dashboard for the README.

Done: the docs came with each task; the README's feature list has the
dashboard, and `docs/demo/dashboard.gif` is recorded from
`docs/demo/dashboard.tape` against the server `docs/demo/make-demo-pg.sh`
starts. The recording opens the dashboard with its command: the tool that
records it has no mouse.

## Checked by doing

Not by the implementer's report. On a real server of each kind: a session
that holds a lock and one that waits appear on Locks, and ending the
first frees the second; with a long query running in another tab the
dashboard still answers, and cancels it; the rates move under a load and
are zero without one; as a role without `pg_monitor` every page says what
it could not read; in read-only mode no action that writes is offered;
`VACUUM VERBOSE` shows its lines; with the dashboard tab in the
background the server sees no query from it; after the tab is closed the
server no longer lists its connection.

## Not in this milestone

- **SQL Server and ClickHouse** dashboards: both adapters are
  experimental. They follow once 28.2 has proved itself on four databases.
- **Granting and revoking**, and forms that create or alter objects.
- **Backup and restore.** `pg_dump` is one command in the same terminal.
- **Figures over time** are milestone 29's last task.
