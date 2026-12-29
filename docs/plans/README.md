# Plans

Each milestone has a plan with a goal, scope, steps and a definition of done.
Plans are executed in order; a plan's status is updated when it ships. Work
outside the current plan goes into the backlog below, not into the code.

| # | Plan | Status |
|---|---|---|
| [01](01-foundation-and-core.md) | Foundation: workspace, core types, adapter API | Done |
| [02](02-sqlite-adapter.md) | SQLite adapter (reference implementation) | Done |
| [03](03-tui-shell.md) | TUI shell: layout, focus, editor, results grid | Done |
| [04](04-catalog.md) | Data catalog: lazy tree, preview, DDL | Done |
| [05](05-postgres-adapter.md) | Postgres adapter | Done |
| [06](06-duckdb-adapter.md) | DuckDB adapter | Done |
| [07](07-mysql-adapter.md) | MySQL / MariaDB adapter | Done |
| [08](08-saved-connections.md) | Saved connections, connection form, macOS Keychain | Done |
| [09](09-execution-polish.md) | Cancellation, multiple statements, history, release build | Done |

## Milestone 2

Modal keys and mouse, tabs that survive restarts, more platforms and adapters:
see [milestone-2.md](milestone-2.md) for the task list and status.

## Milestone 3

Feedback round — terminal-safe keys, mouse in results, scrollbars, resizable
panes, form dropdowns, smarter autocomplete, headless Linux secrets, memory
caps: see [milestone-3.md](milestone-3.md).

## Milestone 4

Distribution: release binaries, installers, Homebrew tap, crates.io: see
[milestone-4.md](milestone-4.md).

## Milestone 5

Robustness and polish before going public: crash reports, logging, paths,
light terminals, release checklist: see [milestone-5.md](milestone-5.md).

## Milestone 6

Plugins: external adapters as processes, DuckDB shipped as a plugin, ODBC:
see [milestone-6.md](milestone-6.md).

## Milestone 7

Feature parity, part 1 (done): coloured JSON, result sets per statement,
export, range selection, editor basics, files and `$EDITOR`: see
[milestone-7.md](milestone-7.md).

## Milestone 8

Feature parity, part 2 (done): read-only mode, query timeout, SQL
formatting, catalog actions, transactions, keymaps, SSH tunnels: see
[milestone-8.md](milestone-8.md).

## Milestone 9

What GUI database browsers have (done): sort and filter, table structure, follow
foreign keys, edit data, import CSV/JSON, readable EXPLAIN, saved queries,
SQLite tools: see [milestone-9.md](milestone-9.md).

## Milestone 10

Everyday speed (done): milestone 9 loose ends (MySQL checked end to end, unapplied
edits protected), headless mode, catalog search, autocomplete that knows
CTEs and aliases, zoom and jump to column: see
[milestone-10.md](milestone-10.md).

## Milestone 11

What users keep asking for (done): reconnect after a dropped Postgres connection,
reserved-word quoting, copy in Terminal.app, opening data files directly,
ClickHouse, custom themes, tab width and completion keys, reopening closed
tabs, browsing big tables page by page on the server, and fixes found by
comparison: see [milestone-11.md](milestone-11.md).

## Milestone 12

The server toolbox (done): write protection for production, every database of a
server, completion for unloaded tables, reverse foreign keys, column
picker, row view, copy as INSERT, vim editing, project files, env vars,
pre-connect commands, Docker discovery, richer structure, history and
connection organisation: see [milestone-12.md](milestone-12.md).


## Milestone 13

Measured, and bigger servers (done): macOS shortcuts and dialog clicks,
benchmarks, SQL Server, Postgres server-side cursors, a JSON tree: see
[milestone-13.md](milestone-13.md).

## Milestone 14

Loose ends (SQL Server `GO` and EXPLAIN, plugin start-up, `timestamptz`),
a release candidate, then comparing results, Parquet, column order, a
Mermaid diagram of foreign keys and a catalog cache: see
[milestone-14.md](milestone-14.md).

