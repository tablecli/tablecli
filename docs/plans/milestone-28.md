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

Two rules for the whole milestone:

- **Visible, not behind a key.** Every page and action can be reached with
  the mouse from something that is on screen all the time. Keys and
  `:` commands exist too, and are never the only way.
- **Nothing runs on its own.** A page asks the server when it is opened or
  refreshed, and repeats only while it is the page shown. No connection is
  polled in the background.

| # | Task | Status |
|---|---|---|
| 28.1 | Messages from the server are shown | Planned |
| 28.2 | An adapter says what its dashboard has | Planned |
| 28.3 | The dashboard: where it is and how it behaves | Planned |
| 28.4 | Postgres | Planned |
| 28.5 | Maintenance, with what each action does | Planned |
| 28.6 | MySQL and MariaDB | Planned |
| 28.7 | SQLite and DuckDB | Planned |
| 28.8 | Docs, and a recording | Planned |

## 28.1 Messages from the server are shown

First, because maintenance is of little use without it: `VACUUM VERBOSE`
answers in notices, and so does a function that calls `RAISE NOTICE`.

The Postgres adapter hands the driver's connection to the runtime and
never reads its messages. It reads them, and a statement's notices and
warnings travel with its result: core gets a way for a run to carry
messages (text and severity), the results pane shows them with the
statement's outcome, and a statement that returned rows gets a
**Messages** label beside its page. Headless runs print them to standard
error.

MySQL's warnings (the count in the reply, then `SHOW WARNINGS`) and SQL
Server's `PRINT` lines follow where the driver gives them; where it does
not, the task says so and the backlog gets a line.

## 28.2 An adapter says what its dashboard has

Pages are data an adapter returns, not code in the app, so a new adapter
gets a dashboard without touching the binary (rule 5), and a plugin can
have one.

`Connection::dashboard()` returns the pages for this server, after
looking at its version and at what is installed (the columns of
`pg_stat_activity` and the name of the checkpoint statistics differ
between versions; `pg_stat_statements` may be missing). A page has:

- a title and one line saying what it shows;
- its SQL, a read that passes the read-only guard as it is;
- its shape: **figures** (one row; each column a number with a label, a
  unit, an optional maximum, and whether it is a counter, shown as a rate
  between two readings: queries per second) or **rows** (a table, shown in
  the grid with its sort, filter, copy and export);
- actions on a row, each with a label, one line of description, a
  statement built from the row's values, and whether it writes (cancel a
  query, end a session);
- or, in place of SQL, a note saying what is needed for the page
  (`CREATE EXTENSION pg_stat_statements`, a role such as `pg_monitor`).

A page whose query fails for lack of privilege shows the server's message,
not an empty table.

The plugin protocol gets an optional `dashboard` method behind a
capability of the same name. It is an addition, so the protocol stays at
version 1.

## 28.3 The dashboard: where it is and how it behaves

Where it is:

- a **Dashboard** button in the top bar, next to Connections and History,
  for the connection in use (it must still fit at 80 columns);
- a **Dashboard** row as the first entry under each connected connection
  in the catalog, opened like a table;
- the connection's actions menu, `:dashboard`, and the `?` menu.

It opens a tab, one per connection (asking again shows the one that is
open). The results pane shows the pages as labels in its strip, as it does
for the result sets of a script: `Overview · Sessions · Locks · Tables ·
Indexes · Queries · Maintenance`. A click on a label or `J`/`K` switches.
The editor of the tab holds the SQL of the page shown, as `:erd` holds
the Mermaid text: it can be read, copied and run changed.

How it behaves:

- A page runs when shown and on Refresh (`r`, and a `↻` label in the
  strip). The overview reads twice, a second apart, for its rates.
- A visible switch repeats the page every few seconds while it is shown.
  It is off when the tab is not the one in front.
- Pages are not runs: like catalog loads, they do not wait for the tab's
  statement and do not hold the connection from it. The query timeout
  applies.
- A row action shows its statement and asks before it runs. Actions that
  write are not offered in read-only mode, and follow Confirm writes on a
  production connection.
- A dashboard tab is saved with the others and, like a browsed table,
  asks nothing of the server at the next start until it is shown.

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
upstream and the newest, and runs in the integration tests on both.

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

An action runs as a statement in a tab, so its messages (28.1), its
duration and a cancel are there. None is offered in read-only mode.
`VACUUM` cannot run inside a transaction: with one open in manual commit,
the action says so and runs nothing.

## 28.6 MySQL and MariaDB

Overview (version, uptime, threads connected of `max_connections`,
queries per second from `Questions`, slow queries, buffer pool hit ratio),
Sessions (the process list; actions `KILL QUERY` and `KILL`), Locks
(InnoDB lock waits), Tables (size of data and indexes, rows, engine),
Queries (statement digests of the performance schema, when it is on),
Replication. Maintenance: `ANALYZE TABLE`, `OPTIMIZE TABLE`,
`CHECK TABLE`, each with what it locks on InnoDB. Where MariaDB differs,
the page is written for both and tested on both.

## 28.7 SQLite and DuckDB

No server, so the dashboard is about the file. SQLite: what Database info
shows today (file, size, pages, free pages, journal mode), tables by
size where `dbstat` is compiled in, and Maintenance: integrity check,
foreign key check, analyze, `PRAGMA optimize`, WAL checkpoint, vacuum.
DuckDB: database size, memory in use, loaded extensions, settings that
differ from their default, and checkpoint. The entries the catalog menu
has today stay and open the same things.

## 28.8 Docs, and a recording

`docs/usage.md` (the dashboard, its pages per database, maintenance,
messages), the README's feature list, `docs/adapters.md` and
`docs/plugins.md` (how an adapter gives its pages), and a recording of the
Postgres dashboard for the README.

## Checked by doing

Not by the implementer's report. On a real server of each kind: a session
that holds a lock and one that waits appear on Locks, and ending the
first frees the second; the rates move under a load and are zero without
one; as a role without `pg_monitor` every page says what it could not
read; in read-only mode no action that writes is offered; `VACUUM
VERBOSE` shows its lines; with the dashboard tab in the background the
server sees no query from it.

## Not in this milestone

- **SQL Server and ClickHouse** dashboards: both adapters are
  experimental. They follow once 28.2 has proved itself on four databases.
- **Figures over time.** The overview shows now, not the last hour. A
  line per figure comes with charts (milestone 29).
- **Granting and revoking**, and forms that create or alter objects.
- **Backup and restore.** `pg_dump` is one command in the same terminal.