## Milestone 15

The ER diagram drawn in the terminal: `:erd` shows tables as boxes and
their foreign keys as lines in the results pane: see
[milestone-15.md](milestone-15.md).

## Milestone 16

Getting around: a list of every tab, the zoom left with a click, a table
opened from the diagram, and `:erd` limited to some tables: see
[milestone-16.md](milestone-16.md).

## Milestone 17

One container for the results pane: views (grid, message, diagram)
behind one interface, pages for multi-statement runs in a shared tab
strip, tab state saved, Mermaid drawn from its text: see
[milestone-17.md](milestone-17.md).

## Milestone 18

Files and S3 in the catalog (done): folders and buckets as catalog roots,
data files opened like tables, through the DuckDB plugin: see
[milestone-18.md](milestone-18.md).

## Milestone 19

Going public: a history audit, a README for strangers, project files, CI
back on, and version 0.1.0: see [milestone-19.md](milestone-19.md).

## Milestone 20

Hardening before going public: project files need trust before they can
run anything, a tighter read-only guard, warnings for connections that
aren't encrypted or verified, a failed edit that loses nothing, trigger
and procedure bodies in the splitter, private state files: see
[milestone-20.md](milestone-20.md).

## Milestone 21

Review follow-ups and speed: string literals that follow the dialect, a
name clash with an untrusted project, and a faster start and first rows:
see [milestone-21.md](milestone-21.md).

## Milestone 22

The rest of the review: a row limit that stops the query on MySQL and SQL
Server, an editor tokenised only when its text changes, signals that end
tablecli cleanly, and Windows in CI: see
[milestone-22.md](milestone-22.md).

## Milestone 23

What milestone 22 left open: a signal acted on while the external editor
or the shell has the terminal, a test for the tunnel closed when the TUI
ends, and a MySQL row limit that leaves reads with side effects alone:
see [milestone-23.md](milestone-23.md).

## Milestone 24

A connection to itself (done): the wait for a port doesn't take one for
an open port, and opening a Postgres or MySQL connection has a limit on
its time: see [milestone-24.md](milestone-24.md).

## Milestone 25

What a second review before publishing found (done): ways past read-only
mode,
edits sent to another connection than the one shown, transactions ended
without a word, values shown wrong, crashes on data, and what a first
reader trips over: see [milestone-25.md](milestone-25.md).

## Milestone 26

What that review traced in the code and did not reproduce (done), where
it touches a promise: a transaction lost or ended without a word on MySQL,
SQL Server and SQLite, two tabs on one connection, what the trust dialog
doesn't show, saves that overwrite, and processes left running: see
[milestone-26.md](milestone-26.md).

## Milestone 27

Tests of the binary wait for the background work to end, not for 300 ms
without a message (done): three such tests failed on a busy CI machine
on the first day CI ran on every push: see
[milestone-27.md](milestone-27.md).

## Milestone 28

The server at a glance (done): a dashboard per connection (sessions,
locks, queries per second, sizes, slow queries) that is on screen and not
behind a key, maintenance actions that say what they do, and the
messages a server sends back (done: 28.1), for Postgres, MySQL and
MariaDB, SQLite and DuckDB: see [milestone-28.md](milestone-28.md).

## Milestone 29

Charts from results (done): a `Grid │ Chart` switch in the results
pane for any result with a number column, a first chart guessed from the
columns (lines over time, bars for names), columns chosen from labels on
the chart, and the dashboard's figures over time: see
[milestone-29.md](milestone-29.md).

## Milestone 30

What a first reader asked for (done): results columns that use the
width there is, the diagram on screen in the catalog, a diagram at three
levels of detail, a table with what is around it, walked from table to
table, and SQL piped in: see [milestone-30.md](milestone-30.md).

## Milestone 31

Before 0.2.0 (done): `Ctrl+C` asks to quit when there is nothing to
cancel or copy (it opened the connections list); the tests that failed
once in a while pass every time, with two faults in tablecli itself that
the load exposed; a plan on MariaDB is drawn as a tree, as on Postgres;
and the plan view is tested on every database against plans from real
servers, wraps a long step under itself and has a recording: see
[milestone-31.md](milestone-31.md).

## Release 0.2.0

Milestones 28 to 31 as one version: the checks before it, the version
and its notes, the tag, what to verify once published, and what is left
for 0.2.1 (older Linux): see [release-0.2.0.md](release-0.2.0.md).
Published on 2026-12-04.

## Milestone 32

Keys across schemas (done), after a reader asked for the coverage: following a
key (`o`), the rows that reference a row (`O`) and the diagram, with
keys of several columns and tables of the same name in different schemas
or databases. Tried on real servers first: the jumps were right and had
no test; four things around them were not (a key read several times on
DuckDB with a database attached, two entries of one name in the list of
referencing tables, a header mark that does not say the schema, a
diagram of a MySQL connection that mixes up databases): see
[milestone-32.md](milestone-32.md).

## Release 0.2.1

Milestone 32 as a patch version: see
[release-0.2.1.md](release-0.2.1.md). Older Linux, which the 0.2.0 plan
left for 0.2.1, waits for its trial run and goes into the release after
it. Published on 2026-12-06.

## Release 0.2.2

Linux binaries that run on older distributions (glibc 2.28: RHEL 8 and
9, Amazon Linux 2023, Debian 11, Ubuntu 20.04), tried in a pull request
that builds the archives before the release build is changed, and a
MySQL fault where a row limit reset `ROW_COUNT()` and cleared the
warnings: see [release-0.2.2.md](release-0.2.2.md). Published on
2026-12-07.

## Release 0.3.1

MongoDB, reading (milestone 34), and status reports to the terminal
(milestone 37), with a third executable, `tablecli-mongodb`, in every
archive, tried in a pull request that builds the archives first. The
`v0.3.0` tag built nothing (its release notes held a URL with a
password, which made GitHub drop the plan the builds read), so the
release was made again as 0.3.1: see
[release-0.3.0.md](release-0.3.0.md). Published on 2026-12-09.

## Release 0.3.5

ClickHouse plans as a tree and maintenance actions, ClickHouse listed
as stable, the schema diff without the TUI (`--diff`) with SQL files as
a side on SQLite and DuckDB, two DuckDB fixes and zbus 5.19.1: see
[release-0.3.5.md](release-0.3.5.md). Published on 2026-12-29.

## Release 0.3.4

Schema diff in the app (`:diff`), ClickHouse errors, catalog,
structure page and dashboard, `--connections`, the Rex files in
`contrib/rex`, and Postgres URLs whose `channel_binding` is now
honoured: see
[release-0.3.4.md](release-0.3.4.md). Published on 2026-12-25.

## Release 0.3.3

One fix, released by itself: statements read through PgBouncer in
transaction mode with prepared statements (Neon's pooled endpoints)
failed after the first: see [release-0.3.3.md](release-0.3.3.md).
Published on 2026-12-15.

## Release 0.3.2

The movement keys of `[keys]` (ADR 0028) and the message that lists what
went wrong while starting, as a patch: see
[release-0.3.2.md](release-0.3.2.md). Published on 2026-12-14.

## Milestone 38

Rex (done): `tablecli --connections` lists the saved connections for
shells and pickers, and `contrib/rex` holds a palette action and a
connections pane for the Rex multiplexer that open one. Small, and done
before MongoDB writing (milestone 35), as milestone 37 was. Left for
later: the pane showing which connections are open and their state, and
resuming tablecli after a Rex restart (OSC 7577).

## Milestone 37

The terminal is told what tablecli is doing (done), through the Program
Status Protocol (OSC 7501): a statement running for more than two
seconds, finished or failed in a pane the user has left, a confirmation
waiting; in the TUI and for a run without it. Seen in a multiplexer that
reads the protocol. Small, and done before MongoDB (milestones 34 to
36), which was planned first: see [milestone-37.md](milestone-37.md).

## Milestone 35

MongoDB, writing (planned, not started): the shell's methods that write
run from the editor, a cell edited in the grid as an `updateOne` shown
before it runs, a document added, removed or rewritten whole, indexes
and collections made and dropped, import of JSON Lines, JSON and CSV;
all behind the guards SQL has. See [milestone-35.md](milestone-35.md).

## Milestone 34

MongoDB, reading (done): the adapter and its plugin `tablecli-mongodb`
(in the default build and the release archives), queries in the shell's
syntax without JavaScript, documents in the grid with absent told from
null, a collection browsed with filter, sort and count, its structure
from a sample, a query's plan as a tree, completion in the editor, and
the MongoDB section of `docs/usage.md`. Tried from that section
alone, locally and on the published build (release 0.3.1). See
[milestone-34.md](milestone-34.md).

## Roadmap

The first roadmap was a list of ten gaps against the most complete
terminal SQL tools: a result page per statement, export, range selection,
editor basics, files and `$EDITOR`, keymaps, transactions, formatting,
catalog actions and production safety. All ten shipped in milestones 7 to
12, and the comparison of result sets and the JSON tree after them. What
is still missing is listed at the end of
[research/feature-checklist.md](../research/feature-checklist.md).

### Planned

After release 0.3.2; each gets its own plan when its turn comes.

- **MongoDB, writing** (milestone 35): the methods that write behind
  the same guards as SQL, a cell edited as `updateOne` with `$set` shown
  before it runs, documents added, removed or edited in `$EDITOR`,
  indexes, import of JSON Lines. Then **MongoDB, dashboard and
  maintenance** (milestone 36): what runs now, operations over time,
  sizes, unused indexes, slow operations, a replica set's members, and
  `compact`, `validate` and the profiler. Both are sketched at the end
  of [milestone-34.md](milestone-34.md); reading (34) is done. Put ahead
  of schema diff, which was numbered first: a new kind of database
  brings new readers.
- **ClickHouse, past experimental** ([milestone 39](milestone-39.md)):
  errors as the server wrote them, a structure page with engine, keys,
  parts and sizes, a dashboard of queries, merges, mutations and
  replication, the plan as a tree, maintenance. Before any post to
  ClickHouse users, and ahead of MongoDB writing for that reason.
- **Redis and Valkey**, after MongoDB, on the same change to how the app
  writes its statements: keys as a tree, a key opened as rows by its
  type, commands in the editor, a dashboard from `INFO`, the slow log and
  the client list.
- **Schema diff** ([milestone 33](milestone-33.md), started
  2026-12-23): two schemas or databases, on one
  connection or two, compared table by table from what the structure
  page already reads (columns, keys, indexes, checks, triggers): what was
  added, removed and changed, the definitions side by side. Then a script
  that turns one into the other, put in the editor and never run by the
  diff itself, with the steps that lose data (a drop, a narrower type)
  written as comments.
- **Query across connections** through the DuckDB plugin: DuckDB attaches
  Postgres, MySQL and SQLite databases as schemas, so one query can join
  them. tablecli would generate the `ATTACH` statements from saved
  connections and pass secrets without putting them in SQL history. Caveat:
  DuckDB downloads those connectors on first use.

## Backlog (not scheduled)

- **`[keys]`, what is left after the movement keys** (ADR 0028):
  commands a moved key hides that have no action name to bind elsewhere
  (vim's `e` in the editor, `n` and `e` in the connections list, the
  letters of the catalog's actions menu); actions of the chart, diagram
  and message views, which `[keys]` lists but may not reach (the lookup
  knows the catalog, the editor and the results: to be tried); a preset
  for a layout (Colemak-DH) if its users ask; and pasting into the
  diagram's and the tab list's search boxes.
- **Postgres plans: an InitPlan's time is charged to the step that first
  uses it.** Postgres counts the time of an uncorrelated subquery inside
  the step whose condition first needs its result, so that step can be
  marked as doing the most work when the subquery did. Taking the time
  back means finding the step by the subquery's name in its conditions
  (`(InitPlan 1).col1` since 17, `$0` before).
- **More adapters:** libSQL/Turso, Cloudflare D1, BigQuery, Snowflake, Trino, ODBC/ADBC bridges.
- **SQL Server follow-ups** (ADR 0012): cancel that keeps the session (needs
  tiberius to read the attention acknowledgement), stopping a result at the
  row limit on the server, Windows and Entra ID authentication, dropping
  aws-lc-rs once tiberius lets it go.
- **SQL Server `PRINT` lines and informational messages** (milestone
  28.1 shows other databases' messages): the server sends them as `INFO`
  tokens, but tiberius 0.13 only writes them to its debug log and keeps
  them out of its result stream (`ReceivedToken::Info` is not public).
  Reading that log through a tracing layer would be a hack; this waits for
  tiberius to pass them on (or a fork that does).
- **Smaller main binary:** DynamoDB as a plugin (the AWS SDK is 3.6 MB of
  the 15 MB), done together with dropping aws-lc-rs (1.7 MB, a second TLS
  stack pulled in by tiberius); then measure the main binary at
  `opt-level = "s"` (10.9 MB) against `scripts/bench.sh`.
- **Result shapes:** a hint from non-SQL adapters (documents, key-values)
  and a renderer for each; tabs without an editor; the cell viewer's JSON
  tree as a pane view (milestone 17 makes room for them).
- **Program Resume Protocol** (OSC 7577): tell the terminal the command
  that reopens tablecli on the same connection after the terminal
  restarts (milestone 37 does the status protocol only). The command
  must never hold a password from a URL, and a terminal resumes only
  programs it has a rule for.
- **ER diagram:** labels or cardinality on the lines, a DOT export
  (milestone 15 draws it; milestone 16 limits it to some tables).
- **Customisation:** more `settings.toml` keys, more themes (keymaps: see the roadmap above).
- **From the review before publishing** (milestones 25 and 26): what
  was traced and not reproduced, what is small, and what was seen while
  fixing, as two lists at the end of [milestone-25.md](milestone-25.md)
  (nine of them done in milestone 26) and one at the end of
  [milestone-26.md](milestone-26.md). First among what is left: DynamoDB
  attributes that first appear after the first page; the S3 listing's
  cap; Postgres' reconstructed `CREATE TABLE`; `--trust-project` showing
  what it trusts; everything for Windows, which has not run yet.
- **A dialect per connection:** ODBC is `Ansi` whatever database is behind
  it, so a text with a backslash can't be written there (milestone 21) and
  SQL Server over ODBC gets no bracket names. A connection should be able
  to name its dialect, from the driver's DBMS name or a setting.
- **Distribution:** Homebrew tap token, crates.io, Scoop/AUR once public.
- **Review follow-ups** (listed in [milestone-20.md](milestone-20.md)):
  the row limit that
  doesn't stop the query on SQL Server (no safe way found, ADR 0019), work left on the UI
  thread (tabs saved synchronously, history filtered per key), import's
  "nothing was kept" on MySQL, `DELIMITER` in `.sql` files, other secret
  keys in ODBC connection strings; macOS binaries aren't notarised (the
  README says how to run one downloaded with a browser); Windows is a
  preview until someone has used it by hand; one test still waits a fixed
  300 ms (`sqlite_a_cancel_that_rolls_back_clears_the_mark`, for a
  statement to be under way before the cancel: nothing the app shows says
  when it is, so the fix is in the app, not the test).
