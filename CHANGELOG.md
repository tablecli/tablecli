# Changelog

Every change and every decision is recorded here, newest first, with the reason
behind it. Larger decisions link to a record in [`docs/decisions/`](docs/decisions/).
Format loosely follows [Keep a Changelog](https://keepachangelog.com); versions
follow [SemVer](https://semver.org).

Each release has a short `## [x.y.z]` summary, which becomes the GitHub
release notes. The detailed decision log follows under `## Decision log`:
new entries go at its top as `### date — title`.

## [Unreleased]

### Added

- **Rows can be added to a ClickHouse table.** `a` and `D` work there
  as elsewhere: the review shows each `INSERT INTO db.table (…) VALUES
  (…)` and says that, without transactions, each row is inserted at once
  and can't be rolled back. Cells left empty are left out, so the
  table's defaults apply; `MATERIALIZED` and `ALIAS` columns are never
  written; arrays, maps and tuples of a duplicated row are written as
  ClickHouse literals. Tables without a primary key, on any database,
  take new rows too (their own rows still can't be changed).

### Changed

- **A ClickHouse row says how to change it.** `e` on a cell or `d` on
  rows of a ClickHouse table used to answer with one line in the status
  bar (the key doesn't make rows unique). They now open a panel that
  says why rows aren't edited in place there (an `UPDATE` or `DELETE` is
  a mutation that rewrites data parts in the background, and a key
  doesn't single out a row), with the `ALTER TABLE … UPDATE` or
  `DELETE` written for that cell or those rows, named by the sorting
  key. `Enter` opens it in a new tab, not run; `c` copies it. Nothing
  runs from the panel.

### Fixed

- **A DuckDB file is left on its own after tablecli ends.** A write with
  `-e`, `-f` or piped statements left DuckDB's write-ahead log
  (`n.duckdb.wal`) beside the file, and so did quitting the interface:
  nothing was lost (DuckDB replays it on the next open), but the file
  copied alone missed the last writes. Connections are now closed
  before tablecli exits, after a failed statement and at a signal too,
  so DuckDB writes the log back into the file; so does SQLite in WAL
  journal mode with its `-wal` file.

## [0.3.5] - 2026-12-29

### Added

- **ClickHouse is no longer marked experimental.** With its catalog,
  structure page, dashboard, plans as a tree and maintenance actions it
  is listed with the stable databases. It is tested against ClickHouse
  25.8 on a single node; its rows are browsed and queried, not edited
  in place.
- **ClickHouse plans as a tree.** `X` (`:explain`) on ClickHouse draws
  the plan as the tree other databases get: each step with what it does
  (join kind and clauses, grouping keys and functions, sort columns,
  filters), and each read of a MergeTree table with the granules and
  parts it reads of the table's, with a step under it for each index
  used (MinMax, Partition, PrimaryKey, skip indexes), its condition and
  what it kept. An `EXPLAIN PIPELINE` (or any `EXPLAIN`) typed in the
  editor is shown as ClickHouse prints it.
- **ClickHouse maintenance.** A MergeTree table's menu in the catalog
  (**Maintenance…**) offers Optimize and Optimize final, dropping or
  detaching a partition (chosen from the table's partitions, each with
  its rows and size), and stopping or starting its merges; a
  dictionary's offers Reload. Each shows its statement and asks first;
  none is offered in read-only mode.
- **A schema diff in a script.** `tablecli TARGET --diff [left] right`
  compares two schemas as `:diff` does, without the TUI: the script on
  standard output, what differs on standard error, and exit code 0 when
  the sides are alike, 3 when they differ, 1 on an error.
- **SQL files as a side of a schema diff.** `:diff main ./schema/` (and
  `--diff ./schema/`) runs the folder's `.sql` files in name order on a
  new in-memory database and compares the schema they make with `main`:
  the script is what turns the database into what the files say. SQLite
  and DuckDB so far.
- **ClickHouse: Attach partition.** A MergeTree table's
  **Maintenance…** offers to attach each partition a `DETACH` put
  aside, with its number of detached parts, so a detached partition no
  longer has to be brought back by hand. Partitions with parts the
  server detached itself (broken, unexpected) are not offered.
- **Changed lines of a long definition.** On the schema diff's page, a
  changed definition of several lines (a trigger's body) is shown once,
  with only the lines that differ marked left and right.

### Fixed

- **Linux keyring: zbus 5.19.1.** The D-Bus client behind the secret
  service is past RUSTSEC-2026-0724, where one message with an unknown
  header field could cut tablecli off from the keyring.

- **A DuckDB schema diff script runs on any copy of the file.** It no
  longer names the file's own database (`"app"."main"."users"`, after
  the file's name), only `"main"."users"`; a database attached under
  another name is still named.
- **DuckDB: `main` is no longer treated as a system schema.** A diagram
  or a schema diff of a whole DuckDB connection left out the tables of
  `main`, and the catalog did not load it ahead of time.

## [0.3.4] - 2026-12-25

### Added

- **ClickHouse dashboard.** Overview (queries running, queries and
  failures per second, rows and bytes selected and inserted per second,
  memory of the server's limit, connections, merges and mutations, the
  most parts in one partition, with lines over time on a wide terminal),
  Queries (what runs now with progress and memory; kill a query), Merges,
  Mutations (those not done and why they fail; kill one), Tables (by size
  on disk, with parts and compression ratio), Parts (partitions nearing
  the insert limits), Replication and its queue (only with replicated
  tables), Disks and Recent (slow and failed queries of the last hour from
  `system.query_log`). A system table the user can't read is a note with
  the server's reason; the other pages still work.

- **Schema diff: `:diff public staging:public`.** Two schemas, of one
  connection or of two (Postgres and DuckDB schemas, MySQL databases,
  SQLite databases and attached ones), compared table by table on a page
  of their own: tables added, removed and changed, and for each its
  columns, keys, indexes, checks, triggers and comments, the two
  definitions one above the other. `s` puts the script that turns one
  into the other in a new editor tab; nothing runs it. Another saved
  connection is opened read-only for the reading.

- **ClickHouse structure page (`I`).** Columns say the kind of their
  default (`materialized toDate(ts)`, `alias …`, `ephemeral`) and no
  longer end in an empty `default`; primary key columns are marked, and
  the sparse primary key and skip indexes (type, granularity, size) are
  listed. Under Properties: the engine with its arguments, sorting,
  primary, partition and sampling keys, TTL, settings that are not
  defaults, comment, rows, size on disk and uncompressed with the
  compression ratio, active parts and partitions, projections and column
  codecs. A view shows its query, a materialized view its query and the
  table it writes to, a dictionary its source, layout, key, lifetime,
  status, elements and memory. The line about diagrams and foreign keys
  is no longer shown for databases without foreign keys.
- **ClickHouse catalog:** the database of the URL or profile is listed
  first and opened on connect; a materialized view's hidden
  `.inner_id.…` table is no longer listed beside the tables; a
  dictionary is marked `dict` (not a table), opens with `SELECT *`, and
  `s` shows its `CREATE DICTIONARY`. Plugins can mark an entry `"open"`
  and use the `dictionary` kind.
- **`tablecli --connections`** lists the saved connections (name, adapter,
  environment) and ends, as aligned columns or with `--format` as csv,
  tsv, json or jsonl: for shell completion, fzf and terminal multiplexers.
- **Rex: connections in the command palette and in a pane.** Two Lua
  files in `contrib/rex` for the Rex terminal multiplexer: an action that
  picks a saved connection (or takes a file or a URL) and opens it in a
  new tab, and a pane that lists the saved connections and opens one with
  Enter. The pane needs Rex Server 1.1, whose block API is experimental.

### Changed

- **`Shift+Tab` goes to the previous pane**, in every mode (it went to
  the next one, as `Tab` does). While typing, `Tab` still indents and
  `Shift+Tab` still dedents a selection; to reach the results from the
  editor, `Esc` then `Tab` (or `3`). `next_pane` and `prev_pane` can be
  bound in `[keys]`.
- **A ClickHouse table's rows are not edited by its primary key**, which
  doesn't make rows unique (many rows can share one): editing says so
  instead of sending an `UPDATE` that could change many rows. The facts
  of a structure page are under "Properties" (a data file's still under
  "File").
- **Indexes on the structure page say more.** A Postgres index shows its
  definition from its method on (`USING btree (placed_at DESC)`, `USING
  gin (tags)`, `INCLUDE`, `WHERE …`), the index of a UNIQUE or EXCLUDE
  constraint the constraint (`UNIQUE (sku)`); a MySQL index with a
  prefix length, a descending part or a type other than BTREE shows its
  type and key parts (`BTREE (`title`(20), `at` DESC)`, `FULLTEXT
  (`body`)`).

### Fixed

- **ClickHouse dashboard, Recent: the `type` column is as wide as its
  values.** Its type line no longer spells out the whole `Enum8(…)`.
- **Dashboard: no row action on a page without rows.** The hint bar no
  longer offers an action (such as "Kill the query") when the page has
  no row, and `m` says "No row to act on" instead of opening a menu
  whose actions could only fail.
- **A statement that fails after some of its rows arrived keeps them.**
  The rows received are a page before the error's, as the headless
  output prints them before the error; before, the pane showed the
  error alone.
- **ClickHouse: an error is the server's message.** A failed statement
  printed raw lines of the result format (`[]`, `[]`, `["Code: 47. …"]`);
  it now reads `Code: 47. DB::Exception: … (UNKNOWN_IDENTIFIER)`. An error
  after rows were sent keeps the rows received and is reported after
  them, never shown as a row.
- **Postgres: `channel_binding` is honoured.** A hosted service's URL
  ending `?sslmode=require&channel_binding=require` now refuses a login
  that isn't bound to the TLS session; before, everything but `sslmode`
  was dropped and `require` wasn't enforced. `disable`, `prefer` (the
  default, as libpq) or `require`, in the URL or the connection form.
  Any other URL option tablecli doesn't use is named once when the
  connection opens ("URL options ignored: …", option names only), and
  the connection still opens.

## [0.3.3] - 2026-12-15

- **Fixed:** through PgBouncer in transaction pooling mode with prepared
  statements, as on Neon's pooled endpoints, the first table opened showed
  its rows and every later one with a different number of columns failed
  with "DataRow field count does not match the number of columns" (one with
  as many columns of other types could show wrong values). Each statement
  now fetches its rows with a statement text of its own, which a pooler
  can't confuse with an earlier one's.

## [0.3.2] - 2026-12-13

- **Moving with other keys**: `move_left`, `move_down`, `move_up` and
  `move_right` in `[keys]` give `h j k l` to the keys of another layout
  (Colemak-DH's `m n e i`), in every pane and list, with counts and
  operators, never while typing. The hint bar shows your own key for an
  action.
- **Fixed:** a mistake in `settings.toml` (an unknown action or key in
  `[keys]`, a bad colour, a file that can't be read) went by unseen when
  tablecli was started with a database: the status line showed it for an
  instant before "Connected to …", and only the last of several. They
  are now all listed in a message to acknowledge.

Settings written for 0.3.1 work unchanged; connections, the state
database and the plugin protocol (version 1) are as in 0.3.1. See
"Moving with other keys" in `docs/usage.md` for the rules and a
Colemak-DH example.

## [0.3.1] - 2026-12-09

The first release with MongoDB: 0.3.0 was tagged but never built (its
release run skipped every build), so nothing was published under it.

- **MongoDB** (new, experimental), as a plugin, `tablecli-mongodb`, in
  every archive, installer and the Homebrew formula, next to `tablecli`
  as `tablecli-duckdb` is:
  - connect with `mongodb://`, `mongodb+srv://` or a saved connection;
    databases, collections, views, fields and indexes in the catalog;
  - open a collection and filter it from the `/` bar (`total > 100`,
    `customer.city ~ os`, or a filter document), sort it and count it;
    fields that lead an index are marked;
  - documents in the grid, with a missing field told apart from a null
    one, fields that appear in later documents added as columns, and
    nested documents in the JSON tree;
  - shell statements in the editor (`db.orders.find({…})`, `aggregate`,
    `countDocuments`, `distinct`, `show`, `use`, the server's commands),
    read by tablecli itself, without JavaScript, with completion of
    collections, methods, fields, operators and pipeline stages;
  - a collection's fields from a sample, its indexes, validation and
    options (`I`), and the statements that would create it again (`s`);
  - plans as trees (`:explain`, `:explain analyze`), on MongoDB 6, 7
    and 8, both engines;
  - exports in Extended JSON that `mongoimport` reads back as the same
    documents.

  **What writes:** tablecli's own features only read in this version,
  and the shell's methods that write (`insertOne`, `updateMany`, `drop`,
  …) are refused. A server command (`db.runCommand({insert: …})`) and an
  `aggregate` ending in `$out` or `$merge` are sent, behind the guards a
  SQL statement has: refused with `--read-only`, confirmed on a
  production connection. Editing comes next. See the MongoDB section of
  `docs/usage.md`.
- **Status reports to the terminal:** a statement running for more than
  two seconds, its end, an error and a confirmation waiting are reported
  through the Program Status Protocol (OSC 7501), so a terminal that
  reads it can show what a pane you have left is doing; also for runs
  with `-e` and `-f`. Terminals that don't know it ignore it;
  `status_reports = false` in the settings turns it off.
- **Fixed:** on a browsed table, `s` pressed again on a column other than
  the first sorted by the first column instead of turning the sort round:
  the cursor now stays on its column when the table runs again, and `s`
  goes ascending, descending, unsorted.
- **Fixed:** a connection URL typed with its password in it was printed
  back whole when its adapter was missing or the target was not
  understood; the password is now left out.
- **DynamoDB:** an attribute first seen on a later page of items becomes
  a column then, instead of being left out; an attribute an item doesn't
  have is shown as a dimmed `·`, apart from a NULL, and left out of a
  JSON export.
- **Plugin protocol** (still version 1): a host says `"documents": true`
  in `hello` and then takes `columns_added` events and absent cells
  (`docs/plugins.md`); plugins and hosts that don't know it work as
  before, a 0.2.2 `tablecli-duckdb` beside this `tablecli` included.

Connections, the state database and saved diagrams are as in 0.2.2; the
settings file gains one optional key, `status_reports`.

## [0.3.0] - 2026-12-09

Tagged, never built: see 0.3.1, which has the same changes.

## [0.2.2] - 2026-12-07

- **Older Linux:** the Linux binaries need glibc 2.28 instead of 2.35,
  so tablecli installs and runs on RHEL, Rocky and AlmaLinux 8 and 9,
  Amazon Linux 2023, Debian 11 and Ubuntu 20.04. On RHEL 9 and Amazon
  Linux 2023 the installer refused before, and the DuckDB plugin did not
  load.
- **Fixed, MySQL and MariaDB:** with a row limit (the default), a
  `SHOW WARNINGS` after an edit could list nothing and `ROW_COUNT()` say
  0: a statement tablecli sends for the limit came between the two.
  `SHOW WARNINGS`, `SHOW ERRORS`, `GET DIAGNOSTICS`, `ROW_COUNT()` and
  `@@warning_count` now answer about the statement before them.
- **Security:** `serde_json` 1.0.157, for two advisories
  (RUSTSEC-2026-0649, RUSTSEC-2026-0650); tablecli parses JSON that
  comes from databases and plugins.

Settings files, the plugin protocol (version 1) and the state database
are as in 0.2.1.

## [0.2.1] - 2026-12-06

Two days after 0.2.0, from a reader's suggestion: follow keys of several
columns between tables of the same name in different schemas. Following
a key (`o`) and listing the rows that reference a row (`O`) were right,
and are now tested that way on Postgres, MySQL and MariaDB, DuckDB,
SQLite and SQL Server. Four things around them were not.

- **Fixed:** on DuckDB with another database attached, the columns of a
  key (and of a primary key) were read once per database, and `O` listed
  the other database's keys as well.
- **Fixed:** the diagram of a whole MySQL or MariaDB connection drew the
  system databases, gave tables of the same name in two databases one
  label, and dropped or mislinked the keys between them. A table's label
  now says its schema or database when the diagram spans several, and
  `:erd crm.customers+` finds a table by its database.
- **Changed:** `O` names the schema of a referencing table when it is
  not the row's own (`sales.orders.customer_id`), so two tables of one
  name read differently.
- **Changed:** the header mark of a key into another schema says which
  (`→ crm.customers`).

Settings files, the plugin protocol (version 1) and the state database
are as in 0.2.0.

## [0.2.0] - 2026-12-04

Three days after 0.1.0, and mostly what its first readers asked for.

- **Dashboard:** one click from any connection: sessions, who blocks
  whom, queries per second with a line over time, table and index
  sizes, slow queries; a query cancelled or a session ended from its
  row. Postgres, MySQL and MariaDB, SQLite and DuckDB. On a connection
  of its own; nothing is polled in the background.
- **Maintenance:** each database's own actions (`VACUUM`, `ANALYZE`,
  `REINDEX`, …), each saying what it does and what it locks, on a
  table or a database, confirmed before it runs.
- **Charts:** any result with a number column as a line or bar chart, a
  first chart guessed from the columns, what goes across and up chosen
  from labels on the chart, exact values read with a marker.
- **Query plans:** MariaDB's `EXPLAIN` and `ANALYZE` as a tree, like
  Postgres, SQLite and SQL Server. Postgres steps are named as Postgres
  names them, with loops, workers and subplans, and the step that took
  the most time is the one marked, also in parallel plans and on SQL
  Server's actual plans. A long step wraps under itself.
- **Diagram:** a row in the catalog; three levels of detail (columns,
  keys, names); a table with what is one or two steps around it, walked
  from table to table.
- **Results:** columns use the width there is, and `F` fits one column
  to its content. Notices and warnings from the server are shown.
- **In a shell:** SQL piped in runs (`echo "select 1" | tablecli db`).
  `Ctrl+C` asks to quit when there is nothing to cancel or copy, and a
  second one leaves.
- **Fixed:** a terminal window closed on tablecli could leave it running
  at full CPU; a plan of an unexpected shape could crash the plan view;
  on MariaDB a statement's own error was hidden behind one about the
  plan's format.
- **Windows (preview):** characters typed with AltGr (`@`, `{`, `[`) are
  no longer read as Ctrl+Alt chords, which kept them out of the editor.

Settings files, the plugin protocol (version 1) and the state database
are compatible with 0.1.0 in both directions.

## [0.1.0] - 2026-12-01

The first release: a terminal UI for databases in one binary, for macOS
and Linux. Windows builds are published as a preview.

- **Databases:** SQLite, PostgreSQL, MySQL and MariaDB, and DuckDB with
  CSV, Parquet and JSON files, folders of them and S3 buckets.
  Experimental: SQL Server, ClickHouse, DynamoDB and any ODBC source. A
  database can also be added as a plugin, in any language.
- **Catalog:** tables, views, columns, keys and definitions of every
  database of a server, with search; ER diagrams in the terminal (`:erd`).
- **Editor:** highlighting, autocomplete that knows the schema, the
  query's CTEs and aliases, formatting, vim keys or modeless keys,
  history, saved queries, the external editor.
- **Results:** rows as they arrive, with a row limit that stops the
  server; sort, filter, follow foreign keys, edit cells, JSON as a tree,
  compare two results, a page per result set of a script, EXPLAIN as a
  tree; export to CSV, JSON, Markdown, `INSERT`s and Parquet.
- **Connections:** saved, with passwords in the OS keychain or from a
  command; SSH tunnels, commands to run before connecting, Docker
  discovery; a project's connections in git, which run nothing until
  trusted.
- **Careful with production:** read-only mode, confirmation before
  writes on connections marked production, a warning when a remote
  connection isn't encrypted or verified, transactions shown and never
  lost silently.
- **Scriptable:** `tablecli db -e "select …"` prints CSV, JSON or a
  table; `--read-only` and `--timeout` apply there too.
- **Light:** about 15 MB, starts in a few milliseconds, and streams a
  result of any size in a few megabytes of memory. The DuckDB engine is
  a separate, optional 47 MB program next to it.
- **Install:** Homebrew, an installer script, Nix, or an archive.

Since 0.1.0-rc.4 only the version and the README changed. From this
release on, the settings files, the plugin protocol and the state
database stay compatible: a change is either backward compatible or
comes with a new protocol version and a migration.

## [0.1.0-rc.4] - 2026-12-01

Fourth pre-release, and the first from the public repository
(`github.com/tablecli/tablecli`). It is there to try the release build
and the installers before 0.1.0.

- **Project files and trust:** a project's connections file runs nothing
  until you trust it, and the dialog shows what it would run, load and
  connect to. A remote connection that isn't encrypted or verified gets a
  warning. State files are private.
- **Read-only mode** refuses more: a write hidden after a read, T-SQL
  statements that follow without `;`, and the functions that change
  something even in a read-only transaction (ending another session,
  advisory locks, `NOTIFY`, files on the server, other servers).
- **Transactions:** the "transaction open" mark follows the server; a
  session lost inside a transaction is reported on Postgres, MySQL and
  SQL Server; two tabs on one connection run one after the other.
- **Editing rows:** edits go to the connection the rows came from, a
  failed apply rolls back and keeps the edits, typed numbers are kept
  exactly, and an apply that changes no row, or more than one, says so.
- **Ending well:** `SIGTERM`, a closed terminal and `Ctrl+C` end tablecli
  like quitting, also with the external editor open: tabs saved, the
  terminal restored, tunnels and `before_connect` commands stopped.
- **Speed:** a row limit stops the query on MySQL as on Postgres; plugins
  aren't started at every launch; a frame is one write to the terminal.
  [How it compares](docs/comparison.md) with other terminal tools.
- **Databases:** fixes from a review of every adapter: Postgres types
  without a decoder, DuckDB nested values and `TIME_NS`, ClickHouse
  strings that aren't UTF-8 and wide integers, DynamoDB columns, MySQL
  comments and TLS, SQLite's count of affected rows.
- **Windows and Linux:** commands with quotes (password commands,
  `before_connect`, the external editor) work on Windows; on Linux a
  signal no longer leaves the external editor running.
- **Installing:** the Nix flake builds on Linux and macOS and has a lock
  file. Building from source needs Rust 1.95 or newer.

## [0.1.0-rc.3] - 2026-11-17

Third pre-release, for testing.

- **Files and S3:** a folder or an S3 bucket in the catalog (`tablecli
  ~/data`, `tablecli s3://bucket/prefix`); CSV, TSV, Parquet and JSON files
  open like tables, partitions as one table, Parquet row counts from
  metadata, DuckDB SQL across them. AWS credential chain or a keychain key;
  S3-compatible stores.
- **ER diagrams:** `:erd` draws tables and foreign keys in the terminal, for
  a schema or some tables (`:erd orders+`); find and open tables from it;
  Mermaid `erDiagram` files draw without a database.
- **Results:** a page per result set of a script, with a failed statement as
  the last page; long errors scroll and copy; compare two results; export
  to Parquet; column picker and order; row view; JSON as a foldable tree.
- **Tabs:** a list of every tab (`'`), reopen closed tabs, rename, and
  diagrams and browsed tables (with filter and sort) come back after a
  restart.
- **Databases:** SQL Server and ClickHouse; DuckDB and ODBC as plugins
  (plugins in any language); every database of a server; reconnect after
  a dropped connection; server-side browsing of big tables.
- **Safety and servers:** read-only mode, write confirmation for production
  connections, query timeout, SSH tunnels, pre-connect commands, Docker
  discovery, project connection files, environment variables in settings.
- **Editor:** vim editing, formatting, autocomplete that knows CTEs and
  aliases, catalog search (`/`), headless mode (`-e`), EXPLAIN as a tree,
  click and drag in the editor.
- **Look:** custom themes, bigger catalog arrows that toggle on click.
- Binaries for macOS (Apple silicon, Intel), Linux (x86_64, arm64) and
  Windows; the DuckDB plugin is 47 MB and optional.

## [0.1.0-rc.2] - 2026-11-09

Second pre-release, for testing.

- Light theme, picked automatically from the terminal's background
  (`theme` in `settings.toml`, `--theme`).
- Crash reports, opt-in debug log (`--log debug`), and `--paths`.
- One button style everywhere (`Edit (e)`), Disconnect (`x`), stacked
  dialogs in the connections list, and JSON pretty-printed in the cell viewer.
- Linux arm64 binaries now run on glibc 2.35+ (Ubuntu 22.04, Debian 12).

## [0.1.0-rc.1] - 2026-11-09

First pre-release, for testing.

- Terminal database browser: catalog, SQL editor with highlighting and
  autocomplete, streaming results grid, tabs saved per connection.
- Adapters: SQLite, PostgreSQL, DuckDB, MySQL/MariaDB, DynamoDB.
- Saved connections, with secrets in the OS keychain (macOS Keychain, Windows
  Credential Manager, Linux Secret Service or kernel keyring) or from a
  `password_command`.
- Mouse support throughout, resizable panes, and a memory cap on results.
- Binaries for macOS (Apple silicon, Intel), Linux (x86_64, arm64) and
  Windows; a Nix flake.

## Decision log

### 2026-12-29 — The mutation panel writes a long WHERE one condition per line

Tried on a table whose sorting key has three columns, the panel wrapped
the statement's WHERE in the middle of a timestamp. A single row's
conditions now stay on one line only while that line is short (52
characters, what the panel's 78 columns leave); longer, each `AND` gets
a line of its own, in the panel and in the statement that goes to the
editor and the clipboard. Several rows keep one parenthesised line each.

### 2026-12-29 — Rows are added to ClickHouse tables, and to any table without a key

- **What:** adding rows (`a`, `D`, then `w`) needs a table, not a row
  key. The key check is now separate: `Target::key` says which columns
  single out a row or why none do, and only changes and deletions of
  rows the table has need it (`edit_statements` asks for it there).
  Rows added in the grid are local until written, so they are edited
  (`e`) and dropped (`d`) without a key, on every database; the
  table's own rows keep the key check, or on ClickHouse the panel. On
  ClickHouse the `INSERT` leaves out the cells left empty (the table's
  `DEFAULT` and `MATERIALIZED` expressions apply) and never names a
  `MATERIALIZED` or `ALIAS` column (`ColumnInfo::computed`; a cell of
  one isn't edited); an `EPHEMERAL` column may be written. A row left
  empty is `INSERT INTO t (first column) VALUES (DEFAULT)`: ClickHouse
  has no `DEFAULT VALUES` and no `() VALUES ()`. Values typed are
  written quoted, which ClickHouse's `VALUES` parses by the column's
  type (dates, `DateTime64`, `Bool`, `Enum`, `IPv4`/`IPv6`, `UUID`,
  `FixedString`, and arrays, maps and tuples typed in its own syntax,
  which the server checks), numbers bare. A duplicated row's arrays,
  maps, tuples and nested values, read as the server's JSON, are
  written as ClickHouse literals of their type (`typed_literal`):
  quoted back as JSON, a string inside them can't be parsed. A
  duplicate keeps a key that doesn't make rows unique (it only drops a
  row key the database would assign). The review of a connection
  without transactions says, for inserts, that each row is inserted at
  once and can't be rolled back, on lines short enough for 80 columns.
- **Why:** the owner's decision for ClickHouse (no edits or deletes
  from the grid) keeps inserts, which are what ClickHouse is made for.
  The add-row flow was blocked by the same check that refused edits (a
  key that isn't unique, or none); an `INSERT` needs no key, so the
  conditions are separated rather than ClickHouse special-cased in the
  check, and keyless tables elsewhere gain the same.
- **Alternatives:** `INSERT … FORMAT JSONEachRow` with the row as JSON
  (exact for every type, but not the `VALUES` a user reads and expects
  to see in the review); every cell in the column list with `DEFAULT`
  for the empty ones (longer, and `DEFAULT` is not in every dialect's
  `VALUES`).

### 2026-12-29 — ClickHouse rows are not edited or deleted from the grid; a panel shows the mutation

- **What:** on a database whose rows change by mutation
  (`Dialect::changes_rows_by_mutation`, true for ClickHouse), `e` and
  `d` on rows the table has open a panel (`mutation.rs`,
  `ui/mutation.rs`) instead of a status-bar error. It says why (an
  `UPDATE` or `DELETE` is a mutation that rewrites, in the background,
  every data part holding a matching row; a table's key doesn't make
  its rows unique) and shows `ALTER TABLE db.t UPDATE col = <current
  value> WHERE …` or `ALTER TABLE db.t DELETE WHERE …`, coloured as the
  editor colours it, long values cut on screen only. The `WHERE` names
  a row by the sorting-key columns (`TableInfo::sorting_key`, the plain
  columns of `system.tables.sorting_key`) when the result has them all
  and their values can be written, otherwise by every column shown;
  floats (equality on them is unreliable: a `Float32` 1.1 is not
  `1.1`), arrays, maps, tuples and binary values are left out, and the
  panel lists them. It always says the statement may match more than
  the row, since no column set is known to be unique, says when the
  column is in the sorting key (ClickHouse refuses to `UPDATE` it), and
  writes `WHERE 0` when nothing names a row. `Enter` puts the statement
  in a new tab's editor, `c` copies it, `Esc` or a click outside
  closes. Read-only mode, a running query and a table still loading
  keep their own messages first, as on other databases. A value set
  from an array, map or tuple is written as a ClickHouse literal of its
  type (`typed_literal`: the adapter reads such values as the server's
  JSON, which ClickHouse can't read back as text). The panel's
  statement leaves out `SETTINGS mutations_sync`: the mutation runs in
  the background as ClickHouse means it to, and the dashboard's
  Mutations page follows it.
- **Why:** decided by the project owner: ClickHouse is for analytics,
  not for updates, so tablecli does not offer cell edits or row
  deletes there and never runs a mutation on the user's behalf from
  the grid (inserting rows is offered, a separate change). A mutation
  can rewrite gigabytes of parts to change one value, and with a key
  that isn't unique the row edited may not be the only one changed.
  Saying so, with the statement ready to check and run by hand, is
  more use than a one-line refusal. The property is the dialect's, not
  a test on the adapter's name, so a plugin speaking ClickHouse gets
  the same.
- **Alternatives:** editing as a mutation shown in the review before it
  runs (rejected by the owner, for the reasons above); a lightweight
  `DELETE FROM` (ClickHouse's lightweight delete), still a mutation
  of its own kind and still unsure to match one row; naming the row by
  every column always (more precise, but long and fragile with
  `DateTime64` and floats: the sorting key is what ClickHouse itself
  finds rows by).

### 2026-12-29 — Connections are closed at exit; a file database writes back its log

- **What:** `Connection::close` of a connection held on a blocking
  driver's thread (SQLite, DuckDB, Files, ODBC: `spawn_blocking_connection`)
  now ends that thread and waits until it has dropped the driver
  connection, cancelling a statement still running first; commands
  still queued are not run, and the connection answers
  `Error::Closed` afterwards. Headless runs (`-e`, `-f`, piped) close
  their connection however they end: done, a failed statement, or a
  signal (its statement has been cancelled by then). Quitting the
  interface, by `q` or a signal, closes every session's connection and
  every dashboard's own, side by side, once the terminal has been
  given back. A plugin whose host goes away without `close` closes its
  connection at end of input. The demo database's connection is
  closed before the interface opens the file again.
- **Why:** a headless write to a DuckDB file left `n.duckdb.wal`
  beside it, and SQLite in WAL mode a `-wal` file with content. The
  connection was only dropped, which let its thread drop the driver
  connection after the process had already exited (`close` was the
  default no-op for these), so DuckDB never checkpointed. Nothing was
  lost, but copying the file alone missed the last writes. With the
  DuckDB plugin (the default build) the plugin process ended the same
  way, at end of input, without closing.
- **Bounds:** a blocking connection's close waits at most 2 seconds
  (`CLOSE_TIMEOUT` in `tablecli-core`, what a plugin host already gives
  a plugin to close); quitting and a headless run wait at most 3 for
  all of them. An idle file database closes in milliseconds; past the
  bound the log is left for the next open to replay, as before. A
  headless signal is still ended by the last-resort timer if closing
  hung.
- **Server adapters:** their `close` stays as it was (a no-op for most,
  closing the socket for SQL Server, the plugin's `close` request): no
  round trips were added. Read-only opens write and checkpoint nothing
  (DuckDB's file is unchanged by a read-only run; SQLite in WAL mode
  still creates and updates its `-shm` index, and an empty `-wal`, as
  every SQLite reader of such a file does).

### 2026-12-29 — Release 0.3.5 published and checked

`v0.3.5` was tagged on the commit whose CI was green and the release
build passed in every job. Checked afterwards: the installer in fresh
Rocky Linux 8 and Ubuntu 22.04 containers on amd64 and arm64, the macOS
arm64 archive against the checksum in the Homebrew formula, and the
formula's version. The list is in
[release-0.3.5.md](docs/plans/release-0.3.5.md), with what was not
checked (the Windows archive beyond its build).

### 2026-12-29 — Version 0.3.5; ClickHouse listed as stable

- **What:** version 0.3.5, a patch release: ClickHouse plans as a tree,
  maintenance actions (with Attach partition), the schema diff without
  the TUI (`--diff`) and SQL files as one of its sides on SQLite and
  DuckDB, two DuckDB fixes, and zbus 5.19.1. Its plan and checks are in
  [release-0.3.5.md](docs/plans/release-0.3.5.md).
- **Why now:** 0.3.4 was built with zbus 5.19.0, which RUSTSEC-2026-0724
  covers (Linux builds only), so the fix should not wait for more
  features.
- **ClickHouse's mark:** the README's table moves ClickHouse from
  Experimental to Stable. Milestone 39 set that as its goal, and the
  catalog, structure page, dashboard, plan tree and maintenance are in
  and tried by hand on a server with tens of millions of rows. What the
  word does not cover is said next to it and in the milestone: tested
  on 25.8, on a single node (one replicated table with Keeper), not on
  clusters or ClickHouse Cloud; cell editing stays refused (39.6 is
  still to decide) and a recording is still to make (39.7).

### 2026-12-28 — zbus 5.19.1 for RUSTSEC-2026-0724, two yanked crates replaced

`cargo deny check` began failing in CI on an advisory published after the
last green run: zbus 5.19.0 (the Linux secret service's D-Bus client, by
way of `secret-service`) stops reading its connection at a message whose
header has a field it doesn't know. The lock file moves to 5.19.1, the
patch release that fixes it. In the same pass pin-project-lite 0.2.17 and
serde 1.0.229, both yanked since, move to 0.2.19 and 1.0.230. Lock file
only: no manifest changes.

### 2026-12-28 — ClickHouse: Attach partition, for what a DETACH put aside

Detach partition was offered, but a detached partition could only be
brought back by typing `ALTER TABLE … ATTACH PARTITION ID '…'`. The
table's maintenance now offers Attach partition once for each detached
partition, read from `system.detached_parts` grouped by `partition_id`
(rows with a NULL or empty ID, folders that aren't parts, left out).

- **Only partitions whose detached parts all have an empty `reason`.**
  A `DETACH` leaves the reason empty; the server fills it when it puts
  a part aside itself (`broken`, `unexpected`, `ignored`, `clone`, …).
  `ATTACH PARTITION` would skip such parts and attach the others, so a
  partition holding any is not offered: what was wrong with it is for
  the user to look at, not to paper over with a click. Offering the
  clean parts of a mixed partition was the alternative; it would attach
  part of a partition without saying so.
- **Shown with its number of detached parts**, not its size:
  `bytes_on_disk` is not in every server version's
  `system.detached_parts`, and a choices query that fails fails the
  whole menu. The `only_if` reads `system.detached_parts`, so a user who
  can't read it gets no Attach rather than an error; a table with
  nothing detached gets none either.
- Guarded like the others: the statement is shown before it runs, and
  none is offered in read-only mode. Detach's description now points to
  Attach partition instead of the statement to type.

### 2026-12-28 — Schema diff scripts: DuckDB's current database unnamed

A script written for a DuckDB file named every object with the database
too, and DuckDB names a file's database after the file: from `d.duckdb`
the script said `CREATE TABLE "d"."main"."audit"`, which runs only on a
file called `d.duckdb`. That defeats `--diff` in CI, where the script
is written from one copy and run on another. The rule now
(`schema_diff::script_database`): the script names the side's database
only when it is not the connection's current one (`SELECT
current_database()`, the file opened unless `USE` moved away). An
attached database is still named: without it, the statements would go
to the current database. When the current database can't be read, the
database is named, which is right on the connection it was read from.
Every statement takes its names from one place, so tables, indexes,
keys and `REFERENCES` all follow; a key to a table of another schema in
an attached database now names that database too (DuckDB has no keys
across databases). Postgres keeps one database per connection and its
catalog has no database above the schemas, so its scripts never named
one; SQL Server, the other dialect whose databases hold schemas, has no
scripts.

### 2026-12-25 — Schema diff: an unknown connection's message without a gap

The message for `:diff` naming a connection that isn't saved had a run
of spaces in its middle ("as the catalog      shows it"): a string
literal broken over two lines without the continuation. One space now.

### 2026-12-25 — `similar` for the changed lines of a definition (33.6)

The page showed a changed trigger, check or index as its left text above
its right one, each whole: for a trigger body of thirty lines that
differ in one, the reader compares sixty lines by eye. A definition of
several lines on either side is now shown once through a line diff
(`similar`, Apache-2.0, 2.7.0, no dependencies of its own, only its
`text` feature): the shared lines dimmed, the others marked `left` and
`right`. Definitions of one line (most checks and indexes, Postgres
triggers) are shown as before: a line diff of one line says nothing
more, and marking words inside it would need styled pieces of a line,
which the page's lines (one tone each) do not have. A diff algorithm is
more than "a few lines", so the dependency is worth it.

### 2026-12-25 — SQL files as a side of the schema diff, in memory (33.6)

A side of `:diff` or `--diff` may be a folder of `.sql` files or one
file: they are run in name order on a new in-memory database of the
other side's kind (`schema_diff/files.rs`), its only schema is read as
any side is, and the database is closed. SQLite and DuckDB only, which
need no other program; Postgres and MySQL need a server, and the
throwaway container the plan describes is the next step, so for them
(and every other database) the side is refused with one line.

- **A path is told from a schema by its look**: it starts with `/`,
  `./`, `../` or `~/` (and the Windows forms, a drive among them), is
  `.`, `..` or `~`, or, with no colon in it, holds a `/` or `\` or ends
  in `.sql`. Checked on the side's text with its quotes taken off, so a
  quoted path may hold spaces. A colon makes a `connection:schema`
  unless the side starts like a path: a connection named `team/dev`
  stays one. A schema whose name looks like a path can't be named; that
  seemed rarer than a path without `./`.
- **The other side's kind** chooses the database, found in the registry
  by the dialect (`sqlite`, `duckdb`: the DuckDB plugin included), with
  `path = :memory:`; core is untouched. Two sides of files use the
  connection in view.
- **A folder's own `.sql` files**, not its subfolders', sorted by file
  name (byte order: `01_`, `02_` prefixes order them). An empty folder
  is an error rather than an empty schema: the diff would read as
  "drop everything", more likely a wrong path than a wish.
- **Every file is read and split first** (the core statement splitter,
  in the side's dialect), so a file that isn't UTF-8 fails before
  anything runs; a failing statement stops it, named by its file, its
  number in the file and its line.
- **Nothing written anywhere.** The files are the user's, but a diff
  promises to only read: on SQLite `ATTACH` (which creates a missing
  file) and `VACUUM` (`VACUUM INTO` writes one) are refused before
  anything runs; DuckDB is given `enable_external_access = false` and
  `lock_configuration = true` first, which stops `COPY … TO`, `ATTACH`,
  `EXPORT` and extensions, at the cost of files that need an extension.

### 2026-12-25 — `--diff`: the schema diff without the TUI (33.6)

`tablecli TARGET --diff [LEFT] RIGHT` reads both sides as `:diff` does
(the same reading and comparing code, a side spelled the same way) and
prints the script the page's `s` writes on standard output and a
summary on standard error: the counts and a line per table that differs.

- **Exit codes.** 0 alike, 3 they differ, 1 an error. Every error of
  tablecli exits 1 already and clap exits 2 for a mistyped command line,
  so neither could also mean "they differ" without a CI script mistaking
  a failure for a difference (`diff` and migra use 1 and 2, which are
  taken here).
- **An incomplete comparison is an error.** A table whose structure a
  side can't read is left out of the comparison, as on the page; here
  that exits 1 after printing what was compared, since "alike" would be
  a claim about tables that were not read.
- **One argument per side.** clap takes one or two values; each is
  parsed as one side of `:diff`, with a space being part of a name (the
  shell has split the arguments already).
- **Other connections** are saved ones (and a trusted project's),
  opened read-only. A connection whose password would be typed can't
  ask here: the error says it could not connect. `--password-stdin`
  applies to the target, as with `-e`.
- **Where none is written** (two kinds of database, a dialect with no
  scripts) stdout stays empty and stderr says why; the exit code still
  says whether they differ.

### 2026-12-25 — The Maintenance menu entry names no single database's actions

The catalog menu read "Maintenance…: analyze, vacuum, reindex", which is
Postgres's list and wrong on ClickHouse now that it has maintenance
actions of its own (and loosely right on MySQL). The hint is now
"optimize, analyze, rebuild": words for what the actions do on every
database that has them, the exact list being in the menu it opens.

### 2026-12-25 — ClickHouse maintenance from the catalog menu (39.5)

The ClickHouse dashboard gets a Maintenance page, and through it a
table's and a dictionary's catalog menu the actions: `OPTIMIZE TABLE`
and `OPTIMIZE TABLE … FINAL`, `ALTER TABLE … DROP PARTITION ID` and
`DETACH PARTITION ID`, `SYSTEM STOP MERGES` and `SYSTEM START MERGES`
for the table, and `SYSTEM RELOAD DICTIONARY`. They go through the
existing mechanism (milestone 28.5): the confirmation shows the
statement, it runs as the user's statement in a Maintenance tab,
read-only offers none, and a production connection adds its warning
(a dropped partition is `ALTER … DROP`, destructive).

Three things the mechanism lacked, each added in core where the other
adapters can use them, none of them ClickHouse-specific:

- **A dictionary scope** (`ActionScope::Dictionary`, `for_dictionary()`,
  `dictionary` in the plugin protocol): the scopes were the database, a
  table and a materialized view; a dictionary's catalog menu now has
  Maintenance… too.
- **Choices** (`Maintenance::choices`): a query whose rows each make one
  entry of the list, the first column going into the statement at
  `{choice}` as a string literal and the last shown after the name. A
  partition has to be one the table has; a prompt to type it would let
  one type a partition that isn't there, or an expression where the
  statement takes an ID. The list is the smallest design that fits the
  existing list and confirmation: the partitions come from
  `system.parts` (active parts, by `partition_id`, which the statement
  takes whatever the partition key's type, at most 100), each with its
  rows and size. With no row the action isn't offered. Plugins carry it
  as `choices`.
- **`{name_text}` and `{database_text}`**: the object's own name and its
  database's as string literals, beside `{object_text}` (the qualified,
  quoted name, which only Postgres can turn back into an object, with
  `::regclass`). ClickHouse's `only_if` queries look the table up in
  `system.tables` with them.

What decides which are offered: Optimize and the merges only when the
engine ends in `MergeTree` (the family that has parts and merges,
replicated and Cloud's `SharedMergeTree` included); the partitions only
when the table has a partition key too (an unpartitioned table's one
partition, `all`, is the whole table: dropping it would empty the
table, which is not what a partition action is for). The listing of what is offered moved
from the application to core (`dashboard::offered`), so the adapters'
tests check what the menu lists.

Not offered: a materialized view's own actions (its inner table is
hidden from the catalog; `OPTIMIZE` on the view reaches it, but was not
tried), `ON CLUSTER` forms, and `ATTACH PARTITION` (a detached part is
not in the catalog). Tested against a 25.8 container: each action on a
partitioned MergeTree table, an unpartitioned ReplacingMergeTree, a
`Log` table (none offered) and a dictionary, with its effect, and every
statement refused on a read-only connection; in the application, a
partition dropped after the confirmation, and none offered or run
read-only. Sources: ClickHouse's documentation of `OPTIMIZE`,
`ALTER TABLE … PARTITION`, `SYSTEM` statements and `system.parts`.

### 2026-12-25 — ClickHouse plans as a tree (39.4)

The plan is asked as `EXPLAIN json = 1, indexes = 1, actions = 1` and
read into the same steps as the other databases' plans
(`explain/clickhouse.rs`). `indexes = 1` gives, for each read of a
MergeTree table, every index ClickHouse applied with the parts and
granules before and after it: that is the figure a ClickHouse user
reads a plan for, so the read step says how many granules and parts it
reads of the table's, and each index is a step under it, in the order
they were applied. `actions = 1` adds what the steps do (join kind,
algorithm and clauses, grouping keys and aggregates, sort columns,
limits, filters and `PREWHERE`); the expression bodies it also adds are
left out. The plan has no costs or row estimates, and none is made up:
the read with the most granules is the one marked, and a note under the
tree says what a granule is and that what a query really read is in
`system.query_log`. The `__table1.` prefixes of the new analyzer are
taken off names.

A JSON plan of a shape not known here (an older server, a step without
`Node Type`, JSON cut short), or a server that refuses the settings, is
not an error: the text `EXPLAIN` is run and shown as it was before,
under a line saying why. When that fails too its error is the
statement's own and is what is said. An `EXPLAIN` the user wrote
(`EXPLAIN PIPELINE`, `EXPLAIN SYNTAX`) is sent as it is and shown as
text, instead of being wrapped in another `EXPLAIN`. `:explain analyze`
still says ClickHouse has none, before anything is sent, as on SQLite.

Tested on plans captured from 25.8 (a read by the primary key in a
partitioned table, a join under an aggregation and a sort, an
aggregation, a skip index) and plans of other shapes, and against a
25.8 container: a filtered read keeps 4 of 32 granules, a join, a typed
`EXPLAIN PIPELINE`, an unknown table's error.

### 2026-12-25 — Release 0.3.4 published and checked

`v0.3.4` was tagged on the commit whose CI was green and the release
build passed in every job. Checked afterwards: the installer in fresh
Rocky Linux 8 and Ubuntu 22.04 containers on amd64 and arm64, the macOS
arm64 archive against the checksum in the Homebrew formula, and the
formula's version. The list is in
[release-0.3.4.md](docs/plans/release-0.3.4.md), with what was not
checked (the Windows archive beyond its build).

### 2026-12-25 — DuckDB: `main` is not a system schema

DuckDB marks `main` internal in `duckdb_schemas()` because it cannot be
dropped, and the adapter passed that on as the "system" mark. That mark
is what keeps `pg_catalog` or MySQL's `sys` out of an ER diagram, a
schema diff of a connection, and the catalog's loading ahead, so on a
DuckDB file all three skipped the schema the user's tables are in. The
adapter no longer marks `main`; any other internal schema still is. A
test reads a whole in-memory connection and finds the tables of `main`.

### 2026-12-25 — Release 0.3.4 dated the day it is tagged

The notes' heading said 2026-12-24, the day the ClickHouse dashboard
joined them. The dashboard was then tried by hand and the tag is made on
2026-12-25, so the heading carries that date: a release is dated the day
it is published. The checks before the tag were run again on this state
(the build reports 0.3.4, the notes hold nothing a runner would mask,
the release plan has five archives and 16 artifacts and is not a
prerelease).

### 2026-12-24 — Two rate calculations written for the newer clippy

CI installs the current stable toolchain, and the stable released this
week has clippy flag `bool::then` with a closure that only computes a
value (`unnecessary_lazy_evaluations` now covers it). Two lines of the
dashboard's rate calculation did that, so CI went red on a commit that
did not touch them. They use `then_some` now: the value is a float
division already guarded by `dt > 0.0`, and a float division cannot
panic, so computing it eagerly changes nothing.

### 2026-12-24 — Release 0.3.4 carries the ClickHouse dashboard

0.3.4 was cut on 2026-12-23 but not tagged, and the ClickHouse
dashboard (39.3) was merged after it, under Unreleased. It is taken
into 0.3.4, with the fixes found trying it (row actions on a page
without rows, the Recent page's `type` column) and the test of the
replication pages, and the release is dated the day it is now expected
to be tagged. The dashboard is an adapter's own pages: nothing the
other databases share changed for it but the row actions' fix, which
has its own test. ClickHouse stays experimental (task 39.7 decides
that); the README's dashboard line now names it.

### 2026-12-24 — ClickHouse dashboard: Replication and Queue tested on a node that replicates

Replication and Queue appear only on a server with `Replicated…`
tables, and the test servers had none: their queries ran on empty
system tables, and only a unit test checked that the pages appear. A
container test now has a server that replicates:
`tablecli_testdb::clickhouse_with_keeper()` starts the same 25.8 image
with one more file in `config.d` (copied in before the start): the
embedded ClickHouse Keeper with this server as its only member, the
server's Keeper client pointed at it, a `{replica}` macro and
`default_replica_path`/`default_replica_name`, so `ENGINE =
ReplicatedMergeTree` takes no arguments. No second container, no
ZooKeeper; it starts as fast as the plain one (the test takes two to
three seconds), and creating the table is retried while Keeper comes
up. `TABLECLI_TEST_CLICKHOUSE_KEEPER_URL` uses a server of one's own.
The test (`dashboard_replication_on_a_node_with_keeper`) checks that
both pages are offered, that Replication lists the table with its
replica name, Keeper path, not read-only and no Keeper error, that
Queue's query runs with its columns, and that the Overview's replica
delay and queue figures are read (not `NULL`).

The decision entry "ClickHouse dashboard (39.3)" says it was tried "on
a throwaway server with Keeper, a replicated table", while the
milestone plan said the two pages ran "on empty tables … never on a
server that replicates". The plan now says what is true: one node with
Keeper and one replicated table, yes (in this test); several replicas,
a cluster, ClickHouse Cloud, no. The older entry is left as written.

### 2026-12-24 — ClickHouse Recent: `type` and `user` read as text

The Recent page's `type` column is an `Enum8` in `system.query_log`, and
the type line under a column's name printed all of it (`Enum8('QueryStart'
= 1, 'QueryFinish' = 2, …)`), so the column was much wider than its
values (24 characters at most). It is now read as `toString(type)`, and
`user`, a `LowCardinality(String)`, as `CAST(user AS String)` (`toString`
keeps it LowCardinality). The page's `WHERE` names the table's columns
(`ql.type`), since in ClickHouse an alias is seen in the whole query. The
other pages were looked at on 25.8: the type columns of `system.merges`,
`system.replication_queue` and `system.disks` are already `String`, and
no other column they show is an Enum or LowCardinality. The test that
runs every page on a server now also asks `DESCRIBE` for each rows
page's columns and fails on an Enum or LowCardinality type.

### 2026-12-24 — Row actions: none on a page without rows

A dashboard page with row actions and no row (ClickHouse Queries with
nothing else running, a Postgres or MySQL page whose rows are all
filtered away) still showed its actions in the hint bar ("Kill the
query (m 1)"), `m` opened the menu, and choosing an action only said
"No row selected". The actions now depend on a row being selected, in
the application and so for every adapter's dashboard: without one the
hint bar shows none, and `m` says "No row to act on" without a menu,
read-only or not (the read-only sentence, "No action on this row in
read-only mode", is for a page that has a row). If the row goes with a
reading while the menu is open, the next key closes the menu with the
same sentence. The actions come back with the next reading that has a
row.

### 2026-12-23 — Shift+Tab goes to the previous pane

`Tab` moved focus to the next pane (catalog → editor → results) and
`Shift+Tab` did the same, so one key repeated another and there was no
way back a pane. `Shift+Tab` now goes to the previous pane, as it does
in browsers, forms and other terminal programs, in NORMAL and INSERT
mode and with the modeless keys.

- While typing, `Tab` stays indentation and `Shift+Tab` with a
  selection still dedents. Without a selection it goes to the previous
  pane: the catalog, or the results when the catalog is hidden.
- The cost: from the editor while typing, the results were one
  `Shift+Tab` away; now they are `Esc` then `Tab` (or `3` from NORMAL,
  `Alt+3` and `F4` from anywhere). The INSERT hint says `⇧Tab Prev pane`.
- Pane cycling has action names, `next_pane` (`Tab`) and `prev_pane`
  (`Shift+Tab`), so it can be bound to other keys and shows in the `?`
  menu.
- On the schema diff page `Tab` switches between the list and the
  details; with two sides `Shift+Tab` does the same switch instead of
  leaving the pane.

### 2026-12-23 — ClickHouse dashboard (39.3)

ClickHouse had no dashboard. It now has one, written by the adapter
(`tablecli-clickhouse/src/dashboard.rs`) with the page kinds that exist;
nothing in core or the application changed.

- **A connection of its own** (`DashboardSupport::OwnConnection`). Over
  HTTP the server would run a page next to a long query on the same
  connection, but the application gives a shared connection one
  statement at a time (the page would wait behind the query one opens
  the dashboard to look at), and a ClickHouse connection's cancel kills
  the statement it sent last (a page's timeout would kill the user's
  query). Its own connection is one more HTTP client and a `SELECT 1`;
  the server keeps no session for it.
- **What the user may read is asked once**, when the pages are written:
  `SELECT 1 FROM system.<table> LIMIT 0` for each of the thirteen
  tables read. On 25.8 a user without grants is refused every system
  table (`ACCESS_DENIED`). A refused or missing table makes its page a
  note with the server's message; on the Overview its figures are
  `NULL` and the description names the tables not read. A missing
  `system.query_log` (not configured, or not flushed yet: it is created
  on the first flush) gets a note saying so. Only errors the server
  wrote (`Code: …`) count as refusals; a request that fails otherwise
  fails the dashboard, as on other adapters.
- **Overview** reads `system.metrics` (`Query`, `MemoryTracking`,
  `TCPConnection`, `HTTPConnection`, `Merge`, `PartMutation`,
  `DelayedInserts`), `system.events` as counters (`Query`, `FailedQuery`,
  `SelectedRows`, `SelectedBytes`, `InsertedRows`, `InsertedBytes`),
  `system.asynchronous_metrics` (`MaxPartCountForPartition`, MergeTree
  totals, replica delay and queue) and the limits each is drawn against:
  `max_concurrent_queries`, `max_server_memory_usage` (the machine's
  memory when it is 0) and `max_connections` from
  `system.server_settings`, `parts_to_throw_insert` from
  `system.merge_tree_settings`. Each value is one scalar subquery, so a
  metric an older server lacks is `NULL`, not an error. The running
  count leaves out the dashboard's own query (the metric counts it).
- **Queries** leaves out its own query by `queryID()`, shows progress as
  `read_rows` of `total_rows_approx` where the server knows it, and the
  query's first line beside all of it. Kill is `KILL QUERY WHERE
  query_id = … SYNC`, so the answer says whether it stopped
  (`finished`); it is a row action that writes, so it asks first, says
  so on a production connection and isn't offered read-only.
- **Kill the mutation** fits the row action model (`KILL MUTATION WHERE
  database = … AND table = … AND mutation_id = …`), so it is here, not
  in 39.5.
- **Replication and Queue appear only when the server has
  `Replicated…` tables**, as MySQL's Replication appears only on a
  replica; that is read from `system.tables`, since `system.replicas`
  asks Keeper. For the same reason the replicas page leaves out
  `total_replicas`, `active_replicas`, `log_max_index` and
  `log_pointer`, which ClickHouse documents as the costly columns.
- **Tables and Parts** add up active parts by partition; Parts lists
  the 50 partitions with the most, against the server's default
  `parts_to_delay_insert` and `parts_to_throw_insert` (a table's own
  settings are not read).
- **Recent** is the last hour of `system.query_log`: failures and
  queries of a second or more, initial queries only.
- In ClickHouse an alias is visible in the whole query, so a column
  given an expression under its own name (`… AS query`) shadows the
  column elsewhere: the full query is read as `p.query`, and the
  subquery's columns are named apart from the pages'.

Tried on 25.8, single node, and on a throwaway server with Keeper, a
replicated table and a failing mutation. Not tried: older servers (a
column one lacks fails its page with the server's error), clusters,
ClickHouse Cloud.

### 2026-12-23 — Schema diff: indexes compared and written as defined

Found by hand before the release: a Postgres index made `ON orders
(placed_at DESC)` was listed as `orders_placed (placed_at)`, and the
script created it ascending. Postgres indexes were read as their key
columns only (`pg_get_indexdef` per column), which also lost NULLS
FIRST/LAST, operator classes and collations, the method (`USING gin`),
`INCLUDE` columns, `NULLS NOT DISTINCT` and a partial index's `WHERE`:
a partial unique index would have been recreated as a full one, which
can fail or refuse rows the right side accepts.

- Postgres indexes are now read with their whole definition
  (`pg_get_indexdef(oid)`) in `IndexInfo::spec`, compared with their
  table's schema taken out (as triggers are), so two mirrored schemas
  compare alike and a difference in order, method, predicate, `INCLUDE`
  or operator class is a changed index. The script writes the
  definition as read, the right side's schema named as the left's;
  nothing is rebuilt from parts. The key columns stay as they were, for
  the primary key and the pages.
- The index of a UNIQUE or EXCLUDE constraint is read as the constraint
  (`CONSTRAINT name UNIQUE (…)`, from `pg_get_constraintdef`), and
  written as one: `ALTER TABLE … ADD CONSTRAINT`, `DROP CONSTRAINT`, or
  in a new table's `CREATE TABLE`. Before, it was created as a plain
  unique index, and dropping it with `DROP INDEX` failed (the
  constraint needs it). A constraint on one side and a unique index of
  the same name on the other is a change. The primary key is unchanged
  (compared as its columns, written with `ADD PRIMARY KEY`).
- MySQL had the same fault: an index's prefix lengths, `DESC` parts
  (MySQL 8) and type (`FULLTEXT`, `SPATIAL`, `HASH`) were not read, so
  a `DESC` index was created ascending and an index on a prefix of a
  `TEXT` column could not be created at all. These are now read
  (`SUB_PART`, `COLLATION`, `INDEX_TYPE`) into `spec` when an index has
  any of them, compared, and written. A primary key's prefix lengths
  and order still aren't, as the script's first lines say.
- The structure page and the diff page show the definition (from its
  method on), so a change in order alone shows on both sides.
- Still not read for Postgres: an index's tablespace, and the types,
  functions and operator classes it uses (they must exist on the left
  side). Expression indexes on MySQL are still left to write by hand.

### 2026-12-23 — Release 0.3.4 carries schema diff and the ClickHouse work

The hold of earlier today is lifted: `:diff` and its page are in (33.3
and 33.4), and so are the first two tasks of the ClickHouse milestone
(39.1 and 39.2: errors as the server wrote them, the catalog, the
structure page), finished the same day. The ClickHouse work is taken
in because its raw-JSON error was a fault worth a release by itself; it
touches what all databases share (how a row is identified for editing,
rows received before an error), so the whole workspace's tests were run
with every container before it was merged. The release keeps its
number although it adds features: before 1.0 the third number carries
them here as the second does, and the version was already set.

### 2026-12-23 — Rows received before an error stay

When a statement failed midway, its partial result was dropped and the
pane showed the error alone, while the headless output had printed the
rows before it. ClickHouse writes an error after the rows it has sent
(39.1), so the difference showed there first. A partial result with at
least one row now stays as a page and the error is the next one, as for
a run whose later statement fails; one without rows is dropped as
before, so a statement that fails before its first row looks the same.

### 2026-12-23 — ClickHouse structure: engine, keys, sizes, views and dictionaries (39.2)

- **Where.** The structure page is read per dialect in core
  (`table_info`), so ClickHouse gets its own module,
  `structure/clickhouse.rs`, reading `system.columns` and `system.tables`
  (needed) and `system.parts`, `system.data_skipping_indices`,
  `system.projections`, `system.dictionaries` (each optional: refused,
  or missing on an older server, it is a line under Not read). It
  replaces the `information_schema` reading, which had no default kinds
  and gave every column an empty default.
- **Default kinds without a new field.** `ColumnInfo::default` carries
  the kind before the expression (`MATERIALIZED toDate(ts)`), as the
  column definition writes it, and `ColumnInfo::default_note()` says it
  on the page. A field would have touched every adapter and the schema
  diff; a diff of two kinds still shows as a changed default.
- **The primary key is not a row key.** ClickHouse's primary key is
  sparse and not unique. It is an `IndexInfo` with `primary` and not
  `unique`, so the page and the grid's `PK` marks show it, and
  `TableInfo::row_key()` (used by editing and by comparing results by
  key) is empty for it: an edit is refused with the reason instead of an
  `UPDATE … WHERE key = …` that could change many rows. MongoDB's `_id_`
  index is now `unique` (it is; `listIndexes` doesn't say so), so its
  key still identifies a document.
- **Indexes carry text.** `IndexInfo::spec` was MongoDB's JSON only; a
  ClickHouse skip index's type and granularity are text in it, and the
  page shows a spec and size beside any index. A table with columns is
  no longer mistaken for a collection because it has a spec or an
  unread line.
- **Properties.** The page's facts are under "Properties", except a data
  file's, which stay under "File". A dictionary not loaded yet has an
  empty source, layout and lifetime in `system.dictionaries`: they are
  taken from its definition, the source by its kind only (its settings
  may hold a password).
- **The diagram hint** is shown where tables can have foreign keys,
  `Dialect::has_foreign_keys()` (not ClickHouse, not MongoDB), and
  `referencing` returns nothing on ClickHouse without asking.

### 2026-12-23 — ClickHouse: errors as the server wrote them; the catalog (39.1)

- **Errors.** ClickHouse 25.x writes an error in the output format by
  default (`http_write_exception_in_output_format=1`): the names and
  types lines of `JSONCompactEachRowWithNamesAndTypes`, both `[]`, then
  `["Code: …"]`. That whole body was taken as the message. The adapter
  now asks for errors as text (`=0`): before the result started the body
  is the message, and after rows were sent it follows a line
  `__exception__` (with a tag that also closes it from 25.11), which no
  row of the format can be. The old guess that a row of one string
  starting `Code: … DB::Exception` was an error is gone: such a row is
  data. A body in the output format (a proxy that drops the setting) is
  still read for its message. An error after rows flushes the rows
  received first, then fails the statement, as other adapters do.
- **The connection's database first and opened.** Nothing in the
  catalog let an adapter say which entry is the current one (DuckDB only
  sorts its current database first), so `CatalogEntry` gets `open`: the
  catalog opens such an entry when its parent first loads, once per
  connection, so a refresh keeps what the user closed. It is general: a
  MySQL or SQL Server URL's database could use it next. The plugin
  protocol carries it as an optional `"open"`.
- **Hidden tables and dictionaries.** A materialized view without `TO`
  keeps its rows in `.inner_id.<uuid>` (`.inner.<name>` in an Ordinary
  database); it is reached through the view, so it is not listed. A
  dictionary is not a table (no inserts, a source and a lifetime), and
  no kind fitted (`ForeignTable` says SQL/MED), so core gets
  `ObjectKind::Dictionary` (`dict`): a relation, so it previews with
  `SELECT *`, completes after `FROM` and drops with `DROP DICTIONARY`.

### 2026-12-23 — Plan: ClickHouse, past experimental (milestone 39)

The ClickHouse adapter was tried by hand on a table of three million
rows with every kind of column, and its plan,
[milestone-39.md](docs/plans/milestone-39.md), is what that showed. The
data path holds: every type is shown correctly, a large table opens and
counts in milliseconds, cancel stops the query on the server. What a
ClickHouse user looks at every day is missing: the structure page names
columns and nothing else (no engine, keys, parts or sizes), there is no
dashboard, the plan is plain text, and a server error is printed as raw
JSON. It is put ahead of MongoDB writing because tablecli is not to be
shown to ClickHouse users as it is.
### 2026-12-23 — Schema diff: `:diff` and its page (33.3, 33.4)

`:diff [left] right` compares two schemas table by table on a page of
its own, and `s` there puts the script that turns the left side into the
right one in a new editor tab. Nothing is run; both sides are only read.

- **Syntax.** A side is `schema` (of this connection) or
  `connection:schema`; a name with spaces, a colon or a quote is written
  in double quotes, `""` for a quote inside (`"my db":public`). With one
  side, it is the right one and the left is the schema in view: the
  schema (or database) the catalog's selection is in, else the
  connection's only one. "This connection" is the selection's, else the
  active one. A connection is named by its catalog label, saved or open
  in this run, exactly or ignoring case when only one matches.
- **`:diff` was an undocumented alias of `:compare`**; it is now the
  schema diff, and `:compare` is unchanged.
- **Another connection** already open is read on its open connection
  and left open (a DuckDB file stays unlocked, a typed password is
  reused); otherwise it is opened with the read-only option for the
  reading and closed after, whatever happened. An untrusted project's
  connection is refused. A connection whose password is typed when
  opened is refused with a line saying to open it once in the catalog or
  save the password: a prompt inside the flow would connect the catalog's
  session as a side effect, which is left for later.
- **Tables a side can't read** are left out on both sides (else they
  would look added or removed) and named at the top of the page.
- **Reading** is off the UI thread with "n of m tables" in the status
  bar; Esc (before any pane takes it) or the cancel action stops it, the
  connecting too. One diff reads at a time.
- **The page** (`View::SchemaDiff`, scope "Schema diff"): tables marked
  `+ - ~` with counts, alike ones (`=`) behind `u`; the selected table's
  differences grouped, left definition above right; `Tab` between list
  and details, `/` an in-page filter (the app has no shared one), a
  plain "alike" page when nothing differs. Colours are the theme's
  success, error and accent. Names from the database go through
  `ui::printable`. The tab's editor says how to read it again, since the
  page isn't saved with the tab.
- **The script** is for the left side's connection and dialect; between
  two dialects, or for one without scripts, a one-line message instead.
- No completion of the arguments (the palette completes command names
  only). Known gaps are listed in the plan's "Left for later".

### 2026-12-23 — Schema diff: DuckDB's `main`, and the left side's database in the script

DuckDB marks its default schema `main` internal, so the catalog shows it
as a system schema: a database standing for its only user schema now
counts `main` as one, and a schema named by the user is found even when
it is a system one. A DuckDB side in an attached database (`other.main`)
gets a script whose names carry the database (`"other"."main"."t"`,
`script_in`): with the schema alone they named the current database's
tables.

### 2026-12-23 — Schema diff: reading a side (33.3)

`schema_diff::find_schema`, `only_schema` and `read_snapshot` in core
read one side of a comparison from any `Connection`: where a schema
named by the user is in the catalog, then its tables (as the ER diagram
lists them) and `table_info` for each. The page (33.4) runs them off the
UI thread.

- A "schema" is the catalog level that holds tables: a Postgres schema,
  a MySQL database, a SQLite database (`main` or an attached one), a
  DuckDB schema. A name is matched exactly, else ignoring case when only
  one matches. Where databases hold schemas (DuckDB, SQL Server) a side
  may be `database.schema`, or a bare schema name found one level down
  when only one database has it; a database with one schema stands for
  it. An unknown or ambiguous name is an error listing what there is.
- A table whose structure can't be read is listed with its error, and
  the rest are read: one table without privileges doesn't lose the
  comparison. Progress is reported before each table; a flag looked at
  between tables cancels the read.
- Tests on a fake catalog, on SQLite (`main` against an attached
  database) and on the Postgres test container (two schemas).

### 2026-12-23 — Release 0.3.4 waits for schema diff in the app

The version is set and its checks passed, and the tag is not made yet:
the release is to carry `:diff` and its page (33.3 and 33.4), so that
schema diff is something a user can run when it is announced. The notes
are under Unreleased again until then; whether the number stays 0.3.4
is decided when it is cut.

### 2026-12-23 — Version 0.3.4: saved connections listed, Rex, channel binding

- **What:** version 0.3.4. `--connections`, the Rex files in
  `contrib/rex`, and Postgres URLs whose `channel_binding` is honoured.
  Its plan and checks are in `docs/plans/release-0.3.4.md`.
- **Why now:** the Rex files need `--connections` from a released
  tablecli to be of use to anyone, and the URL a hosted Postgres hands
  out asked for channel binding that was not enforced. The first schema
  diff commits are in the source and reach nothing a user can run.

### 2026-12-23 — Schema diff plan: SQL files as a side, Postgres in depth, a crate later

Three additions to [milestone-33.md](docs/plans/milestone-33.md).

- **SQL files as a side (33.6).** A schema kept as SQL files is applied
  to a throwaway database (in memory for SQLite and DuckDB, a container
  for Postgres and MySQL) and compared with the live one, with a
  headless form for CI. The diff takes two snapshots and does not care
  where they come from, so this is one more source, not a second tool.
- **Postgres in depth (33.7).** Views, functions, enums, sequences,
  policies and grants: what a project kept as SQL files needs before
  this diff can stand in for migra, which is deprecated.
- **No library to build on.** Existing schema diff tools are Go (Atlas,
  sqldef, pg-schema-diff) or Python (migra); the Rust crates diff their
  own schema model read by their own drivers, where tablecli already
  reads structure for every adapter. So the diff is written here, and
  moved to a crate of its own once its shape has settled. `similar` is
  used for the text diff of two definitions.

### 2026-12-23 — Schema diff: the script, checked on Postgres and MySQL

The script is now run end to end against real servers, as it already was
on SQLite and DuckDB. Each test sets up two schemas (Postgres) or two
databases (MySQL) that differ in every way the script handles, reads
both with `table_info`, and runs the script's statements on the left
side. What still differs is then exactly the commented-out steps, and
the rows survive. Running the commented steps too leaves nothing that
differs, except, on MySQL, a trigger whose definition MySQL's catalog
doesn't give (a `Cannot` step). The tests passed on Postgres 15, 17 and
19, on MySQL 8.4, and on MariaDB 10.11 and 11. Two corrections came out
of this:

- Postgres prints a trigger's definition with its schema
  (`ON staging.users … EXECUTE FUNCTION staging.touch()`) when the schema
  isn't on the search path. Taken as read, the script would have created
  the trigger on the right side, and the diff would never have matched
  two identical schemas. Now the diff compares a trigger's definition
  without its own schema's name, and the script writes the left schema in
  its place. Other schemas a definition names are kept. This is a
  decision: two schemas that mirror each other call their own functions,
  and that is what this assumes.
- MariaDB reads a nullable column without a default as `DEFAULT NULL`.
  The diff now treats `DEFAULT NULL` as no default, so `NOT NULL` alone
  isn't also reported as a default change.

### 2026-12-23 — Postgres: channel_binding is honoured, ignored URL options are named

Hosted Postgres services hand out URLs ending
`?sslmode=require&channel_binding=require`. `parse_target` read host,
port, database, user, password and `sslmode` and silently dropped the
rest, so a user asking for channel binding got a login that could be
relayed by a machine in the middle with another certificate, and wasn't
told. `channel_binding` is now an option of its own (URL and connection
form, saved in a profile), passed to tokio-postgres, whose rustls
connector supplies the `tls-server-end-point` binding (from the server
certificate's signature hash: SHA-256/384/512; a certificate signed with
Ed25519 has none, so `require` fails against it, as with libpq).
`require` with `sslmode=disable` is a configuration error up front, as
in libpq, and a server that doesn't use SCRAM-SHA-256-PLUS fails the
login with the driver's message plus what `require` needs. Checked by
hand against a TLS-enabled Postgres 17 container: `require` connects
over SCRAM, and fails once the server asks for a plain password.

Other options are not guessed at: libpq has dozens, and acting on some
silently is how this went wrong. Each one tablecli doesn't read is named
once, by key only (a value, `options=` or a misplaced password, can be
secret), when the connection opens. The mechanism is general:
`ParsedTarget::notes`, filled with `ServerUrl::ignored_params_note`,
shown as startup messages in the interface and on standard error in a
headless run, and carried by the plugin protocol's `parse_target` reply
(`"notes"`, optional). Only Postgres fills it for now; other adapters can
adopt it one at a time.
### 2026-12-23 — Schema diff: the script, in core (33.2)

`schema_diff::script` writes, from a diff and the left side's dialect,
the statements that turn the left side into the right one, as steps
(`Run`, `Commented` with a line saying why, `Cannot` with what to do
instead) that render to one text for the editor. Postgres, MySQL, SQLite
and DuckDB get scripts; every other dialect gets `NoScript`, which says
so, never an empty script. Choices the plan left open:

- The order: keys, triggers, checks and indexes that go are dropped
  first; new tables are created; columns are added and changed; indexes,
  checks and comments follow; keys are added once every table exists;
  triggers last; dropped tables at the end, those pointing at others
  first. SQLite and DuckDB can't add a key to a table later, so there a
  new table carries its keys and the tables they point to are created
  first.
- "Never drops anything" is read as never drops data: a table or column
  dropped, a type changed and a column made `NOT NULL` are commented out.
  An index, key, check or trigger the right side lacks is dropped, since
  no rows go with it and the right side doesn't have it.
- Nothing is written that does more than was read. MySQL changes a column
  only by restating it (`MODIFY COLUMN`), which would drop what tablecli
  doesn't read (`AUTO_INCREMENT`, `ON UPDATE`, a character set), so those
  steps are commented out too; a default alone changes with `ALTER COLUMN
  … SET DEFAULT`. A trigger read only as when it fires (MySQL: `BEFORE
  INSERT`), an index on an expression (MySQL, SQLite), a DuckDB index
  (read as one text) and SQLite's own indexes of `UNIQUE` constraints are
  comments to act on by hand; a changed one of these isn't dropped either.
- MySQL reads a default as its value (`abc` for `DEFAULT 'abc'`): a
  number, a quoted text, `NULL` and `CURRENT_TIMESTAMP` are written as
  they are, anything else as a string. Other dialects' defaults are SQL as
  read.
- Tables are named in the left side's schema. The script's first lines
  say, per dialect, what isn't read and so isn't written (Postgres:
  identity columns, sequences, index methods).
- No `CREATE TABLE` is rebuilt from `TableInfo` elsewhere (the Postgres
  and SQL Server adapters build theirs from catalog queries), so this one
  is new. The end-to-end checks run in the SQLite and DuckDB adapters'
  tests, which have a database; core has no driver, not even for tests.

### 2026-12-23 — Schema diff: the diff, in core (33.1)

`tablecli_core::schema_diff` compares two snapshots (a schema's name and
its tables, each a `TableInfo`) and lists the tables added, removed and
changed; a changed table lists its columns, primary key, indexes,
foreign keys, checks, triggers and column comments, each added, removed
or changed with both definitions kept, for the page to show side by side
and the script to be written from. Nothing reaches a user yet (that is
33.4). Choices the plan left open:

- Names match exactly: `Users` and `users` are two tables. Folding case
  would pair what a case-sensitive database keeps apart, and two
  databases of one kind spell their names alike.
- Foreign keys match first by what they say (columns, and the schema,
  table and columns they point to), then by name. SQLite names its keys
  by position (`0`, `1`), so a name alone would pair unrelated keys; a key
  that only changed its name is not reported.
- The primary key is one table-level change (its columns in key order);
  its index is not compared again as an index, since its name is the
  database's choice (`users_pkey`, `PRIMARY`, SQLite's autoindex).
- Left out as saying nothing about the schema: index size and uses, the
  sample, `unread`, and `properties` (a data file's format, rows and
  location). Kept: an index's `spec` (MongoDB's index definition) and
  SQLite's `rowid` (`WITHOUT ROWID` is part of the table's definition).
  `collection_options` is not compared yet: MongoDB is left for later.
- Every list is sorted by name (keys without one by what they say), and
  the tables alike on both sides are listed too, for a count.

### 2026-12-23 — Plans: schema diff (milestone 33) and release 0.3.4

Schema diff gets its plan, [milestone-33.md](docs/plans/milestone-33.md),
and is started beside the MongoDB work, not after it: its first two
tasks (the diff and the script) are in core and touch nothing MongoDB
writing will. Two choices in the plan: a renamed column is shown as a
removal and an addition, because a guessed rename in a generated script
loses data; and a step that loses data is written as a comment, so the
script as given never drops anything.

Release 0.3.4 ([release-0.3.4.md](docs/plans/release-0.3.4.md)) carries
`--connections`, the Rex files and one fix it waits for: Postgres URLs
with `channel_binding`, which hosted services hand out and tablecli
dropped without a word.

### 2026-12-22 — Rex: a palette action and a connections pane, in contrib

- **What:** `contrib/rex/tablecli.lua` and `contrib/rex/tablecli_block.lua`,
  loaded from a Rex config with one `dofile`. The first adds two actions:
  "tablecli: Open Database…", a picker of the saved connections that also
  takes a typed file or URL and opens the choice in a new tab, and
  "tablecli: Connections Pane", which shows or hides a pane beside the
  focused block. The second is that pane, a block Rex draws itself: the
  saved connections with adapter and environment, keys and mouse to move
  and open, a prompt for a file or URL, and two methods (`refresh`,
  `open`) other tools can call. Documented in `docs/usage.md`.
- **Why:** a multiplexer is where a database browser gets opened from,
  and Rex's Lua blocks make a native pane a couple of hundred lines. It
  builds on what is already there: `--connections` gives the list, and
  the status reports of milestone 37 already tell Rex what each tablecli
  tab is doing.
- **Why in `contrib`, outside the build:** the pane uses Rex Server 1.1's
  Lua block API, which Rex calls experimental and has not documented
  yet; it was written from a published example and checked by running
  it. Nothing in tablecli depends on these files, no release carries
  them, and a change in Rex breaks only them.
- **Only names leave tablecli:** both files run `tablecli --connections
  --format json` and pass the chosen name back as tablecli's argument.
  They never read `connections.toml`, so hosts, users and
  `password_command` stay out of Rex, and a typed URL goes to tablecli
  as an argument without being stored.
- **Rex's PATH:** the server's own `PATH` can lack Homebrew or Nix. The
  pane runs tablecli with the login shell's `PATH`; the palette action
  tries Rex's own first and then a command in the session.
- **Checked:** on a Rex server of its own (1.1.0-preview.2, separate
  socket, state and config) with a build of this commit and a scratch
  config of three saved connections, reading the pane's screen as text:
  the list, moving, Enter opening a SQLite connection in a new tab
  (tablecli's interface came up connected), a name with an accent and
  quotes, the typed prompt, the `open` method with a path holding a
  space, the pane shown and hidden by its action, panes of 24x5 and
  60x3, and the three states without a list (program missing, a tablecli
  without `--connections`, no saved connections). **Not checked:** the
  pane in the Rex app's window (colours, the mouse), the picker of the
  palette action (it needs the app; its list and its opening of a tab
  were run through `rex do`), and Rex Server 1.0.

### 2026-12-22 — --connections lists the saved connections

- **What:** `tablecli --connections` prints the connections of the user's
  `connections.toml`, in the file's order, one per line, and ends. Each
  has three fields: `name`, `adapter` and `environment` (empty, or `null`
  in JSON, when none is set). Aligned columns without a header by
  default; `--format csv` and `tsv` add a header line, `json` is one array
  of objects and `jsonl` one object per line, all written by the
  exporter that `-e`/`-f` use, so quoting and escaping are the same. A
  file that doesn't parse is an error on stderr with exit code 1, as at
  startup; no file is an empty list. It can't be combined with a target,
  `-e`, `-f` or `--demo`. Project connections are not listed.
- **Why:** a saved connection could be opened by name, but nothing listed
  the names, so shells, fzf pickers, completion scripts and multiplexers
  had to parse the TOML themselves. Only three fields, because the other
  options say where a connection goes and as whom (a host, a user, a
  file's path, a `password_command`), and a list made to be piped into
  other programs, logs and screen shares has no reason to carry them; the
  keychain is never asked. It runs before logging starts and plugins are
  probed, like `--paths`: a completion script calls it on every Tab, so it
  must be instant, and it then creates no log, state folder or anything
  else. Project connections are left out for now: listing them needs the
  trust check, which opens `state.db`, and a name an untrusted project
  defines can't be opened, so listing it would offer what fails.

### 2026-12-15 — 0.3.3 is published

- **What:** the `v0.3.3` tag built and published the five archives, both
  installers and the Homebrew formula. Checked afterwards: the installer
  in fresh Rocky Linux 8 and Ubuntu 22.04 containers on both
  architectures, the formula's checksums, and the fix itself with the
  published Apple silicon binary through a PgBouncer in transaction mode
  with prepared statements (`docs/plans/release-0.3.3.md`, step 4).
- **Why:** recorded so the state of the release is in the repository:
  what was run after publishing, and what was not (a Neon database
  itself, the Windows and Intel macOS archives).

### 2026-12-15 — Version 0.3.3: the PgBouncer fix, released by itself

- **What:** version 0.3.3, holding the fix for statements read through
  PgBouncer in transaction mode with prepared statements. Its plan and
  checks are in `docs/plans/release-0.3.3.md`.
- **Why:** a patch for one fix because of whom it stops. Hosted Postgres
  hands out a pooled connection string first (Neon's is such a PgBouncer),
  and with it 0.3.2 showed the first table and failed on the next: to
  someone trying tablecli on that database, it does not work. Waiting for
  the next feature release would leave that as the first impression.

### 2026-12-15 — Every prepared FETCH has a text of its own

- **What:** the Postgres adapter's cursor path (a row-limited `SELECT`, as
  when a table is opened) prepares `FETCH FORWARD 1000 FROM tablecli_cursor`
  with a comment that is new every time: a random token per connection and
  a counter (`/* tablecli <token>-<n> */`). Both prepares of a statement
  (the first, and the one after the cursor is declared again with columns
  cast to text) get their own. `tablecli-testdb` gains `pgbouncer()`:
  PgBouncer in transaction mode with `max_prepared_statements`, in front of
  a Postgres container of its own (or `TABLECLI_TEST_PGBOUNCER_URL`), and a
  test runs statements of different shapes one after another through it.
- **Why:** a prepared `FETCH` is a utility statement whose result columns
  Postgres fixes when it parses it, from the cursor declared then. Straight
  to Postgres each prepare is a new statement, parsed afresh. PgBouncer
  with protocol-level prepared statements shares a server's prepared
  statements by their text, across clients: the same `FETCH` text was not
  parsed again and described the cursor of an earlier statement (another
  client's, even), so the rows did not match the columns: an error when
  their number differed, wrong values when only the types did. A random
  token keeps two tablecli clients behind one pooler apart. A comment
  rather than a cursor name of its own because, from Postgres 16,
  `pg_stat_statements` identifies utility statements by their parse tree,
  which a comment does not change: the `FETCH`es stay one entry instead of
  possibly one per statement run. The other statements the adapter
  prepares have one shape per text (catalog and dashboard queries) or are
  the user's own text, which Postgres revalidates: if a table's columns
  change between two runs of the same text through such a pooler, the
  second fails with "cached plan must not change result type" rather than
  showing wrong rows, and is left as it is.

### 2026-12-14 — A website, linked from the README

- **What:** the README's row of links starts with the website,
  <https://tablecli.github.io>: one page with the pitch, the install
  commands, the databases and a recording of each thing tablecli does. It
  lives in its own repository, `tablecli/tablecli.github.io`, served by
  GitHub Pages.
- **Why:** a page of its own is easier to share and to take in at a glance
  than a repository. A separate repository gives it the organization's root
  address and keeps its commits and recordings out of this history. It is
  plain HTML and CSS with no build step and asks nothing of any other site.

### 2026-12-14 — Recording scripts for editing, files and MongoDB

- **What:** three tapes in `docs/demo/`: `edit.tape` (a foreign key followed,
  cells edited, the statements reviewed and applied), `files.tape` (a folder
  of CSV, Parquet and JSON Lines files, a join across two formats, a chart)
  and `mongodb.tape` (a collection, a nested document, a `find` with its
  plan, an aggregate as a chart), with `make-demo-files.sh` and
  `make-demo-mongo.sh` for their data.
- **Why:** the website shows one recording per thing tablecli does, and
  these three had none. Like `erd.tape`, their GIFs are not committed: the
  README has four already, and each costs megabytes of history. The files
  demo lives at a fixed `/tmp/tablecli-demo` because the statements show
  the folder's path, and a temporary directory's is long and says nothing.

### 2026-12-14 — The README's recordings are made again with 0.3.2

- **What:** `demo.gif`, `dashboard.gif`, `chart.gif` and `explain.gif` are
  recorded again from their tapes with the 0.3.2 release.
- **Why:** they showed 0.1.0-rc.3: no Dashboard and Diagram rows in the
  catalog, no Dashboard button, no Grid and Chart labels on the results.
  The demo folder's own rule is to record again when the UI changes
  visibly.

### 2026-12-14 — The tour recording's script follows the catalog again, and a script for the diagram

- **What:** `docs/demo/demo.tape` goes down three rows to reach `main`, not
  one; a new `docs/demo/erd.tape` records the ER diagram (draw, find a table,
  around it, keys only, open its rows).
- **Why:** the catalog gained a Dashboard and a Diagram row under each
  connection, so the tour's script opened the dashboard where it meant to
  expand the schema: found re-recording with 0.3.2 for the website. The
  diagram had no recording of its own. The GIFs in the README are not
  re-recorded in this commit.

### 2026-12-14 — Release 0.3.2 is out

Published from the `v0.3.2` tag: five archives, both installers and the
Homebrew formula, whose checksums are the published ones. Checked on
what was published: the shell installer in fresh containers of Rocky
Linux 8 and Ubuntu 22.04 on x86_64 and arm64, and the archive for Apple
silicon with the Colemak-DH settings of `docs/usage.md` (it moves with
them, and settings with mistakes in them are listed at start). The
Windows archive and the macOS one for Intel were built and not run. See
[release-0.3.2.md](docs/plans/release-0.3.2.md).

### 2026-12-13 — Version 0.3.2

A patch for the movement keys of `[keys]` and the message that lists
what went wrong while starting, so that the person who asked can use
them ([release-0.3.2.md](docs/plans/release-0.3.2.md)). Nothing in the
build or the packaging changed since 0.3.1, so the archives are not
tried in a pull request first; the plan the release run makes is read
before the tag instead, which is what the trial for 0.3.0 could not
show.

### 2026-12-13 — What went wrong while starting is shown until acknowledged

Found while trying the movement keys: a key bound twice was reported, and
nobody could have read it. The problems found while starting (the
settings file, `[keys]`, a theme, the log, the saved connections) went to
the status line one after the other, which holds one message, so only
the last was there, and "Connected to …" replaced it as soon as the
database given on the command line answered: with a file, before the
first frame. A setting with a typo did nothing and said nothing, which
is how "configuring keys doesn't work" looks. They are now listed
together in a message that stays until Enter or Esc, on top of the
connections list or the password prompt when one is open. The status
line was the wrong place for something that must be read; a message that
asks for a key is a cost only for someone whose settings have a mistake
in them.

### 2026-12-13 — Movement keys in `[keys]`, translated where keys arrive

Someone on the Colemak-DH layout bound `start_typing = "j"` and found
that `j` still moved in the catalog and the results: an action's key acts
in its pane only, and moving was not an action at all, so `h j k l`
could not be moved. `move_left`, `move_down`, `move_up` and `move_right`
now give them other keys. A key bound to one becomes the built-in key
where key events enter the app, decided once by what keys mean there:
commands (a pane in NORMAL mode, a list), the typing editor (a chord
becomes the arrow, a letter stays text), or literal (text boxes,
questions, letter choices: nothing changes, so `n` still answers no).
Every overlay decides in one `match` without a catch-all. A translated
key skips the user's action keys (`move_down = "n"` with `start_typing =
"j"` works), and a key bound to both is reported at startup, the action
keeping it in its pane. The `?` menu lists the movements with their keys,
and the hint bar shows the user's own key for an action (`Type (j)`, not
`Type (i)`). No Colemak-DH preset: `docs/usage.md` has the settings as an
example. Translating rather than turning every movement into an action:
see [ADR 0028](docs/decisions/0028-movement-keys-are-translated.md).
What it leaves (the commands without an action name, the views' actions,
a preset) is in the backlog of [the plans](docs/plans/README.md).

### 2026-12-09 — Release 0.3.1 is out

Published from the `v0.3.1` tag: five archives, each with `tablecli`,
`tablecli-duckdb` and `tablecli-mongodb`, both installers and the
Homebrew formula, whose checksums are the published ones. Checked on
what was published, not on a local build: the shell installer in fresh
containers of Rocky Linux 8, Debian 11 and Ubuntu 22.04 on x86_64 and
arm64, with a statement against SQLite, DuckDB and MongoDB each; and
the MongoDB section of `docs/usage.md` followed from its first command
with the archive for Apple silicon, which closes milestone 34. The
`v0.3.0` page stays, as a prerelease without files that points at
0.3.1. The Windows archive and the macOS one for Intel were built and
not run. See [release-0.3.0.md](docs/plans/release-0.3.0.md).

### 2026-12-09 — Version 0.3.1 in place of 0.3.0

The `v0.3.0` tag stays where it is, a version that was never built, and
its page says so and points here; the release is made again as 0.3.1
from `main`, with the release notes reworded and CI's new check on them.
Moving the tag was the other way: it would have kept the number, at the
price of changing a public tag and deleting a public page, which this
project doesn't do. Before the tag, the plan the release run will make
(`dist host --steps=create --tag=v0.3.1`, as far as it runs locally) is
read for anything a runner would mask.

### 2026-12-09 — The v0.3.0 tag built nothing: release notes must not look like a secret

The release run for `v0.3.0` planned five targets and then skipped every
build: GitHub drops a job's output when it "may contain secret" (`Skip
output 'val' since it may contain secret`), and the plan's output holds
the release notes, in which the fix about passwords gave a URL with a
user and a password as its example. With that output empty the build
jobs' condition is false, while the job that makes the release page
runs regardless: a `v0.3.0` page with no archive and no installer, which
for some minutes was the latest release, so the README's installer
command answered 404. The Homebrew formula was not touched (its job was
skipped too). The page was marked a prerelease at once, which made
0.2.2 the latest release again.

The trial build did not catch it: a pull request has no tag, so its
plan carries the unreleased notes, not the version's.

Changed: the note no longer spells such a URL, and CI's first steps now
refuse a release summary (everything above this log) that holds one, so
the next one fails on `main` before a tag exists.

### 2026-12-09 — Version 0.3.0, after a trial build of its archives

The archives were built once before the version was set, in a draft pull
request with `pr-run-mode = "upload"` (closed, not merged): all five
targets and both installers, nothing published. Each archive holds
`tablecli`, `tablecli-duckdb` and `tablecli-mongodb` (4.5 to 5.8 MB);
the Linux ones ask for glibc 2.28 at most and ran a MongoDB `find` and
`aggregate` through the plugin in Rocky Linux 8 and Debian 11
containers on x86_64 and arm64, as the Apple silicon archive did from a
scratch directory; the installers and the formula install the third
executable. A 0.2.2 `tablecli-duckdb` beside the new `tablecli`, and the
new plugin beside a 0.2.2 `tablecli`, open a DuckDB file as before. The
release notes say what the unreleased summary had wrong: this version
does not refuse everything that writes to MongoDB (a server command and
an `aggregate` ending in `$out` are sent, behind the guards), and they
add the status reports of milestone 37, which the summary had left out.
See [release-0.3.0.md](docs/plans/release-0.3.0.md).

### 2026-12-09 — Plan release 0.3.0, with a trial build of the archives first

MongoDB reading (milestone 34) and status reports to the terminal
(milestone 37) are merged and unreleased
([release-0.3.0.md](docs/plans/release-0.3.0.md)). Every archive gains a
third executable, `tablecli-mongodb`, which no release build has made
yet: the MongoDB driver for five targets, cross-compiled for Apple
silicon and inside the `manylinux_2_28` containers for Linux. `dist
plan` lists it, which is not a build, so it is tried the way the glibc
change was for 0.2.2: a draft pull request with `pr-run-mode =
"upload"`, which builds everything and publishes nothing, checked from
its archives before the version is set.

### 2026-12-09 — Plan milestone 35: MongoDB, writing

Reading MongoDB is done (milestone 34); writing is next, in six tasks
([milestone-35.md](docs/plans/milestone-35.md)): the methods that write
from the editor, a cell edited in the grid, a document added, removed or
rewritten whole, indexes and collections, import, documentation. Three
decisions are named there to be taken with the work, each with a real
trade-off: whether a review's changes go in a transaction (a standalone
server has none), whether an update names only the `_id` or also what
was in the field (so a change made elsewhere isn't overwritten), and
what typing into a cell means for a value's type, null and an absent
field.

### 2026-12-09 — A URL's password isn't printed back when its adapter is missing

`tablecli mongodb://me:secret@host/db` without the `tablecli-mongodb`
plugin beside it answered "`mongodb://me:secret@host/db` needs the
`mongodb` adapter …": the target as typed, password included, in a
message people paste into bug reports. The same for a target tablecli
doesn't know how to open. Both now print the URL with `user:…@`. The
message is older than MongoDB (a DuckDB URL has no password to show);
with a server database shipped as a plugin it became easy to meet.

### 2026-12-09 — An empty MongoDB reply says "No rows."; the documentation says what can still write

Two things found trying MongoDB from the documentation.

A statement that ran and answered with no documents (a `find` nothing
matches, an `aggregate` ending in `$out`) left the results pane saying
"Run a query to see results here", as if nothing had run: a result of no
documents has no fields, so no columns to draw. The pane now says "No
rows." (as a browsed collection without documents does), tested through
the app.

`docs/usage.md` said that this version "only reads: nothing that writes
is run". That was more than is true: the methods that write are refused
and the grid edits nothing, but a server command
(`db.runCommand({insert: …})`) and an `aggregate` ending in `$out` or
`$merge` are sent, behind the guards a SQL statement has (refused in
read-only mode, confirmed on a production connection), as
[ADR 0022](docs/decisions/0022-mongodb-reads-and-writes.md) decided. The
document now says exactly that, and that `--read-only` is the way to be
sure nothing is written.

### 2026-12-09 — Milestone 34 done: MongoDB, reading

Task 34.7 and with it milestone 34 are done (`docs/plans/milestone-34.md`
says what was done, what trying it showed and what stays open). The
plans' index lists milestone 34 and puts writing (35) and the dashboard
with maintenance (36) next. Open: trying the published build from the
documentation, which waits for the release.

### 2026-12-09 — MongoDB in the documentation

`docs/usage.md` has a MongoDB section a first-time reader can follow
from nothing: a throwaway server and sample documents (with Docker and
`mongosh`, as tablecli doesn't write), connecting (the URL forms, why a
user created in `admin` needs `?authSource=admin`, TLS, saved
connections and the keychain, the SSH tunnel), the catalog, a collection
opened (absent against null, the JSON tree, columns arriving late),
each form of the `/` bar with the statement it runs and how values are
typed, sort and count, the statements the editor reads and what is
refused and why, completion, export and the `mongoimport` round trip,
structure, plans (with the line above the tree), read-only and what
isn't there yet. Every example was run against MongoDB 8 through the
plugin, and its output is as it was shown; following the section from
the top also found two defects, fixed in their own change. The
`[Unreleased]` summary says what MongoDB support is, the command line
list and the read-only table name it, and the README says it in its
database table and under the DuckDB paragraph.

### 2026-12-09 — Two things found trying MongoDB from the documentation

Following the new MongoDB section of `docs/usage.md` from nothing showed
two things. The editor's placeholder said "Write SQL here" while a
MongoDB connection given on the command line asked for its password or
was still connecting, as only a connected session was asked for its
dialect; it now names the statements of the only connection there is
too. And the refusal of a method that writes ended in a hint about
`db.runCommand` that the status bar cut off at common widths; it is now
"Not run: this version of tablecli reads MongoDB only, and `deleteMany`
writes".

### 2026-12-09 — MongoDB in the default build and the release archives

With milestone 34 finished, the `tablecli-mongodb` plugin is built by
default (`mongodb-plugin` joins `default`) and ships in every release
archive, the installers, the Homebrew formula and Nix, next to
`tablecli-duckdb` (`[package.metadata.dist] binaries`; `dist plan` lists
it in each of the five archives). A plugin rather than built in, as ADR
0021 decided: the driver would add 2.7 MB to `tablecli`; the plugin
itself is 4.7 MB (release build, macOS arm64). `tablecli` alone is
unchanged, and deleting the plugin leaves everything but MongoDB working:
a MongoDB URL then says the plugin is missing and where it goes, as for
DuckDB, and a saved MongoDB connection, which said "needs the `mongodb`
adapter, which this build does not include", now says the same (the
build does include it; the plugin isn't beside it). `--features mongodb`
still builds the adapter in instead. The app's MongoDB tests run in the
default build (with the adapter used in the process, as DuckDB's tests
do), so CI's workspace test runs them and the plugin's tests with the
adapter's on MongoDB 6.0, 7.0 and an 8.0 replica set; the two steps that
ran them with extra features are gone, a clippy step checks the built-in
feature, and the Windows job builds and tests the plugin too.
`cargo deny check` passes with the driver's dependencies.

### 2026-12-09 — A MongoDB method that writes is refused at once

On a connection marked production, `db.orders.insertOne({…})` was
confirmed by the production dialog and then refused by the adapter,
which reads only: a question whose yes led nowhere. Such a method is
now refused before anything else, on every MongoDB connection, in the
TUI and with `-e`/`-f`: "Not run: this version of tablecli reads MongoDB
only, and `insertOne` writes" (short, as it is said in the status bar).
Core's `unsupported(statement, dialect)` says what this
version doesn't run at all, whatever the connection's settings; the
application asks it before the production confirmation and the
read-only check. It answers `None` for every SQL statement and for a
MongoDB command document, which still runs behind the same guards as
before. The guards themselves are unchanged and still know the methods
as writes (`read_only_violation`, `destructive`), so milestone 35 only
has to stop calling them unsupported.

### 2026-12-09 — MongoDB's words, not SQL's, on a MongoDB connection

Going through the app on a MongoDB connection found SQL's words where
they were wrong, each now said through the dialect, and each the same
as before on a SQL connection: the editor's placeholder ("Write SQL
here" → "Write MongoDB statements here", `Dialect::statements_noun`);
a browsed collection's filter in the results' title (`WHERE / status =
open` → `filter / status = open`, the `Browser`'s new `filter_label`);
`:explain analyze` on a write ("EXPLAIN ANALYZE runs the statement" →
`explain("executionStats") runs the statement`, `Dialect::analyze_name`);
`F`, which said "Already formatted" of a MongoDB statement it leaves as
written, now says that formatting is for SQL (`Dialect::formats`); the
copy menu offered `INSERT` statements of documents, which it no longer
does where rows aren't written as statements of the dialect; and the
status reports of a run without the TUI ("Running SQL" → "Running
MongoDB statements"). `--help` and the messages of `-e`, `-f` and
piped input, which are the same for every database, say "statements"
where they said "SQL" (`-e, --execute <STATEMENTS>`: SQL, or MongoDB's
shell syntax on a MongoDB connection), and `--adapters` says it lists
plugins too. Left as they are: the action names in the command palette
("Format SQL", "DDL" for `s`), which name what the action is for
whatever the connection, and the read-only and production texts, which
already said MongoDB's words.

### 2026-12-09 — Completion in the editor on a MongoDB connection

On a MongoDB connection the editor offered SQL's keywords and type
names, and nothing of the shell's syntax. It now completes what the
statement takes where the cursor is: `db.` the database's collections
(a name that isn't a plain one as `getCollection("…")`) and
`getCollection(`, `getSiblingDB(`, `runCommand(`, `adminCommand(`; a
collection's `.` the methods that read, and after `find(…)` or
`aggregate(…)` the methods that may follow, from the lists the adapter's
parser and the guards use (core's `READ_METHODS`, `CURSOR_METHODS`,
`AGGREGATE_CURSOR_METHODS`); at a key of a filter (in `find`,
`findOne`, `countDocuments`, `distinct`, `$match`) the collection's
fields, nested ones as their path in quotes (`"customer.name"`), with
the operators that go there (`$and`, `$or`, … at the top; `$gt`, `$in`,
`$exists`, `$regex`, `$elemMatch`, … on a field); at a key of a
projection, a sort or a hint the fields; in a pipeline the stages (those
that read: `$out` and `$merge` aren't offered), the accumulators in
`$group`, a `$lookup`'s fields, and stages again in `$facet`, `$lookup`
and `$unionWith` pipelines; `show ` `dbs` and `collections`; `use ` the
databases; inside `getCollection("` and `getSiblingDB("` the names as
strings. No SQL keyword is offered there. The position is read by the
dialect: `Dialect::completer()` in core returns a `Completer` that says
what the place before the cursor takes (words, and which of the
catalog's names), the model of ADR 0025's `Browser`; the SQL dialects
have none, and their completion is exactly what it was. The application
looks the names up in the catalog, loading a database's collections or
a field's nested fields when they aren't loaded yet, as it loads a
table's columns for `users.`, and the popup updates when they arrive.
A key position opens the popup from the first character typed (a `{`
alone would offer everything, and `Enter` accepts); a `.` opens it at
once, as `users.` does.

### 2026-12-09 — A collection's nested fields in the catalog

A collection's fields in the catalog were its top-level ones only; a
field holding documents (`customer`) now expands to their fields
(`name`, `address`, and `address` to `city`), and an array of documents
to the fields of its documents, as the structure page lists them. They
come from the sample read when the collection is expanded, which the
connection keeps until the collection is expanded or refreshed again,
so a nested level costs no round trip to the server. The editor's
completion (task 34.7) offers these paths inside a filter
(`customer.name`); it reads them from the catalog as it reads a
table's columns, so a plugin's connection needs nothing new.

### 2026-12-09 — 34.6 done: a query's plan as a tree

`X` and `:explain analyze` on a MongoDB `find`, `aggregate`, count or
`distinct` draw the plan as a tree, read from both engines' formats and
plans captured from MongoDB 6, 7 and 8. Tried through the plugin
against MongoDB 8; the plan's "Done:" paragraph says what was done,
what trying it showed and what is left (sharded plans).

### 2026-12-09 — An index's collation is said only when it isn't the collection's

On a collection made with its own collation, each index's line on the
structure page repeated the whole collation document (`collation:
{locale: "fr", caseLevel: false, …, version: "57.1"}`), wrapping over
three lines, though the same document is under Options. An index with
the collection's collation now says nothing of it; one with another says
it short, its locale and what differs from the defaults (`collation fr,
strength 2`, `collation en, caseFirst upper, numericOrdering`). The
server lists an index made with the simple collation on such a
collection without a collation at all: the page now says `collation
simple`, and `s` writes `collation: {locale: "simple"}` for it, where it
wrote nothing and the index replayed in `mongosh` took the collection's
collation. The statements `s` shows for a collection with indexes of
each kind were replayed in `mongosh` against MongoDB 8.0 and gave the
same options and indexes.

### 2026-12-09 — A MongoDB statement's plan as a tree

`X` on a `find`, an `aggregate`, a count or a `distinct` now draws the
plan the server chose as the tree the SQL databases have, each stage in
words with the server's name beside it (`reads every document
(COLLSCAN)`, `index scan (IXSCAN) on status_1` with its keys and bounds,
`sorts in memory (SORT)` with its key and limit, an aggregation's
`$group`, `$lookup` with the collection it reads, …); a stage not known
is drawn with its name and its fields. `:explain analyze` runs it with
`executionStats` and gives each stage the documents returned, the
documents and keys examined and the time, the stage with the most time
of its own marked (the most documents and keys examined when no stage
took a millisecond), and a line above the tree when a collection scan
reads many documents to return few (`Reads 20,000 documents to return
40: an index on `total` would help`, the index named only when the plan
allows saying it). The engine (classic or slot-based) and how many
other plans the server rejected are said below the tree. The guard still
refuses `:explain analyze` of a statement that writes (`$out`,
`$merge`); `X` on one draws its plan and writes nothing. The adapter
returns the explain reply as one row and the app reads it, so it works
the same through the plugin; sharded plans, not captured, are shown as
text, as is a reply of a shape not read. Read from 98 plans captured
from MongoDB 6.0, 7.0 and 8.0 in both engines' formats, kept as fixtures
with the tree each draws. See
[ADR 0027](docs/decisions/0027-mongodb-plans.md).

### 2026-12-09 — Core writes the statement that explains a MongoDB statement

`tablecli_core::mongo::explain_statement` turns the statement under the
cursor into the one that asks the server for its plan, as `explain_sql`
does for SQL: a method's statement gets `.explain("queryPlanner")` (or
`"executionStats"` to run it) at its end, before any `;` and comment, and
a command document, bare or in `db.runCommand`, goes inside `{explain: …,
verbosity: …}` with its `$db` kept outside, where the adapter reads it. An
`explain` the statement already has is replaced, so `X` on
`db.orders.find().explain()` draws the plan rather than failing on a
second `explain`. What has a plan is said when the statement has none
(`getIndexes`, `show dbs`, a write). It works on the lexer core already
has for the guards, so a statement core rewrites is one the guard reads
the same way (tested: each one it writes reads). Core also gains
`collect_columns_and_rows` and `row_document`, already used inside it for
a collection's structure: a command's reply comes as one row with a
column per field, and the app makes the document of it again to read the
plan.

### 2026-12-09 — `.explain()` after a count, a `distinct` and `findOne`

The MongoDB adapter read `.explain(…)` after `find(…)` and `aggregate([…])`
only (and `explain()` before them). The server's `explain` command also
takes `count` and `distinct`, so it is now read after `countDocuments`,
`estimatedDocumentCount`, `distinct`, `findOne` and `find(…).count()`, and
`db.orders.explain().distinct(…)` and the like before them: the command
the method runs, inside `{explain: …, verbosity: …}`, its reply returned
as it comes. This is what the plan of task 34.6 sends for each statement
that has one. `getIndexes` and `stats` have no plan and still take
nothing after them.

### 2026-12-09 — A filter's value takes the type most of the field's values have

On a browsed MongoDB collection, `age > 30` is written with the value as
the type the field has in the documents shown. That type was the first
document's: where `age` was text in the first document and a number in
the rest, the filter became `{age: {$gt: "30"}}` and matched the few
documents with text. It is now the type most of the cells shown have (the
first seen wins a tie), here `{age: {$gt: 30}}`; the same for a field
inside nested documents. Found by filtering a collection with a field of
mixed types. A raw `{…}` filter stays the way to say exactly which type
is meant. SQL statements don't depend on it.

### 2026-12-09 — 34.5 done: a collection's structure

`I` on a MongoDB collection shows its fields from a sample counted on the
server, its indexes with every option, size and uses, its validation rule
and options, or what a view is a view of; the catalog lists its fields
with their types, and `s` the statements that would create it again.
Tried through the plugin against MongoDB 7 and tested on 6, 7 and 8; the
plan's "Done:" paragraph says what trying it showed and what is left.

### 2026-12-09 — A collection's indexes read as columns; an array's element types each with a share

Trying the structure page on a collection with nine indexes showed each
row ending in "N uses since <date and time>", long enough to wrap in a
200-column terminal, with the same time on every row (uses are counted
since the server started, or since the index was made). Size and uses
are now columns of their own, before the notes, and a start shared by
every index is said once, in the header (`Indexes (9, uses since …)`);
an index made later keeps its own on its row. An array field whose
element types are not all in every array now gives each its share
(`array of string 100%, int 35%`): `array of string, int 35%` could be
read as the string share being missing.

### 2026-12-09 — `s` on a collection shows the statements that would create it again

The MongoDB adapter now provides definitions (`capabilities.ddl`), so `s`
on a collection or view in the catalog shows, in the shell's syntax its
parser reads: `use <database>`, then `db.createCollection("name", {…})`
with every option `listCollections` reports (validator, level and action,
capped size and max, time series, expiry, collation, clustered index), or
`db.createView("name", "source", [pipeline], {…})` for a view, then a
`db.name.createIndex({keys}, {options})` for each index but `_id_` (and
but a clustered collection's own). Options are given as the server reports
them, rather than picked one by one, so that nothing is lost; the few
fields `createIndex` does not take back (`v`, `key`, `ns`) are dropped,
and a text index's keys are written again from its weights. Values keep
their types (`NumberLong("…")`, `ISODate("…")`, …), and a statement too
long for one line is laid out a field a line. These are writes: they are
shown, and the adapter refuses to run them, as it refuses every write in
this version. The statements were replayed in `mongosh` against MongoDB 6
and 7 and recreated the same options and indexes. The diagram stays off
(`capabilities.diagram` is false, through the plugin too). Tested in the adapter (MongoDB 6, 7, 8), through the plugin
(the same text as built in) and through the app.

### 2026-12-09 — The catalog lists a collection's fields, from the same sample

Expanding a MongoDB collection now lists its top-level fields before its
Indexes folder, each with its type: the only one it has besides null, or
`mixed`. They come from the statement the structure page runs (core's
`mongo::fields_statement`), which the adapter reads with its own parser
and runs when the collection is expanded, and the application keeps them
as it keeps a table's columns, until `r` refreshes. A view is now a branch
too, listing its fields. Nested fields stay on the structure page (`I`):
the catalog lists the top level, as it lists a table's columns. When the
server refuses the sample, an entry says why and the indexes are still
listed. Tested in the adapter (MongoDB 6, 7, 8), through the plugin and
through the app.

### 2026-12-09 — `I` on a collection shows its fields, indexes, validation and options

The structure page of a MongoDB collection (or view) now reads as the
plan's 34.5 asks: its fields from the sample, each with the share of
documents that have it and its types (each with its share when there are
several; an array as `array of string, int 50%`), nested fields by their
dotted path, the documents sampled and the collection's estimate; its
indexes with their keys in the shell's syntax (a text index by its
fields, `{bio: "text", title: "text"}`), `unique`, `sparse`, `partial
{…}`, `TTL 3600 s`, `hidden`, weights, collation, size and uses since the
server started; its validation rule (with the server's defaults for
level and action when unset); its options; for a view what it is a view
of and its pipeline; and under "Not read", what the server refused and
why. Documents are written from their Extended JSON with the JSON tree's
reader (`ObjectId(…)`, `ISODate(…)`), on one line when they fit in 76
columns, else one field a line. An empty collection says it is empty; a
collection whose documents share no field lists the 200 most common and
counts the rest. Tested through the app on MongoDB 7 (a collection, a
view, an empty collection) and through the plugin.

### 2026-12-09 — A collection's structure is read: fields from a sample, indexes in full, settings

Plan 34.5. `table_info` on a MongoDB collection or view now reads, besides
its indexes: its fields from a sample of 1,000 documents (each path, its
types with the documents that have each, the documents that have it,
an array's element types; how many were sampled and the collection's
estimate), counted on the server by an `aggregate` that core writes
(`mongo::fields_statement`), so the documents never travel and the
plugin protocol stays as it is; each index's description from
`listIndexes`, its size (`$collStats`) and its uses since the server
started (`$indexStats`); and the collection's options from
`listCollections` (validation, capped, time series, collation, clustered
index, a view's source and pipeline). `TableInfo` gains `sample`,
`collection_options` and `unread`, `IndexInfo` gains `spec`, `size` and
`uses`; the SQL adapters fill none of them. A part the server refuses
(`$collStats` and `$indexStats` need privileges a reader may lack) is a
line in `unread` naming the privilege, and the rest is read. The
trade-offs (the server counts, settings stay Extended JSON for the page
to show) are in [ADR 0026](docs/decisions/0026-a-collections-structure.md).
Tested on MongoDB 6, 7 and 8 with collections built for it, and a user
without either privilege. The page shows none of it yet (next entries).

### 2026-12-09 — The cursor stays on its column when a browsed table runs again

On a browsed table, `s` on the third column sorted by it, but the rows
came back with the cursor on the first column, so a second `s` sorted
by that one instead of turning the sort round (also in 0.2.2, on SQL
tables). A sort, a filter or more rows now put the cursor back on the
column it was on, found by name since the columns may change (a
collection's fields), else by position; on its row when more rows of
the same order load, else on the first row, since the rows were
reordered. `s` on a column cycles ascending, descending, unsorted, as it
did on the first column. Tested on SQLite (`sorting_again_keeps_the_column`)
and on a MongoDB collection.

### 2026-12-08 — 34.4 done: a collection is browsed with filter, sort and count

The plan's 34.4 is marked done, with what was built and what driving
the binary through the plugin against MongoDB 7 showed (two things it
found are fixed in the entries below this one). Left for later: an
exported document's fields follow the column order, and a filter's
value is typed from the documents loaded.

### 2026-12-08 — A browsed collection that no document matches says so

A `find` that returns no document has no fields, so no columns, and the
results pane showed its first hint, "Run a query to see results here",
after a filter matched nothing. On a browsed table or collection it now
says "No rows match the filter: / changes it" (or "No rows." without a
filter); `/` still opens on the filter in force.

### 2026-12-08 — MongoDB: a bare word in the filter leaves nested documents out

Trying 34.4 showed `/` with a bare word writing `{customer: /linus/i}`
for a field holding nested documents, where a regular expression never
matches. Core's `Kind` has `Document` (a JSON object cell, or a column
of type `object`), and "contains" across fields leaves such fields out;
arrays stay in, since a regular expression matches an array holding a
matching string. A dotted name (`customer.name ~ linus`) reaches inside.

### 2026-12-08 — A collection's structure page lists its indexes without an empty column list

Since `table_info` reads a MongoDB collection's indexes (for the
header's marks), `I` on a collection opens the structure page, which
began with `Columns (0)`: a collection's fields come from a sample of
documents, which is plan 34.5. The page now leaves the column list out
when there are no columns and there are indexes; a table with neither
still says `Columns (0)`.

### 2026-12-08 — A MongoDB collection is browsed as a table: the dialect writes the statements

Plan 34.4. The statements that browse a relation (open, filter, sort,
more rows, count, estimate) are now written by the connection's dialect
through a `Browser` in core (`Dialect::browser()`), instead of by the
binary in SQL with branches per dialect, so that MongoDB, and Redis
later, answer the same questions
([ADR 0025](docs/decisions/0025-the-dialect-writes-browsing-statements.md)).
The SQL statements moved to core unchanged: their tests pass as they
were, and the old and new functions were compared on 34,944
combinations of dialect, path, columns, filter, sort and limit.

A collection opened from the catalog runs
`db.orders.find({}).limit(1001)` (`db.getCollection("odd name")` for a
name that isn't an identifier, `db.getSiblingDB("other")` for a
database other than the session's: the connection's, or the last `use`
that succeeded). `/` turns each form the filter bar reads into a filter
document, the value written as the type the field has in the documents
shown (`NumberLong("…")`, `NumberDecimal("…")`, `ISODate("…")`,
`ObjectId("…")`, a number, `true`, else text), "contains" as a
case-insensitive regular expression with the text escaped, and a dotted
name as a path into nested documents; text starting with `{` is the
filter document itself, checked by the adapter's parser, whose error is
shown with a caret under its place in the filter (the bar opens again
on it). `s` writes `.sort({total: -1})`, `#` `countDocuments` with the
filter, and the estimate shown at once is `estimatedDocumentCount`.
More rows re-run the statement with a larger limit, as for SQL. The
header marks `_id` (`PK`) and each field leading an index (`IX`), from
the collection's `getIndexes()`, which `table_info` now reads for
MongoDB. The edit, add and delete keys on a collection say that this
version reads MongoDB only (they said the table's keys were still
loading, and with the indexes now read would have gone on to write SQL).
Tests through the app on a real server, and the plugin's test, cover
them.

### 2026-12-08 — MongoDB: the cursor methods that only shape a read are accepted

Trying 34.2's statements showed `.batchSize(n)` after `find` refused,
and it is a common habit. `find` now also takes `batchSize`, `comment`,
`allowDiskUse`, `min`, `max`, `returnKey`, `showRecordId`,
`noCursorTimeout` and `readConcern`, each a field of the `find` command
(`allowDiskUse()`, `returnKey()`, `showRecordId()` and
`noCursorTimeout()` without an argument mean `true`, as in the shell);
`aggregate` takes `batchSize` (into its `cursor`) and `maxTimeMS`, the
methods of the shell's aggregation cursor that are fields of the
command; its other options stay its second argument. A `count()` after
`find` keeps `comment` and `readConcern`. None of them writes. Core
keeps the two lists (`CURSOR_METHODS`, `AGGREGATE_CURSOR_METHODS`), the
guard reads them, and the parser accepts exactly them and names them in
its error; a test runs every method of each list through both, and
methods outside the lists (`readPref`, `forEach`, a `sort` after
`aggregate`) are refused by both ([ADR 0022](docs/decisions/0022-mongodb-reads-and-writes.md),
updated). Before, core let any of `find`'s methods follow `aggregate`
while the parser refused them; now both refuse.

### 2026-12-08 — Documents that differ tested through the app, with a mongoimport round trip; 34.3 done

One test through the app runs a collection whose documents differ
(fields missing, null against absent, nested documents and arrays, a
value of each BSON type `mongoimport` reads) and checks the late
columns, the absent cells, the JSON tree on a nested value and on a
server's reply, and CSV and JSON Lines exports of a result re-run past
the row limit. It then imports the JSON Lines with `mongoimport` inside
the test's container and compares the two collections as canonical
Extended JSON from `mongosh`, read with `promoteValues: false`: without
it the shell turns a whole double into a number and the comparison
cannot tell `2.0` from `2`. For that the test servers gain
`TestDb::exec`, which runs a command in the server's container (`None`
for a server given by URL, where the round trip is skipped).

### 2026-12-08 — A full export re-runs a MongoDB statement that only reads (34.3)

Exporting a result cut at the row limit runs its statement again, with
no limit, when the statement only reads; otherwise it writes the rows
loaded and says why. That check read SQL words, so a MongoDB statement
was never re-run. It now goes through the dialect, as the read-only
guard does (ADR 0022): a MongoDB statement is re-run when its shape is
one known to read (`find`, `aggregate` without `$out` or `$merge`, a
reading command), and SQL is read as before.

### 2026-12-08 — The JSON tree reads MongoDB's Extended JSON in the shell's syntax (34.3)

A nested document or array of a MongoDB result is a JSON cell in
Extended JSON, so that no type is lost; in the cell viewer's tree each
long, date or ObjectId was an object of one key to unfold (a server's
reply, full of longs and dates, read badly). For a MongoDB connection
the tree now shows each Extended JSON value on one line as the shell
writes it (`ObjectId("…")`, `NumberLong("5")`, `ISODate("…")`,
`NumberDecimal("1.10")`, `UUID("…")`, `BinData(0, "…")`, `/re/i`,
`Timestamp(1, 2)`, `MinKey`), and `y` copies that, which pastes into a
query; copying the document around it still gives its Extended JSON,
and `t` still shows the JSON text. Other databases' JSON is shown as
before, even where it has keys starting with `$`.

### 2026-12-08 — MongoDB values keep their type in a JSON export (34.3)

The grid shows an ObjectId as its 24 characters, a long as an integer, a
date as a timestamp, a Decimal128 as a decimal; a JSON export of those
cells wrote strings and numbers that `mongoimport` reads back as other
types (an ObjectId as a string, a long holding 5 as an int, a double 2.0
as an int). A cell can now carry its source's own JSON,
`Value::Exact { shown, json }`: shown, sorted, filtered and written to
CSV as `shown`, written to JSON and JSON Lines exports and JSON copies
as `json`. The MongoDB adapter makes one only for the values plain JSON
would lose (ObjectId, long, date, decimal, binary, regex, timestamp,
MinKey, MaxKey, code, symbol, undefined, a double without a fraction);
no other adapter makes one, so other exports are unchanged. The value
carries it rather than the dialect or the column, because one field of
documents that differ can hold an int in one and a long in the next.
The plugin protocol sends `{"t": "exact", …}` to a host that takes
documents, the value shown to others. See
[ADR 0024](docs/decisions/0024-exact-values-for-export.md).

### 2026-12-08 — Rows that differ: absent cells, columns added after rows (34.3)

Documents of one collection, and items of one DynamoDB table, may have
different fields. A field a document doesn't have is now
`Value::Absent`, not NULL: drawn as a dimmed `·` in the grid, left out
of the row view, and left out of a JSON or JSON Lines export, where a
null field is still written `null`; CSV can't tell the two apart and
leaves both empty. A field first seen after rows were sent becomes a
column then (`RowSink::add_columns`, `ResultEvent::ColumnsAdded`): the
grid shows it after the others, the rows already loaded lack it, and
the sort, filter and hidden columns chosen stay. A streamed CSV export
writes its header again at the end with the new columns; headless
output says on stderr which columns follow. MongoDB no longer warns
about fields it couldn't show, and DynamoDB no longer drops an
attribute first seen on a later page. The plugin protocol stays
version 1: a host says `"documents": true` in `hello` to get
`columns_added` events and absent cells; an older host gets what it
read before (the first columns, a null, and a warning naming the fields
not shown), and an older plugin works as before. The SQL adapters send
neither. See [ADR 0023](docs/decisions/0023-rows-that-differ.md).

### 2026-12-08 — MongoDB: a server that does not answer is never reported as the driver's topology

CI's Windows job failed on the test of an unreachable host. The message
is built from the reason the driver has for each server ("Connection
refused"); on Windows a refused connection takes about two seconds to be
known, longer than the test's wait of 1.5 s, so the driver had no reason
yet and the adapter fell back to the driver's own text, a dump of the
topology it saw. With no reason the message now says how long was
waited (`no server answered at 127.0.0.1:1 within 1.5 s`), on every
system; the test accepts either form and refuses the topology.
### 2026-12-08 — MongoDB statements tested through the app; 34.2 done

Tests that press keys in the app against a real MongoDB
(`src/mongodb_tests.rs`, feature `mongodb`): the statement under the
cursor among several on one line and on lines of their own, a statement
over several lines with a comment holding a quote, `use` seen by a
second tab, an error's line and column, read-only mode running a `find`
and refusing a write command, a write method and a `$out` pipeline, and
a production connection asking before a write command (declined:
nothing runs; confirmed: it does) and never before a read. CI runs them
in a step of their own, since the default features don't build the
adapter in. The plan's 34.2 is done, with what trying it showed.

### 2026-12-08 — `use <database>` on a MongoDB connection (34.2)

`use shop` changes the database that later statements of the
connection run in, as MySQL's `USE` does: it is the connection's state,
so every tab on that connection sees it, and a new connection (after a
reconnect, or the plugin's process started again) begins from its
settings again, as a new `mongosh` session does. Nothing is sent to the
server and the database needn't exist yet, as in `mongosh`; the result
is "OK" with the message `switched to db shop`, and the catalog lists
the database used even while it is empty. `getSiblingDB(…)` and a `$db`
field still name a database for their own statement. The name is
checked for the characters a database's name can't have.

### 2026-12-08 — MongoDB queries in the shell's syntax, without JavaScript (34.2)

The MongoDB adapter reads statements as `mongosh` users type them
(`src/shell.rs`, on the value parser of 34.1) and turns each into the
one command it runs: `db.<collection>.find`, `findOne`, `aggregate`,
`countDocuments`, `estimatedDocumentCount`, `distinct`, `getIndexes`
and `stats`; `find` followed by `sort`, `limit`, `skip`, `projection`,
`hint`, `collation`, `maxTimeMS` and `explain` (or `explain()` before
the method); `db.getCollection`, `db.getSiblingDB`, `db.runCommand`,
`db.adminCommand`, `db.aggregate`; `show dbs` and `show collections`. A
bare command document works as before. Results: a cursor streams as
before; `findOne` is one row or none; the counts one row, `count`;
`distinct` one row per value; `getIndexes` one row per index; `show dbs`
the databases with their sizes; `explain` the server's document as one
row with the verbosity asked. The app's row limit and a `.limit(n)`
stay apart: the server stops at `n`, the app at its limit, and the
statement isn't rewritten. Opening a collection writes
`db.getSiblingDB("shop").orders.find({})`.

Habits of the shell that change nothing are taken: `.toArray()` and
`.pretty()` after a cursor, `find`'s second argument as the projection
and a third as options, the negative `limit` (one batch), and
`.count()` after `find`, which counts as the shell does (`count` with
the filter, skip and limit only with `count(true)`). Methods that write
(`insertOne`, `updateMany`, `deleteOne`, `drop`, `createIndex`, … from
core's list) are refused, saying that this version reads only and that
`db.runCommand` runs the server's commands, which then meet the guards
of ADR 0022. Anything else is an error where it starts, with its line
and column, naming what is read and that `mongosh` runs JavaScript; a
call that isn't read is named for itself, before its arguments are
read. As in JavaScript, and as the editor splits statements, a string
can't hold a raw line break. Tested on MongoDB 6, 7 and 8 against data
whose answers are known, and through the plugin.

### 2026-12-08 — MongoDB has a dialect: statements, colours, and what reads (34.2)

The MongoDB adapter used the ANSI dialect, so the editor split its
statements as SQL (a `'` in a `//` comment opened a string that hid
every `;` after it), and `--read-only` refused every statement as SQL it
didn't know. `Dialect::MongoDb` (`tablecli_core::mongo`) knows the
shell's syntax: strings in both quotes, `//` and `/* */` comments,
regular expressions between slashes, and `{}`, `[]` and `()`. A
statement ends at a `;` or a line break outside them, unless the next
line starts with `.` (a chained `.sort(…)`) or the line ends with `.` or
`,`; a document over several lines is one statement. Its name crosses
the plugin protocol (`mongodb`), and the statement that opens a
collection is now the dialect's, so a plugin's is the same as the
built-in adapter's.

Whether a statement reads is told from its shape: a collection's method
known to read followed by cursor methods only, a command known to read
(an `aggregate` without `$out` or `$merge`, an `explain` of a read), or
`show` and `use`; anything else, an unknown command included, is a
write, refused in read-only mode and confirmed on a production
connection as an unknown SQL statement is. Dropping and deleting are
destructive, for staging's confirmation. The lists live in core, and
the adapter's own read-only check now uses them for the commands it
sends, with a test that the app's guard is never less careful than the
adapter. [ADR 0022](docs/decisions/0022-mongodb-reads-and-writes.md).
The SQL formatter leaves MongoDB statements as written, and `X` says
plans aren't drawn yet (34.6).

### 2026-12-08 — The MongoDB plugin binary, and a transport through the protocol

`tablecli-mongodb` is built as DuckDB's and ODBC's plugins are: a
`[[bin]]` behind a feature, `mongodb-plugin`, serving the adapter with
`tablecli_plugin::server::main` (ADR 0021). It is not a default feature
and not in the release archives yet: a release cut before milestone 34
is finished must not ship a MongoDB that reads only command documents;
turning it on is task 34.7's. A test drives the plugin through the
host as tablecli does, against MongoDB 7.0 in a container: connect, the
catalog, every value type the adapter makes compared with the
in-process adapter, a `find` past the first batch stopped by the row
limit, the warning about late fields, cancel ending a slow `find` on
the server, and a parse error with its line and column. CI runs it in
a step of its own, as it runs ODBC's, since the workspace's tests don't
build the plugin.

What did not cross the protocol: the connection's transport, so the
app never warned about a plugin's plain-text connection to a remote
server. `connect` may now answer `{"transport": {"encryption", "fix"}}`
(`docs/plugins.md`); a plugin that doesn't say still reports nothing,
so the protocol stays version 1. The statement that opens a collection
didn't cross either (the host falls back on the dialect's `SELECT`);
MongoDB's own dialect (34.2) answers it on both sides.

### 2026-12-08 — MongoDB ships as a plugin, by its size (34.1)

Measured as the plan asked, the release build of `tablecli` with the
default features is 16,158,592 bytes, and 18,890,560 with `mongodb`
added (aarch64-apple-darwin, the release profile, one target directory):
the driver adds 2,731,968 bytes (2.6 MiB, 17 %), past the 1.5 MB the
plan set. So MongoDB ships beside the binary as a plugin, as DuckDB
does, and the `mongodb` feature stays for a build with it inside. The
plugin binary and its place in the release archives are a separate
step. 34.1 is done; the plan says what trying it showed. Also in
`docs/adapters.md`, two things adding this adapter found missing: the
`host` and `port` option names are what give a connection an SSH
tunnel (and a driver that follows a server to other hosts should not
then), and a new adapter's schemes go in the registry's `KNOWN` list.
[ADR 0021](docs/decisions/0021-mongodb-as-a-plugin.md).

### 2026-12-08 — MongoDB in the binary behind a feature (34.1)

`cargo build --features mongodb` builds the adapter into `tablecli`
(one registry line), and `mongodb://` and `mongodb+srv://` join the
schemes a build without it recognises, to say which adapter a target
needs. Not a default feature: whether MongoDB ships built in or as a
plugin beside the binary is decided by what the driver adds to the
release binary (next entry). Tried with `-e` against a MongoDB 8.0
container: `{find: "orders", filter: {total: {$gt:
NumberDecimal("10")}}}` printed its document, decimals and dates as
such and the nested array as JSON; a typing mistake names its line and
column. With `--read-only` the app's check, which reads every statement
as SQL, refuses a command document (`{ isn't allowed`); task 34.2's
dialect is where that is fixed.

### 2026-12-08 — The MongoDB adapter: connect, the catalog, a command (34.1)

`tablecli-mongodb` connects with a `mongodb://` or `mongodb+srv://` URL
or a saved connection (hosts, port, SRV, database, user, password
through the secret store, authentication database, replica set, TLS,
and the connection string's other options as text). The password is set
on the driver's options, never put in the connection string, so no
error can quote it. A URL's database is also where its user is defined
unless `authSource` says otherwise, the connection string's own rule.
One host without a replica set is a direct connection, as `mongosh`
makes it, so an SSH tunnel (one host, through the existing `host` and
`port` fields) reaches that server rather than the members it names.
TLS: `default` follows the scheme (on for `mongodb+srv`), and
`disable`, `require` (no verification) and `verify-full`; the
connection reports which, for the warning of ADR 0018. Verification
uses the Mozilla roots bundled by the driver (`webpki-roots`), or a
`tlsCAFile` among the other options.

The catalog lists databases (`authorizedDatabases`, so a user without
the privilege to list them all sees theirs, and the connection's own
always), then collections, views (as views) and time-series collections
(marked), leaving out `system.` collections as other adapters leave out
system schemas; a collection holds an Indexes folder with each index's
keys and whether it is unique, sparse, hidden, partial or has a TTL.
Fields from a sample of documents are task 34.5. Opening a collection
runs `{find: "…", $db: "…"}` (34.4 writes the shell's syntax instead).

A statement is one command document, read with the value parser:
`{find: …}`, `{aggregate: …}` or any other command. It runs in the
connection's database, as a SQL statement runs in the database a
Postgres connection is to; a `$db` field, the wire protocol's own,
names another (the catalog's databases each answer this way). A reply
with a cursor streams its documents, `getMore` follows past the first
batch asking for no more than the row limit still wants (the limit and
one more, which tells the result was cut), and when the limit stops it
early `killCursors` closes the cursor without reading the rest: on 6.0,
7.0 and 8.0, a `find` limited to 25 read 26 documents, and the server
no longer knew the cursor after. `getMore` goes to the server that
holds the cursor (learned from the driver's command events), which a
sharded cluster with several routers needs. Any other reply is one row
(without the `$clusterTime` and `operationTime` gossip). Documents
become rows simply for now (34.3 refines it): `_id`, then top-level
fields in the order first seen in the first batch, each column typed by
its first value; a nested document or array is a JSON cell in relaxed
Extended JSON (a long in its canonical `$numberLong` form, so it reads
back a long); an ObjectId is its 24 characters, a date a timestamp, a
Decimal128 a decimal, an int or long an integer, binary bytes or a UUID
(subtype 4; the legacy subtype 3 stays bytes, its byte order depending
on the driver that wrote it). A field first seen after the first batch
is not a column yet: a warning names it rather than dropping it
silently, the gap the DynamoDB adapter has too. A read-only connection
runs only the commands known to read (and no `aggregate` with `$out` or
`$merge`). The app's own read-only check still treats every statement as
SQL and refuses a command document, which 34.2's dialect changes.

Cancel ends the operation on the server: each statement carries a
`comment` (or its own), cancel finds the operations with it in
`$currentOp` (the user's own, which needs no privilege) and ends them
with `killOp`. The driver asks that its futures always be polled to the
end, so each command runs on a task of its own and a cancel stops
waiting for it rather than dropping it. Tried on 6.0, 7.0 and 8.0 with
a `find` (`$where` sleeping) and an `aggregate` (`$function` sleeping):
each ended less than 10 ms after the cancel (its first batch alone
would have taken 10 seconds) and was gone from
`$currentOp`; the `comment` field is accepted on every command from 4.4.
The driver refuses `killCursors` in an explicit session, so it runs
outside the statement's.

`tablecli-testdb` starts MongoDB 6.0 and 7.0 standalone and 8.0 as a
single-member replica set, all with a user (the set authenticates its
members with a key file, and is started with `rs.initiate` from inside
the container), or uses `TABLECLI_TEST_MONGODB_URL` /
`TABLECLI_TEST_MONGODB_REPLICA_SET_URL`. The set's member is named
`127.0.0.1:<port>` with the same port inside the container and out, so
the test connects with `replicaSet=rs0` and the driver discovers the set
from the server's own list. The tests: connecting, the catalog, `find`
and `aggregate` past the first batch, the row limit and the closed
cursor (seen in the profiler and by `killCursors` finding nothing),
cancelling both, read-only, a wrong password and an unreachable host
(readable errors, without the password). With the images pulled, the
three servers start and the suite runs in about 5 seconds here.

### 2026-12-08 — MongoDB values as the shell writes them (34.1)

A new crate, `tablecli-mongodb`, starts with the parser that reads a
value as `mongosh` users type it into BSON: JSON with the shell's
freedoms (unquoted keys, single quotes, trailing commas, `//` and
`/* */` comments), its constructors (`ObjectId`, `ISODate`, `new Date`,
`NumberLong`, `NumberInt`, `NumberDecimal`, `UUID`, `BinData`,
`Timestamp`, `MinKey`, `MaxKey`, `RegExp`), regular expressions between
slashes, and Extended JSON (`{"$oid": …}`, `{"$date": …}`, …). The
adapter (next) reads its command documents with it, and task 34.2
reads the shell's method calls on top of it, one value at a time
(`Parser`). Any other name is refused with a message saying that only
values are read and that `mongosh` runs JavaScript; every error names
its line and column. It never panics: nesting is bounded at 128 levels
(a deep `[[[[…` would otherwise overflow the stack), text is cut only
at character boundaries, and a test feeds it every prefix and suffix of
valid commands and 20,000 random strings of syntax pieces from a fixed
seed, with a few lines of xorshift instead of a property-testing
dependency. Two choices in the reading: an integer that fits in 32 bits
is an `int`, a larger one a `long` (the shell would send a double;
keeping it whole is what the user meant), and the legacy `{$regex: …,
$options: …}` and `{$type: …}` stay documents, since they are also
query operators.

The driver is the official `mongodb` crate 3.10 (Apache-2.0; `bson` 3
is MIT), without default features: `bson-3`, `rustls-tls` (rustls with
the `ring` provider, as every other adapter; not `rustls-tls-aws-lc`)
and `dns-resolver` (hickory, for `mongodb+srv://`). Nothing of
aws-lc-rs or OpenSSL is built.

### 2026-12-07 — Milestone 37 is done

Both tasks are in: the TUI and a run without it tell the terminal what
they are doing (the two entries below). Seen in Rex 1.0.1, which reads
the protocol, before merging; trying it there is what brought the
two-second rule to the runs without the TUI and took the database's
text out of the `error` message. The plans index says so. Not in a
release yet.

### 2026-12-07 — A run without the TUI reports to its terminal too (37.2)

`-e`, `-f` and SQL piped in report `working` once they have run for two
seconds and then `done` or `error` right before they leave, as the
Program Status Protocol asks of a program that exits when it finishes,
so the result of a long script can be found in a pane left meanwhile.
The two-second rule is the TUI's: a `done` outlives the process and the
next prompt, so without it every quick `-e` left a "Ran SQL in 1 ms"
record on the pane for the user to dismiss; a quick run, failing or
not, writes nothing. A timer thread writes `working`; a lock held while
a report is written keeps it and the end in order, and the end comes
only after a `working`. The thread that ends a stuck run by force only
tries the lock and skips its report when the lock is held, so a
terminal that does not take a write cannot keep tablecli from exiting.
`error` says what ran and the time (`migrate.sql failed after 1.20 s`),
not the database's error, which may quote the statement. The reports
go to standard error when it is a terminal and nowhere otherwise, so
nothing lands in a file or a pipe; `status_reports = false` and a
`TERM` unset, empty or `dumb` turn them off as in the TUI. Stopped by
`Ctrl+C` (`SIGINT`) the run reports `idle`, the protocol's state for a
program the user interrupted; by `SIGTERM` or `SIGHUP`, an `error` that
says which.

### 2026-12-07 — The TUI tells its terminal what it is doing (37.1)

tablecli writes Program Status Protocol reports (OSC 7501) to its
terminal, so a terminal or multiplexer that reads them can show the
pane's state: `idle` at start; `working` once a statement the user ran
has been running for two seconds; `done` (the tab, rows and time) or
`error` (the tab and the time: `Query 1: failed after 3.52 s`) when it
ends, only after a `working`; `idle` again at the first key or click, the result seen;
`blocked` while a confirmation a run waits for (`kind=permission`) or a
password prompt (`kind=auth`) is open; `clear` however tablecli leaves,
a signal and a panic included. A report is written only when the state
or its message changes. The message names the tab and never holds the
statement, which may hold a secret and which the terminal would show
outside the pane, and holds no text from the database either: an error
says only that it failed, because some servers quote the statement in
their errors (MySQL's syntax error quotes up to 80 characters of it,
which can be the password of a `CREATE USER … IDENTIFIED BY`). What
tablecli does by itself (the catalog, counts, the dashboard) is never
told to the state machine, so it reports nothing.
A cancelled run is `idle`, as the protocol asks of a program the user
interrupted. `status_reports = false` in `settings.toml` turns it off,
for a terminal that prints the sequence; with `TERM` unset, empty or
`dumb` (an Emacs shell buffer, a log capturer on a pseudo-terminal)
nothing is written either. Reports are written without asking the
terminal first (no `?` query), as the plan decided.

The code is in the binary (`program_status.rs`), not in
`tablecli-core`: core is the database domain the adapters share, and no
adapter reports to a terminal; the only writer is the binary, which
already had the base64 encoder of OSC 52 (reused, no new dependency).
The encoder and the state machine are pure, the state machine taking
the time as an argument, so both are tested without a terminal. The
reports go out between frames through the frames' own buffer (ratatui
flushes it at the end of each draw), so one never lands inside a frame.
The plan is [docs/plans/milestone-37.md](docs/plans/milestone-37.md).

### 2026-12-07 — Milestone 37 is planned: the terminal is told what tablecli is doing

Terminals and multiplexers have begun to show what the program in each
pane is doing, from a sequence the program writes (the Program Status
Protocol, OSC 7501): working, done, failed, waiting for the user.
tablecli will write it: a statement that has run for two seconds is
`working`, then `done` or `error`; a confirmation a run waits for is
`blocked`. It costs little, because a terminal ignores a sequence it
does not know and the protocol lets a program report without asking
first, so nothing has to be read back from the keyboard's input. The
message never holds a statement's text, which the terminal would show
outside the pane. The protocol that lets a terminal reopen a program
after a restart (OSC 7577) is left in the backlog. Done before MongoDB
because it is small. The plan is
[docs/plans/milestone-37.md](docs/plans/milestone-37.md).

### 2026-12-07 — Release 0.2.2 is out

0.2.2 is published: binaries for five targets, the two installers and
the Homebrew formula, and `releases/latest` points at it. Every job of
the release build passed the first time, the Linux ones now inside
their `manylinux_2_28` containers.

Checked from what was published, not from the build: the README's
installer command in fresh containers of Rocky Linux 8, Debian 11 and
Ubuntu 22.04, x86_64 and arm64, installs a `tablecli` that says 0.2.2,
runs SQL piped in against a SQLite file and a query on a DuckDB file
through the plugin; the installer checks for glibc 2.28. The macOS
archive (Apple silicon), run from a scratch directory against a MySQL
8.4 server with a row limit, lists an `UPDATE`'s five warnings in `SHOW
WARNINGS` and gives its `ROW_COUNT()`. The formula's four checksums are
those of the release's archives. The Windows archive and the macOS one
for Intel were built and published but not run. The plan,
[docs/plans/release-0.2.2.md](docs/plans/release-0.2.2.md), is done.

### 2026-12-07 — Version 0.2.2

Linux binaries for older distributions, the MySQL fix and the
`serde_json` update are released as 0.2.2, as planned in
[docs/plans/release-0.2.2.md](docs/plans/release-0.2.2.md). A patch:
nothing a 0.2.1 user has needs changing. The release notes above are
written from this log.

### 2026-12-07 — CI drops what its cache kept of DuckDB's sources

After the `serde_json` update, CI's `test` job failed in every step
that builds DuckDB: `libduckdb-sys` could not unpack its bundled sources
("Directory not empty"). Its build script unpacks them once into
`target/duckdb-sources` and marks the folder complete with a file. The
cache action (`Swatinem/rust-cache`) removes every file from the
folders of `target` it does not recognise before saving, so the cache
gave back the folders without their files and without the mark, and the
build script, run again because one of its own dependencies had
changed, could not move a fresh copy onto a folder that was not empty.
It had not shown before because the script does not run again while
its dependencies stay as they are. CI now removes
`target/duckdb-sources` after restoring the cache; the sources are
unpacked again only when the script runs, which is when DuckDB is
compiled anyway. The Windows job does not build DuckDB, and a release
build starts without a cache.

### 2026-12-07 — Linux binaries are built against glibc 2.28

The Linux binaries were built on Ubuntu 22.04: the installer refused
any glibc older than 2.35, the binaries themselves needed 2.34, and the
DuckDB plugin the C++ library of GCC 12. That left out RHEL, Rocky and
AlmaLinux 8 and 9, Amazon Linux 2023, Debian 11 and Ubuntu 20.04. Both
Linux targets are now built inside the `manylinux_2_28` images
(AlmaLinux 8 with GCC 14, which links the system's older C++ library),
the way DuckDB builds its own Linux binaries; in `dist-workspace.toml`
each Linux runner gets a `container`, and `release.yml` is unchanged.
The installer takes its minimum from the machine that built the binary,
so it now asks for 2.28.

Tried before `main` was changed, in a draft pull request that built
every archive and published nothing: on x86_64 and arm64 the binaries
ask for `GLIBC_2.28` at most and ran (version, a SQLite file, a DuckDB
file through the plugin) in containers of Rocky Linux 8 and 9, Amazon
Linux 2023, Debian 11 and Ubuntu 20.04, 22.04 and 24.04, where the
published 0.2.1 does not start on Rocky Linux 8 and cannot load its
plugin on Rocky Linux 9. The Linux jobs take about four minutes longer.
Not lower than 2.28 (Amazon Linux 2, Ubuntu 18.04, CentOS 7): that
means leaving the workflow `dist` generates. The README says which
Linux it runs on. Steps 1 and 2 of
[docs/plans/release-0.2.2.md](docs/plans/release-0.2.2.md).

### 2026-12-07 — serde_json 1.0.157, for two advisories

`cargo deny` in CI began to fail on `main` and on the trial pull request
without a change of ours: two advisories were published against
`serde_json` 1.0.154 (RUSTSEC-2026-0649, a `RawValue` read from a `Map`
is not checked to be one JSON value; RUSTSEC-2026-0650, a crafted input
gets past the nesting limit and can overflow the stack). tablecli does
not use `RawValue` itself, but it parses JSON that comes from databases
and plugins (the JSON tree, plans, plugin messages), so the second one
is about data it reads. Updated to 1.0.157, which fixes both; nothing
else in `Cargo.lock` moved.

### 2026-12-07 — MySQL: a row limit leaves `ROW_COUNT()` and the warnings alone

With a row limit, the MySQL adapter sets `sql_select_limit` before a
statement whose cap differs from the session's (ADR 0019). That `SET` is
a statement: it set `ROW_COUNT()` to 0 and, on MySQL, cleared the
warnings, so a `SHOW WARNINGS` after an `UPDATE` could list nothing and
`SELECT ROW_COUNT()` say 0. Now nothing is set before a statement that
asks about the one before it: `SHOW WARNINGS`, `SHOW ERRORS`, their
`COUNT(*)` forms and `GET DIAGNOSTICS` run at the session's cap, which
has no effect on them, as does a `SET` or `DO` that calls `ROW_COUNT()`
or reads `@@warning_count` or `@@error_count`. A read that does keeps
the session's cap when that cuts no row its own wouldn't (no cap, or a
higher one), so it is never cut short; under a lower one, after the row
limit was raised, the `SET` is still sent. `FOUND_ROWS()` needed nothing:
a `SET` leaves it as it was, on MySQL 8.4 and MariaDB 11. The rest of
`SHOW` keeps running uncapped, because the cap cuts some of it (`SHOW
TABLES`), which ADR 0019 had said it didn't. Checked on MySQL 8.4 and
MariaDB 11 after a capped read, after a statement that lifted the cap,
and in a new session; the new test fails on both without the change, and
CI's MariaDB run now includes `tests/warnings.rs`. ADR 0019 is amended
([docs/decisions/0019-row-limit-on-the-server.md](docs/decisions/0019-row-limit-on-the-server.md)).

### 2026-12-07 — MongoDB is planned, ahead of schema diff

MongoDB comes next, in three milestones: reading (34), writing (35),
the dashboard and maintenance (36). Looked at what exists first.
MongoDB's own command-line tool manages deployments and does not query;
data is queried in `mongosh`, a JavaScript shell. Compass, its desktop
program, has a filter bar that takes the shell's way of writing values,
a view of a sample's fields and a plan tree. The terminal programs there
are browse and filter, the most used of them in the shell's syntax, and
none has a plan tree or a view of what the server is doing. SQL over
MongoDB exists in three commercial tools, `SELECT` only.

Decided from that: queries are typed in the shell's syntax and read by
a parser of our own, with no JavaScript engine (what is not a method
call with values is refused, naming `mongosh`); no SQL over MongoDB,
since a right translation needs a schema each collection does not have;
and the statement that opens, filters, counts or edits is written by
the connection's dialect, MongoDB being one more, so that what ran
stays visible in the editor as it is for SQL. That last one is the work
outside the adapter, and Redis, planned after, uses it. Schema diff
keeps its number (33) and is done after: it serves the readers there
are, and a new kind of database brings others. The plan, with sources,
is [docs/plans/milestone-34.md](docs/plans/milestone-34.md).
### 2026-12-07 — Release 0.2.2 is planned

Two things go into the next patch. Linux binaries built against glibc
2.28 instead of 2.35, so that tablecli installs on RHEL 8 and 9, Amazon
Linux 2023, Debian 11 and Ubuntu 20.04: servers are where a terminal
program is used most, and this was put off at 0.2.0 and again at 0.2.1
because it changes how a release is built. It is tried first in a pull
request that builds every archive and publishes nothing. And on MySQL,
the row limit's own `SET` before a statement no longer comes between an
edit and the `SHOW WARNINGS` or `ROW_COUNT()` that asks about it. The
steps are in [docs/plans/release-0.2.2.md](docs/plans/release-0.2.2.md).

### 2026-12-06 — Release 0.2.1 is out

0.2.1 is published: binaries for five targets, the two installers and
the Homebrew formula, and `releases/latest` points at it. Every job of
the release build passed the first time.

Checked from what was published, not from the build: the README's
installer command in fresh Ubuntu 22.04 containers, x86_64 and arm64,
installs a `tablecli` that says 0.2.1 and runs SQL piped in against a
SQLite file. The macOS archive (Apple silicon), run from a scratch
directory with settings of its own, follows a key of two columns on a
SQLite file with both columns in the condition, and on a DuckDB file
with a copy of itself attached, through the plugin beside it, with each
column once; the 0.2.0 archive, given the same keys, repeats the
condition once per database. The formula's four checksums are those of
the release's archives. The Windows archive and the macOS one for Intel
were built and published but not run. The plan,
[docs/plans/release-0.2.1.md](docs/plans/release-0.2.1.md), is done.

### 2026-12-06 — Version 0.2.1

Milestone 32 is released as 0.2.1, as planned in
[docs/plans/release-0.2.1.md](docs/plans/release-0.2.1.md). A patch:
fixes and tests, and nothing a 0.2.0 user has (settings, saved
connections, state, plugins, saved diagrams) needs changing. The release
notes above are written from this log.

### 2026-12-06 — Release 0.2.1 is planned

Milestone 32 goes out as 0.2.1: a patch, since it is fixes and tests
around following keys and the diagram, and no saved file changed its
form. Support for older Linux, which the 0.2.0 plan left for 0.2.1, is
not in it: it changes how the release is built and its trial run has not
been done, and fixes that are ready do not wait for it. The steps are in
[docs/plans/release-0.2.1.md](docs/plans/release-0.2.1.md).

### 2026-12-05 — Milestone 32 is done

Following a key, the rows that reference a row and the diagram are
tested with keys of several columns and with tables of the same name in
different schemas or databases, on Postgres, MySQL and MariaDB, DuckDB,
SQLite and SQL Server, and the four faults found while trying them are
fixed. Tried again on the built program with both changes together: on
DuckDB with a copy of the database attached, `o` on a key of two columns
runs a condition of two parts, `O` opens that database's rows, and the
diagram of both databases lists each key's columns once; on Postgres and
MariaDB `O` lists `orders.customer_id` and `sales.orders.customer_id`,
and the header marks a key to another schema `→ crm.customers`.

One limit is left as it is: the header mark is cut to the width of its
column, so in a narrow column a mark with a schema shows less of the
table's name than before. The structure view has it in full.

### 2026-12-05 — Tests of `o` and `O` through the app, keys across schemas

Following a key and opening the rows that reference a row are now
tested end to end on Postgres and SQLite: the app driven by key
presses, checking the statement that is run and the rows that come
back. The fixtures have a key of two columns declared in another order
than the primary key it references, rows that share one column of that
key (so a condition on one column would bring back several), a row with
one key column NULL, and on Postgres a key into another schema with a
table of the same name beside the row's, and two same-named tables that
reference one row. Each test was checked against a deliberate break of
the jump (a key column dropped from the condition, the schema dropped
from the target) before it was trusted. With this, milestone 32's
tasks 32.1 to 32.3 and 32.5 are done.

### 2026-12-05 — Tests of the keys read on every database

What `table_info` and `referencing` read for keys of several columns and
across schemas had been tried by hand and had no test. Each database now
has one, on a fixture of the same shape: two schemas (two databases on
MySQL and MariaDB) that each hold `customers`, `orders` and `products`,
a key into the other one, and a key of two columns declared in another
order than the primary key it references. They check the key's columns
paired in order with the referenced ones, the referenced schema named
only when it is not the table's own, and the two same-named `orders`
tables that reference one `customers` told apart by their schema.
Postgres, MySQL (run on MariaDB in CI as well) and SQL Server read keys
across schemas; SQLite has no schemas, so its test covers `REFERENCES t`
without columns (the primary key in key order, not column order) and a
database attached with tables of the same names and other keys. Each
fails when a key's columns after the first, the referenced schema or
the referencing table's schema are dropped from what is read.
Milestone 32.5.

### 2026-12-05 — A key's mark in the header says which schema

The results header marked a key column `→ customers` even when the key
went to `crm.customers` and a `customers` table sat in the row's own
schema, so the mark pointed at the wrong table to the eye. It now reads
`→ crm.customers` when the referenced table is in another schema (or
database, on MySQL and MariaDB), as the structure view already wrote
it, and `→ customers` otherwise. Milestone 32.3.

### 2026-12-05 — The list of referencing rows says which schema

`O` on a row of `crm.customers` listed `orders.customer_id` twice, once
for `crm.orders` and once for `sales.orders`, with nothing to tell which
was which before opening one. An entry now names the schema (the
database on MySQL and MariaDB) when the referencing table is in another
than the row's own table: `orders.customer_id` and
`sales.orders.customer_id`. Entries for tables beside the row's read as
before, since that is the common case and the shorter label is enough
there. Milestone 32.2.

### 2026-12-05 — DuckDB reads a key once when another database is attached

With a second DuckDB database attached that has a schema and a table of
the same name, every column of a key came back once per database: `o`
ran `WHERE "region" = 'us' AND "region" = 'us' AND …`, the structure
listed a key's columns repeated, and `O` mixed in the other database's
keys. The `information_schema` queries joined their views on the
constraint's name and schema, which are unique within one catalog only.
They now match the catalog too, and the keys that reference a table are
limited to the table's own catalog. A database reached through ODBC or
a plugin whose `information_schema` lacks the catalog columns is asked
again the old way, so it keeps its keys. Milestone 32.1.

### 2026-12-05 — The diagram tells tables of the same name apart

A diagram of a whole MySQL or MariaDB connection drew the system
databases (160 tables on a small fixture), labelled `crm.customers` and
`sales.customers` both `customers`, and drew 2 of its 4 keys: a key to
another database was dropped, a key within one was linked to the first
table of that name in any database. The diagram knew a table's schema
only, and MySQL's databases are the level above, where it has no
schemas.

A diagram's table now knows its database as well as its schema, both
read from its place in the catalog. A system database is left out, as a
system schema is. A key links to the table of its name in the schema it
names, or, where databases hold tables directly (MySQL, MariaDB), in the
database it names; else beside the table holding it; never to a table of
that name elsewhere. Labels say what differs between the tables drawn:
the name alone in one schema of one database, `schema.table` across
schemas (as before: a Postgres diagram reads as it did),
`database.table` across MySQL databases and `database.schema.table`
across databases that hold schemas (DuckDB with a database attached,
SQL Server). Including the schema whenever the databases differ keeps a
label from reading as either level: `main.orders` could be a database
or a schema, `main.main.orders` cannot. `:erd` and the jumps find a
table by any of those names, so `:erd crm.customers+` works on MySQL as
on Postgres, and every label a diagram draws finds that table.

Mermaid text is read as before: a name's part before its last dot is
the table's schema. A label with a database reads back as a schema of
that longer name, which writes the same text again and links the same
tables, so nothing in the reader changed and diagrams saved by 0.2.0
open as they did. Tested on the model (links, labels, picks and the
round trip with same-named tables in two MySQL databases, two schemas,
and two databases with schemas) and on a real MySQL or MariaDB server
with two databases.

### 2026-12-05 — Milestone 32 is planned: keys across schemas

A reader asked for tests of the foreign-key jumps with keys of several
columns and with tables of the same name in different schemas. Before
writing them, the jumps were tried on Postgres, MySQL, MariaDB, DuckDB
and SQLite with such a fixture. `o` and `O` build the right statement
(every column of the key, the schema the key names) and had no test for
it. Four things around them are wrong: DuckDB reads each column of a key
several times when another database with the same tables is attached;
`O` lists two entries with the same name when two schemas have a table
of that name; the header marks a key to another schema as if it were to
the table beside it; and a diagram of a whole MySQL connection draws the
system databases, gives tables of the same name the same label and
links keys to the wrong one. The fixes and the tests are in
[docs/plans/milestone-32.md](docs/plans/milestone-32.md); schema diff
moves to milestone 33.

### 2026-12-04 — Release 0.2.0 is out

0.2.0 is published: binaries for five targets, the two installers and
the Homebrew formula, and `releases/latest` points at it. Every job of
the release build passed the first time.

Checked from what was published, not from the build: the README's
installer command in fresh Ubuntu 22.04 containers, x86_64 and arm64,
installs `tablecli` and `tablecli-duckdb`, which say 0.2.0 and run SQL
piped in against a SQLite file. The macOS archive (Apple silicon), run
from a scratch directory with settings of its own, opens a SQLite file,
runs a DuckDB file through the plugin beside it, shows an analyzed plan
from a MariaDB 11.4 server as a tree and leaves on a second `Ctrl+C`.
The formula's four checksums are those of the release's archives. The
Windows archive and the macOS one for Intel were built and published
but not run. The plan,
[docs/plans/release-0.2.0.md](docs/plans/release-0.2.0.md), is done.

### 2026-12-04 — Version 0.2.0

Milestones 28 to 31 are released as 0.2.0, as planned in
[docs/plans/release-0.2.0.md](docs/plans/release-0.2.0.md). A minor
version: features were added and nothing a 0.1.0 user has (settings,
saved connections, state, plugins) needs changing. The release notes
above are written from this log.

### 2026-12-04 — Release 0.2.0 is planned

Milestones 28 to 31 go out as 0.2.0: a minor version, since features
were added and the settings files, the plugin protocol and the state
database stayed compatible. That was tried, not assumed: tabs saved by
0.1.0 open in this build, and tabs saved by this build (a diagram at
two steps, a chart, a dashboard) open in 0.1.0 without an error.
Support for older Linux is left for 0.2.1, because it changes how the
release is built and deserves a trial run of its own. The steps are in
[docs/plans/release-0.2.0.md](docs/plans/release-0.2.0.md).

### 2026-12-04 — Captured plans keep their line endings on Windows

The Windows CI job failed on `clickhouse_plans_are_shown_as_they_came`:
the captured plan was checked out with CRLF line endings there, and the
test compares the reader's text with the file byte for byte. A
`.gitattributes` rule keeps the files under `explain/*_plans/` with the
line endings they were committed with, on every platform.

### 2026-12-04 — The MySQL TLS test waits for the server to count the refused attempt

`prefer_reports_tls_and_never_retries_after_an_auth_error` failed in two
CI runs of the day with "one attempt, no plain-text retry: left 0, right
1". It reads the server's `Aborted_connects` right after a refused
connection, and the server counts the attempt a moment after it has
answered it. The test now waits for the count to move, then half a
second more, so that a second attempt would be counted too, and asserts
exactly one as before. The other failure in those runs, "Text file
busy" in a plugin test, is the race milestone 31.2 closed.

### 2026-12-04 — Milestone 31 is done, with a recording of the plan view

`Ctrl+C` asks to quit; the tests that failed once in a while pass every
time, and the load that found them also found tablecli spinning on a
closed terminal; MariaDB's plans are a tree; and the plan view is tested
on every database against plans taken from real servers. Each was
checked by using it: `Ctrl+C` from every pane and during a statement,
plans on MariaDB 10.11 and 11.8 and on Postgres at 80 columns and wide,
the terminal closed and the external editor visited some hundred times.
The README gains a recording of the plan view
(`docs/demo/explain.tape`): a join of three tables on Postgres,
estimated, then analysed. One thing is left for later and is in the
backlog: Postgres charges an uncorrelated subquery's time to the step
that first uses its result, so that step can carry the mark.

### 2026-12-04 — Milestone 31.2 is done: tests that failed once in a while

The three failures seen once each are explained and fixed, with three
more that the same loads turned up; the entries below say what and why.
The workspace's tests passed five times in a row on a loaded machine
(busy loops beside them, database containers running). The plan asked
for twenty; it is five because a pass of the full suite takes six to
thirteen minutes under that load, and the loop had to start again twice
after the fixes it showed. See
[docs/plans/milestone-31.md](docs/plans/milestone-31.md).

### 2026-12-04 — The terminal is asked about its keyboard once, not again after the editor

At start tablecli asks the terminal whether it reports keys with the
kitty protocol, and it asked again each time it came back from the
external editor or from `Ctrl+Z`. The answer cannot have changed. On a
terminal that never answers, the second question waited its two seconds:
nothing was drawn meanwhile, and since the terminal was being read
outside the event loop, one closed in those two seconds left tablecli
reading end-of-file at full CPU, deaf to the signal. (Before the input
was read on a task of its own, as the entry below describes, the second
question came back at once on such a terminal; why was not looked into
further.) The answer from the start is now kept and used. Found by going
to the editor and back in a terminal that answers nothing; a test counts
the questions.

### 2026-12-04 — SQL Server's test container is ready once its recovery is complete

In a run of the whole suite under load, a SQL Server test failed after
`eventually` had tried to connect for three minutes, 706 times. The
container logs "SQL Server is now ready for client connections" before
it has upgraded its system databases, and until they are, `sa` can't log
in ("An error occurred while evaluating the password" in the server's
log): a few seconds usually, far longer when the amd64 image is emulated
on a busy machine. The container now also waits for "Recovery is
complete", which the server logs once that work is done, within the ten
minutes it already allowed for starting; `eventually` keeps covering the
moment between the log line and the first login.

### 2026-12-04 — Tests wait up to three minutes for a database container to answer

Two MySQL tests failed on a loaded machine (the whole suite and its
containers running at once) with "the test server did not accept
connections": the container had logged that it was ready, but did not
accept connections within the 30 s that `eventually` in `tablecli-testdb`
allowed. Passing alone afterwards, they had waited for the clock, not for
the server. The wait is still about the server answering (a connection,
retried every 250 ms, that ends the wait as soon as it succeeds), with a
deadline of three minutes (`tablecli_testdb::SERVER_WAIT`), and the panic
now says how long it waited and how many tries it made, with the last
error. The binary's tests that wait for a server the same way (through
`tablecli -e "select 1"`) use the same deadline.

### 2026-12-04 — A closed terminal ends tablecli with `SIGHUP`, never an error or a hang

Closing the terminal's window sends `SIGHUP`, and tablecli ends the way
quitting does, with status 129 as a shell expects. Running the signal
tests under load found two ways that went wrong, both in tablecli itself:

- **Status 1 instead of 129.** A failed read of the terminal waited for
  the signal, 200 ms, but a failed write did not wait at all. When the
  window closed while tablecli was still busy with keys typed just
  before, the next frame failed first and tablecli ended with an error.
  A failed frame now waits for the signal as a failed read does, and
  both wait up to 5 s: the signal ends the wait as soon as it is handled,
  and the limit is reached only when none comes (`SIGHUP` ignored, as
  under `nohup`), with the terminal gone and nobody waiting. A new test
  closes the terminal at once after typing a long text; it failed ten
  runs out of ten before.
- **A hang at full CPU.** Once the terminal is closed, reading it gives
  end-of-file, and crossterm's reader (0.29) reads again and again inside
  one poll, without returning. Most of the time crossterm's own helper
  thread was the one caught in that loop, and tablecli still saw the
  signal; now and then the event loop was, and tablecli never saw it (3 to 5
  runs in 80 of the closed-terminal test under load, stopped by the
  test's 30 s limit). The terminal's input is now read on a task of its
  own and handed to the loop through a channel, so the loop always sees
  the signal. Dropping the input (for the external editor, or `Ctrl+Z`)
  still stops crossterm's reading at once, so the editor gets every key.

The tabs were saved in every case where the loop ended.

### 2026-12-04 — The signal tests wait for what they test, not for the clock

Three tests of `tests/signals.rs` had failed once on a loaded machine and
passed alone. With the test binary run sixteen times at once beside
two dozen busy loops, nearly every run failed. The tests drive tablecli
in a pseudo-terminal from a Python script, and that script slept fixed
times that assumed a quick machine:

- The external editor's tests opened the editor and sent `SIGTERM` three
  seconds later, whether the editor had started or not (it had not, under
  load: "the editor ran" failed). The signal now waits for the file the
  editor writes when it starts. The test where the editor sends `Ctrl+C`
  writes its file after the signal, and also waits until tablecli has
  drawn its screen again, so that tablecli has lived through the `SIGINT`
  before `SIGTERM` comes. The test that tablecli doesn't wait for an
  editor that stays open measures from the editor's start instead of the
  test's (still well under the two minutes the editor would wait).
- The tests that tablecli saves the tab it was typing into sent the
  signal 0.3 s after the keys, and found only part of the text saved.
  The script now types `Esc` after the text and waits until the status
  bar says `NORMAL`: keys are handled in order, so the text has been
  handled too. Keys are typed in pieces, with tablecli's output read in
  between, so that a long text can't fill the terminal's small input
  buffer while tablecli waits for its output to be read.
- The job-control tests (`Ctrl+Z`, `bg`, `fg`, `kill %1`) slept after
  each step; they now wait for the shell's prompt or tablecli's screen,
  and ask `jobs` again until the shell has noticed the job's end.

Deadlines stay, generous ones (a minute), so that a broken tablecli fails
the test instead of hanging it. No assertion was removed.

### 2026-12-04 — Tests write the programs they run without the "Text file busy" race

A test of the plugin host failed once in CI with `cannot start: Text file
busy (os error 26)`. The test writes a shell script and runs it. While
the file is open for writing in the test process, another test's thread
may start a process: the child gets a copy of every descriptor, that one
included, and holds it until its `exec` closes it. Linux refuses to run a
file that any process has open for writing, so the start fails, once in
a while (about one run in 160 of the plugin crate's tests in a Linux
container, one in 17 with a thread starting processes beside the test).
macOS does not refuse, which is why it was seen only in CI.

Every test that writes an executable and then runs it had the race: the
plugin host's, the external editor's, the binary's plugin and signal
tests. They now write through one helper, `write_executable` in
`tablecli-testdb`, which writes the file from a short-lived `sh` instead
of the test process. The descriptor never exists in the test process, so
no other thread can hand it on, whoever starts the file afterwards: the
test itself or tablecli started by the test, where retrying on "text file
busy" in the test would not help. `tablecli-plugin` takes `tablecli-testdb`
as a dev-dependency for it.

The product is left alone: tablecli never runs a file it has just
written. It starts plugins and editors that are already on disk, and the
files it writes (the external editor's temporary file, its state) are
not run.
### 2026-12-04 — An error keeps most of the status bar

A test that looks at an 80-column screen after `X` on a statement the
server refuses found the error cut after a few words ("relation
"ordres" doe"): the status keeps at most 55% of the bar, the key hints
the rest. An error now keeps up to 80%, the hints that don't fit
dropped down to the last one, since the error is what must be read; a
message that is not an error keeps 55% as before. And a plan's error is
put on one line: a server's error can carry its detail on lines of
their own, which the one-line status bar can't show.

### 2026-12-04 — `1 row`, not `1 rows`, in every plan

The plan trees with figures (Postgres, MariaDB, SQL Server) wrote
`1 rows` and `~1 rows`; they now write `1 row`, and `1 worker` for
a `Gather` with one. Any other count, fractions included (`0.5 rows`,
an average over loops), stays plural.

### 2026-12-04 — A long step of a plan wraps under itself

The plan overlay wrapped its text at the overlay's width like any text:
a step wider than the overlay went on from the left margin, through the
tree's lines, so the shape was lost exactly where plans are widest. A
plan is now drawn as one: the part of a step that goes over continues
under the step's own text, with the vertical lines of the levels above
carried down beside it, and it breaks between figures (after a ` · `,
or between a step's name and its figures) before it breaks at a space,
and inside a word only when nothing else fits. The mark of the heaviest
step stays on its first line. MySQL's tree wraps under its arrow and
ClickHouse's under its indentation; DuckDB's boxes and a plugin's plan
are drawn as before, as text. Only the rows in view are built, so a
plan of thousands of steps scrolls as quickly as a short one, and a
tree too deep to leave room for its text wraps from the margin. What
`c` copies is unchanged: one line a step. The other text overlays (a
cell, a row, a definition) are drawn as before.

### 2026-12-04 — The plan view tested on every database

Only MariaDB's plans were tested against what real servers send. Now
every reader is: plans captured from Postgres 15 and 19 (32 each, every
kind of step the reader knows, estimated and analysed), SQLite 3.54,
SQL Server 2022, MySQL 8.4, DuckDB and ClickHouse 25.8 are kept beside
the code with the whole tree expected for each, so a change to the
drawing that breaks one says so. Those that are shown as they come
(MySQL's, DuckDB's and ClickHouse's own trees) are checked to be shown
exactly so. The tests against live servers now ask each for a join and a
sort, estimated and analysed, and check the tree's shape, labels and
figures, so a server version that changes its plan format fails there
first. And the way through the application is tested: `X` and
`:explain` explain the statement under the cursor or the selection's
first, `:explain analyze` of a write is refused on every database with
nothing sent, a missing connection or statement and a server's error are
said, and a plan opens the overlay with its title and copies as text.
Hostile plans are in their own entry above.

### 2026-12-04 — Plans no server should send: errors, not crashes

Tests that feed every plan reader what no server should send found
three ways to crash or garble the plan view. SQLite's rows name each
step's parent: rows of another shape read as steps whose parent was
themselves, and the tree went on until the stack overflowed. Such rows
are now an error ("not a SQLite query plan"), a step that is its own
ancestor is drawn once, and a tree deeper than 1,000 levels is
refused; the rows are grouped by parent first, so 5,000 steps take no
longer than they should. SQL Server's plan is read without recursion,
but the steps built from it are not: a document nested past about 600
operators is now refused instead of overflowing the stack of the
thread reading it. And names and conditions from Postgres, SQLite and
SQL Server plans went into the tree as they came: a line break split
a step over two lines, as MariaDB's reader already prevented. Control
characters are now drawn as visible symbols in every tree. A Postgres
`Plan` that is not an object is an error, and what in a list of steps
is not a step is left out.

### 2026-12-04 — `:explain analyze` on ClickHouse says it has none

ClickHouse's `EXPLAIN` has no `ANALYZE`: `:explain analyze` sent
`EXPLAIN ANALYZE …` and showed the server's syntax error. It is now
refused before anything is sent, with "ClickHouse has no EXPLAIN
ANALYZE", as SQLite's is. A test against ClickHouse 25.8 checks the
plan drawn as it comes and that the server still refuses the form, so
a version that learns it is noticed.

### 2026-12-04 — SQL Server actual plans mark the step that took the most time

An actual plan (`:explain analyze`) showed each operator's time but
marked the step with the highest estimated cost, so on plans taken from
SQL Server 2022 the mark could sit on a step that took a fraction of
the time of another. It now marks by time, as Postgres and MariaDB
plans do: an operator in row mode gives its time with the operators
below it, which are taken away, and one in batch mode gives its own
alone. When nothing took a millisecond, the cost decides as before.

### 2026-12-04 — Postgres plans: steps named as Postgres names them, loops and subplans counted

Plans taken from Postgres 15 and 19, kept beside the code with the tree
expected for each, showed where the reader was wrong. An `Aggregate`
whose strategy is hashed is now `HashAggregate`, as in Postgres's own
text output, with `Partial` and `Finalize`, `Parallel Seq Scan`, `Update
on orders` (not `ModifyTable`), `CTE Scan on big b` and `Function Scan
on generate_series g`; a `Gather` says how many workers it had, and
`Group Key` is shown. A subplan is named (`InitPlan 1`, `SubPlan 1`,
`CTE big`): without that it looked like an input of the step it hangs
under. An analysed step that never ran says `never executed` instead of
`0.00 ms · 0 rows`, and a step run more than once shows its loops: the
rows are those of one loop, as Postgres gives them. Which step is marked
as doing the most work was wrong in three cases. Under a `Gather` the
workers run their loops side by side, so a step's time is its loops'
divided among them, not added up. A CTE runs when its `CTE Scan` reads
it, so its time is taken from that scan's and not from the step it
hangs under. And in an estimated plan the inner side of a nested loop
runs once per outer row, a subplan once per row of its step: their cost
is counted that many times (shown as `~3 loops`), so the estimate marks
the same step the analysed plan does.

### 2026-12-04 — Milestone 31 gains the plan view's tests, wrapping and a recording

The plan tree is what readers ask about, and only MariaDB's reader is
tested against plans from real servers. Task 31.4 gives every database
the same (captured plans with the whole tree expected, the way through
the application, hostile input), makes a long step wrap under itself
instead of through the tree's lines, and adds a recording of the plan
view to the README:
[docs/plans/milestone-31.md](docs/plans/milestone-31.md).

### 2026-12-04 — A plan's small words on MariaDB: no table, and a sort's limit

Two things read badly once plans were tried on real servers. A
statement that reads no table (`select 1`, a `WHERE` that can never be
true) was drawn as `table (message No tables used)`: the server's reason
is now the step, `No tables used`. And the limit a sort was cut to was
shown under the member's name, `r_limit 10`: it is `limit 10`.

### 2026-12-04 — On MariaDB, a plan that fails says what is wrong with the statement

A plan is first asked for in the form MySQL has (`FORMAT=TREE`), which
MariaDB refuses, and then in MariaDB's. When the second failed too, the
first error was the one shown: a mistyped table name on MariaDB
answered `Unknown EXPLAIN/ANALYZE format name: 'TREE'`, which says
nothing about the statement. That was so before the tree. On MariaDB
the error shown is now the second one (`Table 'shop.ordrs' doesn't
exist`); on MySQL it stays the first, which there is the statement's
own. The database test asks both for the plan of a missing table.

### 2026-12-04 — MariaDB plans are a tree

A reader of the announcement asked whether the plan view reads
MariaDB's `FORMAT=JSON`. It does now: `X` / `:explain` on MariaDB draws
the same tree as on Postgres, with each table's access in words and
MariaDB's own term beside it (`full table scan (ALL)`, `index lookup
(ref)`), since that term is what the manual and every answer on the web
use. Estimated plans show rows, the filtered share and, from 11.0, the
cost; `:explain analyze` (`ANALYZE FORMAT=JSON`) shows the rows, loops
and time that happened next to the estimate. The step doing the most
work is marked by its time, else its cost, else the rows it is expected
to read. Built from what 10.6, 10.11, 11.4 and 13.1 write, which differ:
10.6 repeats a `"table"` member for each table of a join, so the JSON is
read keeping repeated members instead of through `serde_json::Value`,
which keeps only the last. A member not known becomes a step or a figure
under its own name, so a newer server's plan still reads; JSON of
another shape is shown indented, as before. Names and conditions from
the plan have their control characters replaced, so none reaches the
terminal. MySQL is unchanged. Details in
[docs/plans/milestone-31.md](docs/plans/milestone-31.md).

### 2026-12-04 — A plan whose top step has one step under it is indented

The plan tree drew every step without a branch as long as each had a
single step under it, from the top down: a `Limit` over a `Sort` over a
scan came out as three lines at the same depth, as if they were side by
side. Only the step at the very top goes without a branch now; the
steps under it are drawn as its children, whatever their number. Found
while making MariaDB's plans into trees, where a query block over a
sort over a temporary table is the common case.

### 2026-12-04 — A character typed with AltGr on Windows is the character alone

The Windows console reports AltGr as Ctrl and Alt both held, and the
terminal library passes that on: `@`, `{`, `[`, `\` or `€` on most
European keyboards arrive as Ctrl+Alt chords. The editor does not type
a chord, so those characters could not be written there or in a form's
field; and with a single-letter command now being the letter alone
(below), `[` `]` for tabs and `{` `}` for column widths would have
stopped working on such keyboards. On Windows, a character that is not
an ASCII letter or digit and comes with both Ctrl and Alt is now read
as the character alone: with both held it can only have come from
AltGr. Ctrl+Alt with a letter or a digit stays a chord. Reasoned from
how the console and the library report the key and tested as a
function; not yet tried on a Windows machine with such a keyboard.

### 2026-12-04 — `Ctrl+C` pressed again after cancelling asks nothing

Found by using the change below: `Ctrl+C` pressed three times to cancel
a slow statement, as one does, cancelled it with the first, asked to
quit with the second and answered yes with the third. That is the loss
the question was there to prevent. For one second after `Ctrl+C`
cancelled a statement, the same key asks nothing, and each press in
that second starts it again, so the key has to rest before it means
"quit".

### 2026-12-04 — `Ctrl+C` asks to quit, and twice leaves

Someone who presses `Ctrl+C` to leave, as in most terminal programs, got
the connections list, or nothing visible while typing. Now, with no
statement running (which it still cancels, whatever it is bound to) and
no dialog open, `Ctrl+C` copies where there is something to copy (text
selected in the editor, in either key preset; the cell or the catalog
name under the modeless preset's copy keys) and otherwise asks the
question `q` asks, which says what would be lost. A second `Ctrl+C`
answers yes, so pressing it twice always leaves, from any pane and mode,
the first screen included. It asks rather than quits at once because a
statement that ends a moment before the key arrives must not take the
session and an open transaction with it. A user's own `ctrl+c` in
`[keys]` wins over copying and quitting. In other questions `Ctrl+C` is
a no, as before, and the connections list still closes on it. A
`SIGINT` sent from outside still ends tablecli at once. The hint bar,
the `?` menu and `docs/usage.md` say so.

### 2026-12-04 — A single-letter command is the letter alone

In NORMAL mode the commands shared by every pane (`c` connections, `t`
new tab, `n` new connection, `q` quit, …) and the panes' own letters
looked at the key and not at its modifiers, so `Ctrl+C` opened the
connections list, `Ctrl+T` a tab, `Alt+C` the connections too, and in
the editor `Ctrl+R` ran the statement, `Ctrl+U` undid, `Ctrl+V` opened
`$EDITOR`; in the catalog `Ctrl+X` disconnected, in the results
`Ctrl+E` edited a cell. Nobody asked for those: they were the letter
read with Ctrl or Alt ignored. Now a character typed with Ctrl, Alt or
⌘ held reaches the panes and the shared commands only when the pane
names that chord: `Ctrl+D` / `Ctrl+U` page in the catalog and the
results, as before. A chord nothing binds does nothing. Shift still
counts as part of an upper-case letter (`H`, `W`). Keys read before
NORMAL mode (`Ctrl+S`, `Ctrl+O`, `Ctrl+Q`, `Ctrl+Z`, `Alt+1`…`3`, ⌘
shortcuts, the user's `[keys]` and the modeless preset) are unchanged.

### 2026-12-04 — Milestone 31 gains MariaDB plans as a tree

A reader of the announcement asked whether the plan view reads
MariaDB's `FORMAT=JSON`. It shows that JSON indented, where Postgres,
SQLite and SQL Server get a tree with the heaviest step marked. Most
tools that support several databases stop at browsing tables on MySQL
and MariaDB, so a readable plan there is worth having before the
release: task 31.3 in
[docs/plans/milestone-31.md](docs/plans/milestone-31.md).

### 2026-12-04 — Milestone 31 is planned: Ctrl+C, and tests that fail once in a while

Two things stand between `main` and a release. `Ctrl+C` with nothing
running opened the connections list: the commands shared by every pane
read the letter without its modifiers, so `Ctrl+C` was `c`. It will ask
to quit, as `q` does, and a second one will answer yes; asking first,
because the same key cancels a statement and must not end the program
when the statement finished a moment earlier. And one CI run failed on a
test that runs a script it has just written (`Text file busy`), which is
a race every such test has. The plan is
[docs/plans/milestone-31.md](docs/plans/milestone-31.md); schema diff
moves to milestone 32.

### 2026-12-04 — Milestone 30 is done

The first reader's points are in: the grid's columns use the width
there is, the diagram has a row in the catalog and an entry in a table's
menu, it draws at three levels of detail, and it can be read around one
table and walked from table to table; SQL piped in runs. Each was
checked by using it, with the mouse where the plan asked for it: a
62-table schema opens at its keys and is walked from a table to its
neighbours and back without a question to the database. The main
recording still shows what the diagram is, so it stays as it is.

### 2026-12-04 — SQL piped in runs, and tablecli never sits on a pipe

`echo "select 0" | tablecli` was reported as "appeared to crash": the
interface started with a pipe on standard input, from which no key can
come, and sat on an empty full screen until killed. With the output
redirected instead (`tablecli db > out.txt`) it ended on `Device not
configured (os error 6)`.

- **Standard input that isn't a terminal is SQL to run**, as in other
  database consoles: `echo "select 1" | tablecli db` and `tablecli db <
  file.sql` do what `-e -` does, `-f -` reads standard input too, and
  `--format` applies. Why not start the interface on the terminal behind
  the pipe: what is piped in would be thrown away, which is never what
  was meant.
- **Without a target** it says it took standard input for SQL and what it
  needs. **With nothing there** (a launcher that gives no terminal, an
  empty pipe) it runs nothing and ends with success; it explains only
  when its output is a terminal, so an empty pipe in a script is as
  silent as it is elsewhere.
- **The interface with its output redirected** says it needs a terminal
  and how to run SQL without one.

Read-only mode, the timeout and the exit codes are those of `-e`. Tests
run the binary on a pipe (they fail without the change); the cases that
need a real terminal on one side were checked by hand. Recorded as task
30.6 of [milestone 30](docs/plans/milestone-30.md).

### 2026-12-03 — `F` fits one column

When the columns do not all fit, none gets spare room, and a long value
stays cut at 40 cells. `F` in the results pane sizes the cursor's column
to its widest value (among the same 1,000 rows and the rows on screen
that size every column, so a large result is not walked for it), at most
the pane's width; the others scroll. `F` again gives it back its
automatic width. Like the automatic widths, the fitted width is worked
out at each render, so it follows the pane rather than being a number
stored once. A width set by hand with `{` `}` is let go by `F`, and
`{` `}` on a fitted column start from its width and set it by hand.
It is in the `?` menu, the hint bar (`Fit`) and `[keys]` as
`fit_column`. `F` is free in the results pane, on a dashboard's grid and
among the global keys in both presets (a test checks the tables); in the
editor it formats SQL, which is another pane. This finishes milestone
30.1.

### 2026-12-03 — The grid's columns use the width there is

A column was as wide as its widest value among the first 1,000 rows, at
most 40 cells, whatever the pane: a 64-character value was cut at 40
with half the pane empty beside it. Now, when the columns shown take
less than the pane, the room left goes to the columns whose values are
cut, each up to its widest value (milestone 30.1):

- **The least-cut first.** The room goes first to the column that needs
  the fewest cells to be whole, then the next; what is left when one
  cannot be made whole goes to it. Sharing the room evenly would leave
  every long column a little less cut and none of them readable; this
  order makes as many columns whole as the room allows, which is what
  a cut column costs the reader (a value that cannot be read without
  opening it).
- **Derived, not remembered.** The widths drawn are worked out at each
  render from the columns' natural widths (unchanged: the header and
  values, capped at 40) and the pane's width, and never written back,
  so a narrower pane (a resize, the catalog shown again, the zoom left)
  gives exactly the old widths back. With more columns than fit, nothing
  changes: the cap stays and the grid scrolls sideways. The horizontal
  scroll, mouse hits, the header, range selection and the scrollbar all
  use the widths drawn. When every column fits, none stays scrolled off
  to the left (a pane made wider used to keep them hidden).
- **A column sized by hand stays as set**, and `{` `}` now start from
  the width drawn rather than the natural one.
- **What it costs.** A value is measured as drawn (display width, wide
  characters as two cells, control characters as the one cell they are
  drawn as), and only as far as the widest pane seen: a 10,000-character
  value costs no more than the pane's width, and text of zero-width
  characters is cut short as well. Values are measured into a writer
  that stops early, so none is turned into a whole string to be
  measured. The measures are kept with the result: a frame measures
  nothing again; new rows of the 1,000-row sample are measured once
  as they arrive, a narrower pane measures nothing, a wider one only
  the columns cut at the old width, and the rows on screen past the
  sample once for each scroll position and change of the rows (they used
  to be measured on every frame). The incremental measure is kept by row count rather than by
  the rows' version counter, which also changes on edits and sorts and
  would have measured the whole sample again for each streamed batch.

### 2026-12-03 — The diagram's docs: where it is, its levels, around a table

`docs/usage.md` describes the Diagram row under a connection, `a` and
Diagram around this table in the catalog, `:erd name++`, the first row's
labels (detail, around, back and forward), the jump mark and its key,
what is saved with a tab, and that jumps ask the database nothing. The
README's diagram entry says it is a row in the catalog and is read
around a table; the feature checklist lists the diagram. The grid's
widths (the rest of milestone 30's docs) follow with that change.

### 2026-12-03 — A table and what is around it, and jumps from table to table

A diagram of a large schema is now read around a table. `:erd orders+`,
the catalog's `a` and Diagram around this table draw a table with what
is one step away; its first row says where the diagram is and offers
the rest, each a click away:

- **`Around orders: 1 step ▾`** (or `s`): 1 step, 2 steps, or the whole
  diagram. From the whole diagram, 1 or 2 steps go around the outlined
  table.
- **The centre stands out**: outlined, its frame in the key colour, and
  the view starts on it. A table without any foreign key, either way,
  draws alone and says so.
- **Jump**: a click on the `◎` mark on any other box's top border, or `a`
  on the outlined table, redraws the diagram around that table at the
  same number of steps. A double-click on the name was the other way
  the plan allowed; it cannot be told apart from opening the rows at the
  Names level, where a box is only its name, so `Enter` and a
  double-click on a box keep opening the rows, and the jump has a mark
  of its own that works with the mouse alone.
- **`‹ Back` and `Forward ›`** (or `b` and `f`) return to the previous
  centre with its place and level of detail; leaving the centre for the
  whole diagram is a step back too. The history is not saved; the centre
  and the steps are, as the tab's table pick.

No more questions to the database than before: a diagram of a whole
database, or one opened around a table, holds every table's keys
(`erd::read`), and a jump, a change of steps, back and forward draw from
them without a query (a test counts what the connection is asked over a
walk of five jumps and back). A diagram of named tables without `+`
reads them once, at its first jump. The editor follows what is drawn, as
the full Mermaid text of it; text written by hand stays as written.

### 2026-12-03 — A diagram at three levels of detail

A box listed a table's columns (up to 24); on a small screen a schema
was mostly scrolling. The diagram's first row now has a label,
`Detail: columns ▾`, a click (or `d`) away from three levels: **columns**
(as before), **keys** (the name, the primary key and the foreign key
columns) and **names** (the name alone, in a box of three rows). The
same layout places the smaller boxes, so the lines between tables do not
change; it is done again at each level, so a schema that scrolled may
fit whole at names. The outlined table stays outlined and in view (or,
without one, the table nearest the middle of the view stays there).

A diagram of more than 40 tables opens at keys and says so on its first
row and in the status bar, with how to change it. The level is saved
with the tab, as an optional field written only when it isn't the level
the diagram opens at; a tab saved by 0.1.0, without it, restores at that
level. The Mermaid text in the editor stays the full diagram, whatever
the level: it is what goes into documents.

The chart's first-row labels and their lists (milestone 29) moved into
`ui/labels.rs`, which both views now draw with, so the diagram's labels
look and behave as the chart's do rather than as a copy of them.

### 2026-12-03 — `:erd orders++`: steps around a table, as a number

`:erd orders+` drew `orders` with the tables it references and those
referencing it; `orders++` now takes the tables linked to those too,
and each further `+` one more step (following foreign keys either way,
stopping where nothing new is reached). A pick holds a number of steps
rather than a yes or no, so that a third step, or a list offering it, is
no rewrite.

The selection is a pure function of every table's keys
(`Diagram::pick`), and `erd::read` returns those keys with the tables to
draw whenever it had to read them (all the tables, or every table to
find what is around one): a diagram redrawn around another table of
them asks the database nothing. A name matching tables that differ only
in case keeps the one spelt the same, and a table whose own name holds a
dot is found by it.

A tab saves the steps beside `neighbours`, written only past one: a tab
saved with one step reads as 0.1.0 wrote it, and 0.1.0 reads a tab saved
with two steps as one step around the same table.

### 2026-12-03 — The diagram is on screen: a catalog row and a table's menu

The diagram took a moment to find: it was in the actions menu of a
connection, database or schema, and behind `:erd`. Now:

- A **Diagram** row under each connection whose tables have keys, after
  Dashboard, opens like a table (`Enter`, a double-click): all of the
  connection's tables. Opened again it shows the tab it opened. It uses
  the Dashboard row's mechanism (`catalog_rows.rs`): one place puts the
  application's rows first under a connection, says which row a path is
  and opens it.
- A table's actions menu has **Diagram around this table**: the table
  with the tables it references and those referencing it (`name+`).
  `a` in the catalog does the same on a table, and draws all of a
  connection, database or schema; the hint bar offers it whenever the
  selection can be drawn. The structure page (`I`) says how.
- The `?` menu and the command palette name it as a newcomer would look
  for it: diagram, ERD, relationships.

"Where the adapter can draw one" is a new capability,
`Capabilities::diagram`, rather than `ddl`, which the menu entry checked
until now and which is true for DynamoDB, whose objects have no keys to
draw. It is off for DynamoDB, Files and S3, and ODBC (which had no
entry before either). ClickHouse keeps its diagram (boxes without lines:
it has no foreign keys). Plugins say it with `capabilities.diagram`; one
that doesn't follows `ddl`, so no plugin loses what it had. A database
or schema keeps its menu entry; a row under every schema would be noise
on a server with fifty of them.

### 2026-12-03 — A plan from the first feedback: the diagram and the grid's widths

Milestone 30 is planned ([the plan](docs/plans/milestone-30.md)), from
what a reader of the announcement wrote the day the dashboard landed:
the diagram is the feature they liked most and the one they had to look
for; it should condense, and show a table with what is around it and let
one jump from table to table; and wide columns are cut in the results
pane with room to spare beside them. Three decisions:

- **Spare width goes to the columns that are cut**, worked out from the
  pane at hand and given back when it narrows, so nothing has to be set
  and nothing is remembered wrongly. The cap of 40 cells stays where
  columns do not all fit.
- **A diagram is read around a table.** `name+` existed; it becomes the
  way through a large schema, with two steps, a jump to any table shown
  and a way back. A diagram of sixty tables at once is a picture nobody
  reads.
- **Font size, fonts**: not planned. They are the terminal's.

The schema diff becomes milestone 31.

### 2026-12-03 — The dashboard in the README, with a recording

The README's feature list has the dashboard, and under it
`docs/demo/dashboard.gif` (2 MB): the overview with its figures over
time, Sessions, a blocked query freed from the Locks page, Tables,
Indexes, Queries and Maintenance, on Postgres. It is recorded from
`docs/demo/dashboard.tape` against a throwaway server that
`docs/demo/make-demo-pg.sh` starts in a container, with a small load and
one session waiting for another's lock, so the pages have something to
show; the server has no password and listens on this machine only. With
this, milestone 28 is done, and milestone 29 with it.

### 2026-12-03 — SQLite's tables by size: a share of the file to one decimal

The Tables page of the SQLite dashboard showed each table's share of the
file as the division gave it (`39.285714285714285`). It is rounded to
one decimal in the query: the figure is there to compare tables at a
glance, and the digits after the first say nothing at that size. Found
by looking at the page; the test of the page now checks it.

### 2026-12-03 — The dashboard's figures over time

The overview keeps the readings it takes while it is shown, the last
ten minutes at most, in memory only and per dashboard tab, and draws a
small line beside each counter (its rate between readings, never its
count) and each figure with a maximum (up to that maximum); plain facts
get none (milestone 29.6). It starts empty when the dashboard is opened
or restored, records nothing while the page isn't shown, and reads
nothing to fill it. Readings more than three repeats apart, or across
the page not being shown, are a gap, and so is a value that isn't a
number. The line is drawn as the charts draw theirs (Braille dots on a
canvas), not with ratatui's `Sparkline`, whose bars can't leave a gap.
The figures win the room: lines take a column's spare width only when
the figures still fit the rows there are, so at 80 × 24 there are none,
and a wide pane gives them up to 48 columns. Fewer than two readings
draw nothing.

### 2026-12-03 — A maintenance list with nothing to offer says so as a sentence

In read-only mode (or with no action for the object), the maintenance
list showed why as entry `1`, with `<enter> choose`, as if it could be
picked. It is now a sentence in the popup, with only `<esc> close`, and
nothing in it takes a click.

### 2026-12-03 — Wrapped lines keep their indent on the Maintenance page

Under each action's name on the dashboard's Maintenance page, its
description, what it locks and its statement are indented; a line that
wrapped lost the indent, because the indent was part of the text being
wrapped. Each is now wrapped to the width left after the indent and
every line indented.

### 2026-12-03 — A table's action names the table in its question

The confirmation of a table's or a materialized view's maintenance
action asked `Vacuum on <connection>?`, and only the statement below
said which table. It now asks `Vacuum “orders” on <connection>?`: the
action, the object as the catalog names it, then the connection. An
action on the database asks as before; its description names the
database.

### 2026-12-03 — The dashboard's strip hides a page only when it must

The strip kept room for a "N ›" marker after every label, even when the
labels left would all have fit: in a 96-column pane it showed seven of
Postgres' pages and hid Maintenance, the page people come for, behind
"1 ›", with empty room before the refresh. A tab strip now keeps room
for a marker only when what is left doesn't fit (and starts from the
first tab whenever all fit), and the dashboard's repeat switch reads
`○ 5 s` rather than `○ every 5 s` when the pages need its room. At the
pane width of an 80-column terminal pages still hide, counted right.

### 2026-12-03 — The new dashboards in the docs

`docs/usage.md` lists the pages of the MySQL and MariaDB, SQLite,
DuckDB and Files dashboards, what each says when a privilege or the
performance schema is missing, and their maintenance actions;
`docs/adapters.md` what these adapters taught: ask on a session that
isn't the user's, probe a privilege by reading what needs it, answer
from a blocking driver's worker thread, and mark as outside a
transaction also what would commit one.

### 2026-12-03 — MySQL, MariaDB, SQLite and DuckDB: maintenance that runs

With actions now run from the app (28.5), the maintenance entries of
the three adapters take its scopes and its mark for actions that can't
run in a transaction, each checked by running it:

- **MySQL and MariaDB**: `ANALYZE TABLE`, `OPTIMIZE TABLE` and
  `CHECK TABLE` are table actions (`{object}`, in a table's
  Maintenance… menu); MySQL has no database-wide one, so the dashboard's
  Maintenance page says where they are. Each is marked as running
  outside a transaction: both servers accept them in one but commit it
  first (the manuals list the table maintenance statements among those
  that cause an implicit commit, and a test shows a rollback after one
  undoing nothing), so the app refuses them while a transaction is
  open rather than end it behind the user's back. Their answer is a
  result set (`Msg_type`, `Msg_text`), shown as rows.
- **SQLite**: the database actions name the file; `VACUUM` ("cannot
  VACUUM from within a transaction") and the WAL checkpoint ("database
  table is locked" in a transaction that has written) are marked; a
  table gets its own Analyze (`ANALYZE "main"."t"`).
- **DuckDB**: `CHECKPOINT` names its database, and is marked: DuckDB
  refuses it in a transaction with changes, and the error aborts that
  transaction. The mark comes through the plugin.

The tests run each action on a table whose name needs quoting, and
check that each marked action is refused, or commits, in a transaction
and the others aren't. CI's MariaDB step also runs the new MySQL
maintenance test. These entries are moved back above those merged
while they were written.

### 2026-12-03 — The new dashboards, as seen at 80 columns

Looked at for real at 80 × 24 and at 200 × 40, on MySQL 8.4 and
MariaDB 11 (a source and a replica of each), a SQLite file and a DuckDB
file through the plugin. Two things changed: MySQL's Queries page put
the schema (most often empty) first and the statement's text off the
right edge, so the text now comes after the figures and the schema
after it; and Tables' byte count read as a decimal (a sum of two
unsigned columns), now an integer. DuckDB's Settings page says that no
rows means nothing changed.

### 2026-12-03 — DuckDB and Files: the dashboard

DuckDB gets a dashboard on the tab's connection (milestone 28.7), which
in the plugin is the only one: another process couldn't open the file.
It works through the plugin as it is (the protocol already carries
dashboards), which a test of the real plugin binary checks. The pages:

- **Overview**: the current database's file, its size (used blocks ×
  block size), blocks used of total, free blocks and the write-ahead
  log's size, from `pragma_database_size()`; memory in use and spilled
  to disk (`duckdb_memory()`), the memory limit, threads, the extensions
  loaded and the version. An in-memory database has no file and no
  size: its overview has only the engine's figures.
- **Extensions**: `duckdb_extensions()`, loaded first, then installed.
- **Settings**: the settings that differ from their defaults.
  `duckdb_settings()` has no default column, so when the dashboard is
  asked for, the adapter opens a new in-memory DuckDB of the same build,
  loads the same extensions in it, and reads its settings as the
  defaults; they go into the page's query as string literals, so the
  page stays one query the editor can show and refresh can rerun. A
  setting is listed under its own name, not again under its aliases;
  `temp_directory`, whose default follows the database's file, is left
  out.
- **Maintenance**: `CHECKPOINT`, on a file only. What its sentence
  rests on: DuckDB's documentation (2.0, the bundled engine's version),
  *CHECKPOINT Statement* ("synchronizes data in the write-ahead log
  (WAL) to the database data file"; "will fail if there are any running
  transactions"; deleted rows' space "partially reclaimed", "~25% of
  rows … in adjacent row groups") and *Reclaiming Space*. `VACUUM` isn't
  offered: DuckDB's *VACUUM Statement* page says it "does not reclaim
  space".

A **Files** connection (a folder or an S3 bucket) is DuckDB in memory
underneath: it gets the same dashboard as an in-memory database (the
engine, its extensions, httpfs's included, and its settings), with no
size and no maintenance. Its S3 credentials are a DuckDB secret, not a
setting, so the Settings page doesn't show them.

The tests run every page on a new file, a file whose changes are still
in its write-ahead log (Checkpoint empties it and the file grows), an
empty in-memory database and a Files folder, in process and through the
plugin binary.

### 2026-12-03 — SQLite: the dashboard

SQLite gets a dashboard on the tab's connection (milestone 28.7), about
the file of the `main` database:

- **Overview**: what the catalog's Database info shows (file, size,
  pages, free pages as a share of them, page size, journal mode,
  encoding, `user_version`) and the SQLite version, read from the
  table-valued pragma functions in one `SELECT`, which passes the
  read-only guard where a `PRAGMA` statement with an argument would not.
  Those functions mostly take no schema and read `main`; the dashboard
  is about `main` only, and an attached database keeps its Database info
  in the catalog: a choice of database inside the dashboard would need a
  way to choose that core's pages don't have.
- **Tables**: each table with its indexes by the pages they take,
  largest first, from `dbstat`. That table is a compile-time option
  (`SQLITE_ENABLE_DBSTAT_VTAB`); the bundled SQLite has it, which the
  tests check by running it. A SQLite without it (only a build against
  another library) gets a note saying why there are no sizes.
- **Maintenance**: integrity check, foreign key check, Analyze,
  `PRAGMA optimize`, a WAL checkpoint (`TRUNCATE`) and Vacuum, as data
  (28.5 makes them run). What each sentence rests on: integrity check,
  foreign key check, optimize and `wal_checkpoint`, sqlite.org's
  *Pragma statements* page (what each checks or does, the 100-error
  limit, "does not find FOREIGN KEY errors", TRUNCATE "blocks concurrent
  writers … but allows readers to proceed", a no-op outside WAL mode);
  Analyze, *ANALYZE* (`sqlite_stat1`, a full scan of every index);
  Vacuum, *VACUUM* (up to twice the file's size free, rowids may change,
  fails with a transaction open or a lock that prevents writes); who
  waits for whom, *Write-Ahead Logging* ("readers do not block writers",
  "only one writer at a time") and *File Locking And Concurrency In
  SQLite Version 3* (a writer "might have to wait" for readers' SHARED
  locks before it commits). That the foreign key check works with
  enforcement off is not in the documentation: the test checks it.

The catalog's Database info, Integrity check and Vacuum entries stay as
they were. Core's `BlockingConnection` gets a `dashboard` method (`None`
by default), answered on the worker thread like `ddl`: without it an
adapter on a blocking driver had no way to give pages. The tests run
every page on a new file, one in WAL mode and an empty database in
memory, and every maintenance statement in both journal modes.

### 2026-12-03 — MySQL and MariaDB: maintenance, with what each locks

The dashboard's last page lists `ANALYZE TABLE`, `OPTIMIZE TABLE` and
`CHECK TABLE`, each with what it does and what it locks on InnoDB,
written per flavour. They are declared as data, not run yet (28.5 makes
them run); each works on one table, written `{table}` in its statement,
for the table the action is run on. What each sentence rests on:

- MySQL `ANALYZE TABLE`: the MySQL 8.4 manual, *ANALYZE TABLE
  Statement* ("During the analysis, the table is locked with a read lock
  for InnoDB and MyISAM"; random dives into each index).
- MariaDB `ANALYZE TABLE`: the MariaDB documentation, *ANALYZE TABLE*
  ("During the analysis, InnoDB will allow reads/writes"; non-blocking
  from 10.6.16).
- MySQL `OPTIMIZE TABLE`: the MySQL 8.4 manual, *OPTIMIZE TABLE
  Statement* (mapped to `ALTER TABLE … FORCE`; online DDL, an exclusive
  lock only briefly in the prepare and commit phases; a table with a
  `FULLTEXT` index is copied instead).
- MariaDB `OPTIMIZE TABLE`: its documentation doesn't say what it locks
  on InnoDB since defragmentation was removed in 11.1. The sentence rests
  on running it: on MariaDB 11.8 (and MySQL 8.4) it answers "Table does
  not support optimize, doing recreate + analyze instead", reads and
  writes from another session went on while it rebuilt a table of six
  million rows, and on a table with a `FULLTEXT` index the write waited
  until it ended while reads went on.
- `CHECK TABLE`: the MySQL 8.4 manual, *CHECK TABLE Statement* (index
  pages and each key entry; "other threads may be blocked during CHECK
  TABLE execution" on large InnoDB tables), and the MariaDB
  documentation, *CHECK TABLE* ("other threads may be blocked"; "MariaDB
  might shut down" on an error in an InnoDB table).

The integration test runs each statement on a table of MySQL 8.4 and of
MariaDB 11.

### 2026-12-03 — MySQL and MariaDB: the dashboard

MySQL and MariaDB get a dashboard (milestone 28.6), on a connection of
its own like Postgres's. Before writing its pages the adapter looks, on
its side session (never the session that runs the user's statements),
at the flavour (`version()`), at `@@performance_schema`, at whether the
user has `PROCESS` (a probe of `information_schema.INNODB_TRX`, which
needs it: a probe is right also when the privilege comes from a role),
at whether it may read the performance schema's tables, and at whether
the server replicates. The pages:

- **Overview**: version, uptime, threads connected of `max_connections`,
  threads running, the most connections since start, queries per second
  (`Questions`, declared a counter), slow queries, the InnoDB buffer
  pool's hit ratio and the data in it of `innodb_buffer_pool_size`, row
  lock waits, refused connections, bytes received and sent per second.
  `SHOW GLOBAL STATUS` can't be a subquery, so the values are read from
  `performance_schema.global_status` on MySQL (filled there also with
  the performance schema off) and `information_schema.GLOBAL_STATUS` on
  MariaDB (gone from MySQL 8), pivoted into one row.
- **Sessions**: the process list, running sessions first; the dashboard's
  own is marked. MySQL reads `performance_schema.processlist`, since
  `information_schema.PROCESSLIST` is deprecated there and warns, and
  falls back to the latter with the performance schema off; MariaDB
  reads `information_schema.PROCESSLIST`. Actions `KILL QUERY {id}` and
  `KILL {id}`, both writing. Without `PROCESS` the server shows the
  user's own sessions only, and the page's line says so and how to grant
  it.
- **Locks**: each InnoDB transaction waiting for a row lock and the one
  holding it, with both queries and the table. MySQL:
  `performance_schema.data_lock_waits` joined to
  `information_schema.INNODB_TRX`; MariaDB:
  `information_schema.INNODB_LOCK_WAITS` (removed from MySQL 8) joined
  to `INNODB_TRX` and `INNODB_LOCKS`. A note instead without `PROCESS`,
  and on MySQL with the performance schema off (`data_lock_waits` would
  be empty, which reads as "nobody waits") or without `SELECT` on it.
  Actions: kill the blocking session, the blocking query, the waiting
  query.
- **Tables**: data, index and free bytes, rows and engine from
  `information_schema.TABLES`; its line says that MySQL keeps these for
  `information_schema_stats_expiry` (a day by default).
- **Queries**: `performance_schema.events_statements_summary_by_digest`;
  a note saying what to do when the performance schema is off (MariaDB's
  default), the user can't read it, or the `statements_digest` consumer
  is disabled.
- **Replication**, when the server is a replica: MySQL's
  `performance_schema.replication_*` tables; MariaDB's
  `information_schema.SLAVE_STATUS`, or, on a MariaDB without that table
  (10.11 has none), `SHOW ALL SLAVES STATUS`, the one page that is a
  `SHOW`, because nothing else says it there. **Replicas**, when
  replicas read this server's binary log (`Binlog Dump` sessions). Both
  are left out on a server without them. On MySQL with the performance
  schema off a replica isn't recognised, and without `PROCESS` its
  replicas aren't seen.

Every query passes the read-only guard as it is (a unit test over every
form of every page). The integration tests (`tests/dashboard.rs`) run on
MySQL 8.4 and MariaDB 11 (CI's MariaDB step runs them too, with the
crate's own test that runs every form of every page, the replica ones
included, on the server); they were also run on MariaDB 10.11, and the
replication pages were checked by hand on a source and a replica of each
flavour. `tablecli-testdb` gets `mysql_with` to start the server with
options (`--performance-schema=OFF`).

### 2026-12-03 — Maintenance, with what each action does

The dashboard's Maintenance page runs its actions, and a table's catalog
menu (`m`, a right-click) has **Maintenance…** for its own, a
materialized view for its own (milestone 28.5). An action shows its
name, what it does, what it locks and the exact statement, and asks
first (with the production warning where the connection asks before
writes). It then runs as the user's statement in a tab on the
connection's own session, not on the dashboard's connection: it waits
its turn, is cancelled with `Esc`, shows its duration and what the
server said, and is in the history. That tab, named Maintenance, is
reused while idle and another is opened while it is busy: actions are
often run one after another, and a tab each would pile up. In read-only
mode none is offered and the list says so.
The two-line menu (the row's actions, the maintenance list) now wraps a
description to the width there is, and the confirmation wraps its
lines, so on an 80-column terminal nothing is cut.

The core's `Maintenance` gets three fields, defaulted so a plugin or an
adapter that leaves them out works as before: `scope` (the database,
listed on the page; a table or a materialized view, listed from its
menu with `{object}` in the statement replaced by its qualified, quoted
name, never pasted in), `outside_transaction` (`VACUUM` and
`REINDEX … CONCURRENTLY`: no transaction is opened for it in manual
commit, and it is refused, running nothing, while one is open, both when
picked and when its turn comes; a new `Work::Outside` carries this), and
`only_if` (a query saying whether it is offered for an object). They are
optional fields in the plugin protocol, which stays at version 1.

Postgres' actions, each worded from the PostgreSQL documentation of its
statement and run in its verbose form: Analyze, Vacuum, Vacuum and
analyze, Vacuum full and Reindex concurrently for the database (named on
the page) or a table; Refresh, Refresh concurrently (offered only with a
unique index on columns and no `WHERE`, as the server requires) and
Analyze for a materialized view. Tests against Postgres 15, 17 and 19 run
each one on a table with dead rows under names that need quoting, check
`VACUUM (VERBOSE)`'s lines arrive as messages, that a vacuum full waits
for a reader (and shows on Locks) and can be cancelled, and that a role
that doesn't own the table gets the server's warning or refusal back.

### 2026-12-03 — A restored dashboard waits to be asked

A dashboard tab that was in front when tablecli closed opened its
connection and read its page at the next start, without being asked:
"shown" counted as asked, and a restored tab in front is shown at once.
The rule is that nothing runs on its own, and a restored browsed table
already follows it. A restored dashboard now does the same: it says what
it is (the dashboard of which connection, on which page) and how to load
it, its page's label stands in the strip, and it opens no second
connection and sends nothing until `Enter` in the pane, `r`, a click on
`↻` or on its label, or the Dashboard button. A dashboard opened during
the session loads at once, as before.

### 2026-12-03 — The row's actions menu shows every description

The menu of a dashboard row's actions was sized one row short (two
rows an entry, but one border counted), so the last entry's description
was cut off: "End the session" on Sessions, the third action on Locks.
It is now sized for both borders, and when it is taller than the
screen it scrolls, keeping the selected entry whole, with a scrollbar.
The drawing is a two-line menu of its own (`ui::dashboard::draw_menu`),
for the maintenance list to use too.
### 2026-12-03 — A dashboard's rows page can be a chart

With charts merged, a dashboard's rows page is a result set as far as
the chart is concerned: its title has the `Grid │ Chart` switch when it
has a number column, and its chart is the pane's view while shown,
under the dashboard's strip. On that chart `r` and `R` stay the
dashboard's (refresh, repeat), taken before the chart's keys, which
otherwise swallow the grid's letters; `m` stays the chart's (lines or
bars), so the row actions are reached from the grid or the hint bar.
The dashboard's entries in this log are moved back above those merged
while they were written.

### 2026-12-03 — The dashboard in the docs

`docs/usage.md` says where the dashboard is, how it behaves (when it
asks the server, the repeat, rates, the grid of a rows page, row
actions, the connection of its own) and what the Postgres pages show;
`docs/adapters.md` how an adapter gives its pages and which capability
to set; `docs/architecture.md` how the parts fit. The plugin protocol's
`dashboard` method was documented with it. The README's feature list
and a recording are 28.8's.

### 2026-12-03 — The overview's figures come first

Seen on a real server at 80 × 24: the overview's line saying what it
shows took five rows and left four figures in view. The figures now come
first and that line after them, and the editor shows a page's SQL from
its first line rather than its last. A bar is in the accent colour
whatever its value: full is good for the cache hit ratio and bad for
connections, so a colour for "nearly full" said the wrong thing for one
of them.

### 2026-12-03 — Postgres: the dashboard

Postgres has a dashboard, on a connection of its own: Overview (version,
uptime, connections of `max_connections` by state, transactions per
second, cache hit ratio, database size, deadlocks and temporary files,
the oldest open transaction, the distance to transaction ID
wraparound), Sessions (with cancelling a query and ending a session, and
the dashboard's own connection marked), Locks (who waits for whom with
`pg_blocking_pids`, the longest wait first, with actions on the holder),
Tables, Indexes (invalid and never used first), Queries
(`pg_stat_statements`), Replication (only on a server that has some) and
Roles.

The adapter looks at the server before writing the pages: the version
(`pg_stat_statements` named its time columns differently before 13),
whether the role may read every session (`pg_read_all_stats`, which
`pg_monitor` grants; without it the pages it affects say what the role
can't see, and other users' sessions, whose type the server hides too,
are still counted), whether `pg_stat_statements` is installed and loaded
(else Queries says what to run), and whether the server replicates.
Every page query passes the read-only guard as it is (a test checks).
They are written for Postgres 15 to 19, the versions supported upstream
today, and tested on both ends: the test server's image can now be
chosen with `TABLECLI_TEST_POSTGRES_IMAGE`, as MySQL's can, and
`tablecli_testdb::postgres_with` starts one with settings
(`shared_preload_libraries`); CI runs the dashboard's tests on 15 and 19.

### 2026-12-03 — The dashboard tab

A connection whose adapter has a dashboard gets one, in a tab of its own
named after the connection (asking again shows that tab). It is opened
from things on screen: a **Dashboard** button in the top bar after
History, a **Dashboard** row first under the connection in the catalog
(`Enter`, a double-click), the connection's actions menu, and also
`:dashboard`, the `?` menu and `F10`, which is free in both key presets.
On an 80-column terminal the top bar's buttons drop their keys, so every
button and the connection still show.

The pages are labels in the results pane's strip, with `↻` (refresh,
`r`) and a repeat switch (`every 5 s`, off at first, `R`) at its end. A
page asks the server when first shown and on refresh; the repeat reads
the page shown every 5 seconds and stops when another tab is in front,
when the connection closes, and after an error. A figures page reads
twice, a second apart, and shows `…` for a rate until then; it draws each
figure as a label, a value in a readable unit (`412 MiB`, `87 %`,
`23 /s`), and a bar where there is a maximum, in as many columns as fit.
Both timers are deadlines of the event loop, not tasks: a tab in the
background sends nothing, and a test's `settle` returns while the repeat
is on (it then fires the timer itself, `App::dashboard_timer`).

A rows page is the grid itself: its `Results` is what the tab hands out
as its result set while the page is shown, so sort, filter, copy, export
and the cell viewer work unchanged, and a refresh keeps the cursor, sort
and filter. It loads at most 1,000 rows and says so when there are more.
Its row actions are in the hint bar and in a menu on the row (`m`, a
right-click); each shows its statement (the row's values written as
literals) and description and asks before it runs, with the production
warning when the connection asks before writes. Those that write are not
offered in read-only mode.

The editor holds the SQL of the page shown, put there once per page so
what is typed stays; running it gives an ordinary result in the tab, and
the Dashboard button brings the pages back. Pages are not runs: they
don't wait for the tab's statement or show in the history, and the query
timeout applies to them.

On a server the pages run on a connection of their own, opened when the
dashboard is first shown from the session's settings as they were used
(`tunnel::Again`): through the same SSH tunnel or before-connect
process, which the second connection keeps alive too, with the secrets
the first was opened with, so no command runs again and no password is
asked again. It is closed with the tab, when the session disconnects,
and, like the others, when tablecli ends. If it can't be opened, every
page says so and runs on the tab's connection, taking its turn like a
plan does. A dashboard tab is saved with the others and, at the next
start, asks nothing until it is shown.

### 2026-12-03 — ADR 0020: the dashboard

How the dashboard is built is written down in
[ADR 0020](docs/decisions/0020-dashboard.md): its pages are data an
adapter returns, so the application knows no database's views; on a
server it has a connection of its own, opened from the session's
settings as they were used (the same tunnel, the same secrets, no second
before-connect command, no second password prompt) and closed with its
tab; and nothing is polled in the background, the repeat being a deadline
of the event loop rather than a task, so a tab in the background asks
nothing and tests can tell when work is done. The alternatives weighed
are in the record.

### 2026-12-03 — Plugins can have a dashboard

The plugin protocol gets an optional `dashboard` method, asked only of a
plugin whose `hello` says `"dashboard": true` (with
`"dashboard_own_connection": true` when its pages want a connection of
their own). It answers the pages as JSON, described in `docs/plugins.md`;
a page of a kind the host doesn't know is left out, and a row action that
doesn't say whether it writes is taken to write, so it isn't offered on a
read-only connection. It is an addition behind a capability: a plugin
built for 0.1.0 is never asked, so the protocol stays at version 1.

### 2026-12-03 — An adapter says what its dashboard has

The first step of the dashboard (milestone 28.2): its pages are data an
adapter returns, not code in the application. `Connection::dashboard()`
answers, for the server it reaches, a list of pages: each has a short
name, a title, a line saying what it shows, and is figures read from one
row (a label, a unit, an optional column holding the maximum, and whether
it is a counter, shown as a rate), rows for the grid with actions on a
row (a statement with `{column}` places that `RowAction::statement_for`
fills with literals, never with pasted text, and whether it writes), a
list of maintenance actions, or a note saying what the page needs. A new
adapter thus gets a dashboard without touching the binary, and a plugin
can have one.

Whether an adapter has a dashboard, and on which connection it runs, is a
capability (`Capabilities::dashboard`: none, the tab's connection, or one
of its own) rather than part of `dashboard()`'s answer as the plan had
it: the application must know it before asking, since on a server the
question itself goes over the dashboard's own connection, not behind a
long query on the tab's. `DASHBOARD` names the catalog row the
application will add for it. The decision is ADR 0020.

### 2026-12-03 — A recording of charts in the README

`docs/demo/chart.gif` (1 MB), recorded from `docs/demo/chart.tape` on the
demo shop database, is shown under the README's feature list: revenue by
week drawn as a line, a marker reading values off it, the pane zoomed,
then revenue by category drawn as bars. Why a second recording and not a
longer first one: the first is already 3 MB and shows the product as a
whole; a chart is the one feature a sentence describes badly. Preparing
it is what showed that a date computed in SQLite was drawn as bars (the
entry below). Milestone 29's tasks 29.1 to 29.5 and 29.7 are done; 29.6,
the dashboard's figures over time, waits for milestone 28.

### 2026-12-03 — A text column of ISO dates counts as time

A query by week on SQLite (`select date(ordered_at, 'weekday 0', '-6
days') as week, round(sum(total)) …`) drew 52 bars: SQLite has no date
type, and a computed column has no declared type at all, so `week` was
text, and text gives bars. The same happens on any database when the
query formats the date itself (`strftime`, MySQL's `DATE_FORMAT`,
Postgres' `to_char`), and "something by day" is the most common chart
there is.

A text column now counts as time when every non-null value in the rows
already sampled (the first 1,000 loaded), and at least one, is an ISO
8601 date in one of a few strict forms: `YYYY-MM-DD`; `YYYY-MM-DD
HH:MM[:SS[.fff]]` or with `T`; either with a zone (`Z`, `+02`,
`+02:00`); or `YYYY-MM`, a month, placed at its first day. The date must
exist (`2024-13-40` and `2023-02-29` are text). Nothing looser: not a
year alone, not `01/02/2024`, not a time of day alone.

- **Why dates and not numbers held as text:** a database that has number
  types said what a column is when it returns text, and the plan's rule
  stands for numbers. For dates the database often cannot say: SQLite
  has no such type, and a formatted date is text everywhere. The strict
  forms keep text that merely looks like a date out (a code, a version).
- **A later row that doesn't read** (past the sample) is left out of the
  line and counted in the title with the NaN values, never placed
  somewhere. Rows whose value across is null are left out as before,
  uncounted; a date column whose value can't be placed (`infinity`) is
  now counted too.
- **Months read as months:** lines whose every point is a month's first
  day (or a `YYYY-MM`) are labelled `2024-01` when the axis' labels fall
  in different months; it fitted the "shortest form" code as one more
  form.
- The Across list says `time` for such a column; a column typed as a
  date is unchanged.

Checked on the demo database (`docs/demo/make-demo-db.sh`) at 80×24:
the query above draws a line over the weeks, and a query by
`strftime('%Y-%m', …)` a line labelled by month.

### 2026-12-03 — A page of messages offers no chart

Charts and the server's messages were built side by side; together, a
statement with rows and notices has two pages, and the switch between
grid and chart was drawn on both. On the page of messages it now is not:
that page is text, and the switch's key there says there are no rows to
chart and leaves the rows' page as it was (a chart stays a chart). Why:
the switch says "this result can be drawn", which is true of the rows
only. A test goes through rows, chart, messages and back.
### 2026-12-03 — A message too long for what is left is cut, not dropped

A statement keeps at most 1 MiB of message text. One message larger than
what was left (a `RAISE NOTICE` of a 3 MB value) was dropped whole: the
user saw "1 more message not kept" and nothing of it. Now its beginning
is kept, cut on a character boundary to the bytes left and marked with
its whole size (`… (cut: 2.9 MiB)`). The rule: a message that fits is
kept whole; one that doesn't is cut, and the byte budget is then spent,
so every later message is only counted, as past the 1,000 messages; only
when too little is left for any of its text is a message dropped whole.
Counting the later ones rather than fitting small ones into what a cut
left keeps what is shown a prefix of what was said. The rule lives in
`tablecli_core::MessageBudget`, which both the sink and the Postgres
adapter's buffer of notices use, so they agree.

### 2026-12-03 — "1 more message not kept"

The line that says how many messages a statement didn't keep read
"1 more messages not kept" in headless mode, and left out the word in the
TUI ("… and 1 more not kept"). Both now come from one function and say
"1 more message not kept" or "3 more messages not kept", followed by what
a statement keeps.

### 2026-12-03 — MySQL: warnings are counted, not fetched

The MySQL adapter read a statement's warnings with a `SHOW WARNINGS` of
its own (the plan's way). That changed what the user's next statement
answers: `ROW_COUNT()` after an `INSERT` with warnings read -1 instead of
the rows inserted, because it was about the adapter's `SHOW WARNINGS`,
and `FOUND_ROWS()` after a `SQL_CALC_FOUND_ROWS` select was lost the same
way. A client must not change the answer of the user's next statement,
so nothing is run any more: the statement gets one message built from the
warning count in the server's reply, which costs nothing
(`Warning: 2 warnings; SHOW WARNINGS lists them`), and the user's own
`SHOW WARNINGS` as the next statement lists them. Checked while doing
this: between two statements of the user the app runs nothing on that
session (the catalog has its own connection, and the transaction state
comes from the reply's flags), except one thing that predates this
change: with a row limit, the `SET SESSION sql_select_limit` of ADR 0019,
sent when the cap changes, resets `ROW_COUNT()` and, on MySQL, clears the
warnings. That is now a backlog item and is said in `docs/usage.md`.

### 2026-12-03 — Postgres: what tablecli sends for itself says nothing to the user

With a row limit, a query reads through a cursor the adapter wraps in
statements of its own (`BEGIN` or `SAVEPOINT`, `DECLARE`, `CLOSE`,
`COMMIT`, a `ROLLBACK` when something fails). A syntax error fails the
whole `BEGIN; DECLARE …` string, so no transaction opens, and the
adapter's `ROLLBACK` then earned "WARNING: there is no transaction in
progress", shown next to the user's error since notices are passed on.
The rule now: a message caused by a statement the adapter sends for its
own purposes is never the user's. Each such statement runs through
`Notices::quietly`, which forgets the notices that came while it ran
(they are all in by the time it returns, since the driver reads the
socket in order): the cursor's opening when it fails (the statement then
runs again without a cursor, or its error is the user's anyway), the
`ROLLBACK`s and `RELEASE`s, the `FETCH`'s prepare, the second `DECLARE`
for columns read as text, `CLOSE … COMMIT`, and the savepoint and prepare
of the statement rewritten to read such columns. What `DECLARE` (which
plans the user's statement) and `FETCH` (which runs it) cause stays the
user's; debug lines about a successful `BEGIN` in the same round trip stay
too, and notices raised by deferred triggers at the cursor's `COMMIT` are
lost, which a read hardly has.

### 2026-12-03 — Messages from the server: docs, and 28.1 done

`docs/usage.md` says where the server's messages are shown (under a
statement's outcome, as a page after its rows, on stderr in headless
mode), `docs/adapters.md` how an adapter hands them in, and
`docs/architecture.md` how they travel. Task 28.1 of milestone 28 is done
for Postgres, MySQL and MariaDB. SQL Server's `PRINT` lines are not shown:
the server sends them, but the driver (tiberius 0.13) only writes them to
its debug log and doesn't pass them on, and reading that log would be a
hack, so they wait in the backlog for the driver. What differs from the
plan is noted under the task in
[the plan](docs/plans/milestone-28.md).

### 2026-12-03 — Plugins can send the server's messages

A plugin may now send `message` events (a severity and a text) during
`execute`, in the order they came between its rows, and say in its
reply how many it didn't send (`messages_dropped`). The host shows them
as it does a built-in adapter's. It is an addition, so the protocol stays
at version 1: a host that takes the event says so in `hello`
(`"messages": true`), and a plugin sends it only then, so a plugin built
for this version still works with tablecli 0.1.0, which would otherwise
have ignored the events but is better not sent them at all. Plugins built
on `tablecli_plugin::server` pass on what their adapter hands its sink,
under the same limit of 1,000 messages a statement. `docs/plugins.md`
describes the event.

### 2026-12-03 — Headless mode writes the server's messages to stderr

`tablecli TARGET -e …` now passes on what the server says while a
statement runs: each message on one line of standard error, severity
first (`NOTICE: …`, `Warning: … (1265)`), its line breaks as spaces and
control characters escaped as in the table format. Standard output stays
the result, so a pipe into another program or a CSV file gets the rows
only, and a notice can't end up inside the data. Messages are written as
they come, between the rows. When a statement sent more than it keeps, a
last line says how many more came.

### 2026-12-03 — The results pane shows what the server said

What a statement's server says (milestone 28.1) is now on screen, with
nothing behind a key. A statement without a result set shows its
messages under its outcome (`OK · 3 ms`, then `INFO: vacuuming …` line by
line); in a script, the messages of each such statement stay, each under
its own outcome, rather than being replaced by the next statement's
`OK`. A statement with rows gets a page of its messages in the results
pane's strip, right after its rows, labelled with the count
(`#2 · 3 messages`), so the strip is there even for a single statement;
`J`/`K`, the wheel and a click switch to it as to any page, and `y`
copies it. Once a script has rows, the messages of a statement without
rows are a page too, where that statement ran. A statement that fails
shows what the server said before the error under it (`RAISE NOTICE`
then `RAISE EXCEPTION`). Each message is one line, severity first, its
detail and hint on lines of their own; control characters in it are shown
as a cell shows them (`�`), so an escape sequence from the server can't
reach the terminal. When a statement sent more than it keeps, the last
line says how many more came. The messages are shown when the statement
ends, not as they come: a page that changes under the reader while a long
statement runs was not worth the complexity yet.

### 2026-12-03 — MySQL and MariaDB pass a statement's warnings on

The server's reply to a statement counts its warnings (a truncated
value, a table that `DROP … IF EXISTS` didn't find), and the `mysql`
client reads them with `SHOW WARNINGS`; tablecli dropped them. The adapter
now does the same when the count is above zero: each warning becomes a
message of the statement (its level, `Note`, `Warning` or `Error`, then
the text and the code), after the rows. `SHOW WARNINGS` changes neither
the warnings nor the transaction, and it runs only when there is
something to read, so a statement without warnings costs no extra round
trip. The server keeps at most `max_error_count` warnings; those it
didn't keep are counted as dropped. If reading them fails, nothing is
said: the statement itself ran. Tested on MySQL and MariaDB.

### 2026-12-03 — Postgres passes the server's notices on

The Postgres adapter handed the driver's connection to the runtime
(`tokio::spawn(connection)`), and the driver's own future drops every
notice it reads, so `RAISE NOTICE`, warnings and the lines of
`VACUUM VERBOSE` never reached anyone. The adapter now drives the
connection itself (`poll_message`) and keeps the notices for the
statement running on the session: the message, then its detail and hint
on lines of their own, with the severity as the server names it. The
protocol does not tie a notice to a statement, but the driver reads the
socket in order, so a notice is kept before the reply that followed it
reaches the statement: the statement hands the notices to its sink before
each row and at its end, and none that came before its end is missed.
Notices while no statement runs (a catalog load) are dropped. A statement
that fails still delivers the notices it raised before (`RAISE NOTICE`
then `RAISE EXCEPTION`). While a statement waits for a reply, its notices
wait in a buffer bounded like the sink (1,000 messages, 1 MiB), so a loop
of a million notices does not fill the memory; the rest are counted.

### 2026-12-03 — A statement's result can carry the server's messages

The first step of showing what a server says while a statement runs
(`NOTICE`, `WARNING`, the lines of `VACUUM VERBOSE`; milestone 28.1). In
`tablecli-core`, a `Message` (the severity as the server names it, and
the text) is one more case of `ResultEvent`, and an adapter hands one in
with `RowSink::message`. It travels in the same stream as the rows, after
the rows pushed before it (the sink flushes them first), so a consumer
sees them in the order they came; a second channel would have lost that
order. A statement keeps the first 1,000 messages and at most 1 MiB of
their text: a function can raise a notice per row, and a million of them
must not fill the memory. The rest are counted, and
`ExecSummary::messages_dropped` says how many. An adapter that has to
drop messages before they reach the sink adds them to that count with
`RowSink::messages_dropped`. Consumers that don't show messages (the
export to a file, `collect_rows`) skip them; the app, headless mode and
plugins follow in the next changes.
### 2026-12-03 — A column type holds numbers by its first word, not a substring

`ui::results::is_numeric_type` decided whether a column holds numbers by
looking for `int`, `real`, `float`, `double`, `numeric`, `decimal`,
`serial` or `number` anywhere in its type's name. It now goes by the
type's first word (after ClickHouse's `Nullable(…)` and
`LowCardinality(…)`), against the type names the built-in adapters and
their catalogs report, each decided from what its value is:

- **Wrongly taken for numbers before:** Postgres `interval` and DuckDB
  `interval`, `point` (Postgres; MySQL `point` and `multipoint` in the
  catalog), ranges (`int4range`, `int8range`, `numrange`,
  `int4multirange`), arrays (`int4[]`, `numeric[]`, Postgres' internal
  `_int4`, DuckDB's `INTEGER[3]`, ClickHouse's `Array(Int32)`,
  `Map(String, Int64)`, `Tuple(…)`), `int2vector`, ClickHouse's
  `IntervalDay` and its `Point`. None holds a single number.
- **Wrongly not taken for numbers:** `money` (Postgres) and `smallmoney`
  (SQL Server), whose values are amounts, and MySQL's `year`, a number
  from 1901 to 2155. Bit strings (`bit`, `varbit`) stay out: Postgres
  writes them `B'101'`, not as a number.
- Already right, now checked by a test: `tinyint`, `mediumint`, `int(11)`,
  `bigint unsigned`, `decimal(10,2) unsigned`, `numeric(10,2)`, `double
  precision`, DuckDB's `hugeint` and unsigned types, ClickHouse's
  `UInt8`, `Int256`, `Float32`, `Decimal64(3)`, `Nullable(Int64)`,
  `LowCardinality(Nullable(Float64))`, Oracle's `NUMBER(10)` through ODBC.

What each caller did with an interval before, read from the callers (no
server was run for this; the Postgres behaviour is its documented
casting rules):

- **Editing a cell (`edit.rs`)** took a plain number typed into an
  interval, range, point or array cell as a number and wrote it bare:
  `UPDATE … SET d = 5`, which Postgres refuses ("column is of type
  interval but expression is of type integer") and DuckDB can't cast, so
  the apply failed and was rolled back. It is now text, written `'5'`,
  which Postgres reads as 5 seconds. A test types `5` into each.
- **Filtering a browsed table (`browse.rs`)** wrote `WHERE "d" = 5` for
  `d = 5` on an interval: an error (no `interval = integer` operator).
  Now `WHERE "d" = '5'`. A test builds the query.
- **Headless table output (`headless.rs`)** right-aligned interval,
  point, range and array columns as if they were numbers, and
  left-aligned money and years: only the alignment changes.

The chart's own guard against `interval` and `point` (milestone 29) is
gone with the cause.

### 2026-12-03 — Why there is no chart, said short enough to read

`:chart` or `p` on a page with nothing to chart said so in a sentence the
hint bar cut (`No number column in this result: nothing to cha`). The
status bar keeps about 55% of its width for a message, about 35
characters next to the mode at 80 columns, so the two messages are now
`No rows here to chart` and `No number column to chart`. A test checks
each is shown whole at 80 columns with the hints beside it.

### 2026-12-03 — Long names in a chart's lists are cut, not their kind

In a chart's lists (Across, Up), a column name longer than the list
pushed the `number`/`time`/`text` beside it out of its row. The name is
now cut with `…` so that column stays, unless that would leave fewer
than eight columns for the name, where the name matters more.

### 2026-12-03 — A chart over rows labels only rows

A chart across the row's position labelled one row `0.5 · 1 · 1.5`: the
axis is widened around a single value so the point isn't on its edge,
and the ends and middle were labelled whatever they fell on. Row
positions are whole numbers, so only a position that is a row of the
result is labelled now: one row reads a single `1`, under its point;
with an even count of rows the middle, between two rows, has no label.

### 2026-12-03 — Axis labels say what the axis can show

A line from -100 to 100 labelled the middle of its axis `-0.000001`
(the midpoint of two floats), which also widened the axis by five
columns. Axis labels of numbers are now rounded to a hundredth of the
order of magnitude of the axis' span (`chart::axis_value`), so the
three labels say no more than the axis can show, and a value that is
zero at that precision is written `0`. The exact value is still what the
marker's line gives. Tiny numbers, which the readable unit printed as
`0`, are written as `1.5e-7`, so an axis of very small values doesn't
read `0 · 0 · 0`.

### 2026-12-03 — The results title drops whole parts, never cuts one

On a pane not wide enough for it, the results pane's title was cut where
the pane ended, mid-word (`· chart of the fir`), and with the `Grid │
Chart` switch drawn over its end. Now the title is built from parts (the
row count, the filter, the edits waiting, the time, which rows a chart
draws, the NaN/∞ values it left out), each either whole or absent, in the
room left of the switch, which is always whole.

Parts go in this order, first dropped first: the time a run took (handy,
not needed to read the result), the NaN/∞ count, which rows the chart
draws (the row count beside it already says `10000+ rows (limit)`), the
filter, the edits waiting to be applied, the row count, and on the
narrowest pane the pane's name, rather than have the switch cut it. A
test draws a cut result with a NaN at nine terminal widths from 60 to
200 columns, 80 included.

### 2026-12-03 — Charts in the docs

The docs part of milestone 29.7: a section on charts in
[usage](docs/usage.md) (the switch, the guess as a table, lines, bars,
choosing, reading a value), the chart's keys in the keys table and its
action names in the `[keys]` table, a line in the README's features and
the feature checklist, and a paragraph in the architecture on where a
chart's state lives and when its numbers are read again. The recording
(a query by day, one click, a line) is still to make, so 29.7 stays
planned; 29.6, the dashboard's figures over time, waits for the
dashboard of milestone 28.

### 2026-12-03 — Choosing what a chart draws, and reading a value

Milestone 29.5: the chart's first row is three labels, `Across: day ▾`,
`Up: revenue, orders ▾`, `As: lines ▾`, each opening a list drawn as the
catalog's actions menu is (a row per entry, a click takes it). Keys for
the same: `a`, `u`, `m`, in the hint bar and the `?` menu. In `Up`'s list
Space (or a click) ticks number columns and the list stays open; at most
six lines, bars draw one (a tick replaces it). Choosing by hand stops the
guess, and a run with the same columns keeps the choice.

The second row reads a value: `h`/`l` and the arrows move a marker point
to point (on bars `j`/`k` and ↑↓ too, bar to bar, the list scrolling to
keep it in view), a click on the plot puts it on the nearest point
across, a click on a bar on that bar. The row then gives the value
across and each value up as the grid shows them, exact (`1234567.891`,
not `1.2M`). `Enter`, or a double-click, goes to that row in the grid.

- **The keys `a`, `u`, `m` are free where they apply:** while a chart is
  shown the grid's keys that act on cells do nothing, so `a` (add a row)
  and `u` (undo an edit) are free in the chart's scope; none of the three
  is a global key in either preset, nor one of the grid's keys that go on
  working on a chart. A test checks the registry, the modeless preset
  and the global keys handled in code.
- **Lists only offer what fits:** lines go across a number or a time
  (or the row's position), bars across any column, since a bar is named
  by its value. Choosing lines for a chart across text goes by the row's
  position rather than refusing.
- **Labels stay clickable on a narrow pane:** names are cut to fit, and
  under about 40 columns the labels become `Across ▾  Up ▾  As ▾`.
- **The readout is computed when the marker or the data changes,** not
  per frame, from the shown row the marker is on.

### 2026-12-03 — Lines

Milestone 29.4: a chart over time or over a number draws a line per
column up in Braille dots, each in a chart colour of the theme, with the
least, middle and greatest value at the ends and middle of each axis and,
for more than one line, a legend under it with their names.

- **Drawn on ratatui's canvas, not its `Chart` widget.** The widget joins
  every point of a dataset, so a null could not break a line without a
  dataset per piece (and a legend entry each); its axis labels and legend
  are its own text. On the canvas the line breaks where the plan says,
  and the axes and legend are written by tablecli from cleaned text.
  Still Braille dots, still no new dependency.
- **Rows are drawn in the order of the value across,** whatever the
  grid's sort, so a line never runs backwards. Time is read from the ISO
  text core already gives (a few lines, no date crate in the binary); a
  value with a zone is placed by its instant, and axis labels are in UTC.
- **Time labels take the shortest form that tells them apart:** a date
  when they fall on different days, a time when on the same one, else
  both, to the second only when minutes don't tell them apart.
- **A line of 100,000 points draws a few hundred.** Once per reading of
  the data and width of the plot, each line is thinned to the first,
  lowest, highest and last value of each column of dots, so every peak
  stays on screen; a test draws 50 frames of 100,000 points well under
  a second in a debug build.
- **One value, or one row,** gets room around it rather than an empty
  range; a column of only nulls draws axes and nothing else.

### 2026-12-03 — Bars

Milestone 29.3: a chart of names and numbers draws horizontal bars, one
row of the pane per row of the grid, in its order: the name at the left
(cut with `…` at a third of the width), the bar, the number at the right
end in a readable unit (`1.2M`, `600k`; up to 9,999 as it is). More bars
than rows scroll like the grid, with its scrollbar and keys.

- **Horizontal**, because names are read and a terminal is wider than it
  is high; vertical bars would need names written sideways or cut to a
  few letters.
- **One bar per row, nothing added up:** a name on several rows gets
  several bars. Grouping is the query's work; a chart that added up would
  show numbers the result does not hold.
- **Scaled to every row loaded,** not to those on screen, so scrolling
  never changes a bar's length. The widest name and label and the
  largest value each side of zero are computed once each time the data
  is read again; a frame draws only the rows on screen (a test draws 50
  frames of 100,000 bars well under a second in a debug build).
- **Negative numbers go left of a zero line,** placed so a unit is as
  long on both sides. Bars right of zero end to an eighth of a cell; a
  value too small for a cell still gets a sliver, so it isn't read as
  nothing. A null, NaN or infinite value gets no bar and `–`.
- **Six chart colours in the theme** (`chart_1` … `chart_6` in
  `[colors]`), with values in each of the six themes: fixed 256-colour
  entries in the dark and light ones (not the terminal's own palette, in
  which yellow is unreadable on white), each preset's own palette in the
  others; a test checks each stands out 3:1 from its background. Bars
  use the first.
- **Under 20 columns or 6 rows** the chart only says it is too small; a
  test draws every size from nothing up to 45 × 9 with names made of
  escape sequences and wide characters, and checks no cell holds a
  control character.

### 2026-12-03 — A switch between a result's grid and its chart

Milestone 29.2: `Grid │ Chart` at the right end of the results pane's
title, on any page whose result has a number column, the one shown
highlighted, each a click away. Also `p` (free in the grid and globally,
in both key presets; a test checks), `:chart` (or `:plot`) and `:grid`,
the `?` menu and the hint bar. On a page without a number column the
switch isn't drawn and `:chart` says why. Until bars and lines land in
the next steps, the chart says in words what it will draw.

- **The chart's state is a field of the result set** (`Results::chart`),
  not a case of the tab's `View`. A chart is a way to look at one result
  set: each page of a script has its own, and it goes with its set. The
  tab's view stays one per tab (ADR 0015, as amended when pages landed).
- **While shown, the chart is still the pane's view:** `Tab::pane()`
  returns it, so the code that sends keys, clicks, the wheel and
  scrollbar clicks to the diagram sends them to the chart, with no new
  path; zoom and focus work the same. It is drawn under the grid's own
  title (rows, filter, time), which says how many rows the chart draws
  when the result was cut at the row limit (`chart of the first 10,000
  rows`) or is a browsed table with more to load (`the rows loaded`).
- **Running the tab again keeps the chart** and its choices when the new
  result has the same columns (by position: the first result set takes
  over the first's chart), else it stays a chart and guesses again. The
  last run's charts wait on the tab until the new sets' columns arrive.
- **What a column holds depends only on the first 1,000 rows loaded,**
  as the grid's widths do, so it is read again only while those change;
  the numbers drawn are read again when the shown rows change (a
  version the result set bumps as rows arrive, on a sort, a filter or an
  edit) or the choices do, not on every frame.
- **Keys of the grid that act on its cells do nothing on a chart** (edit,
  add, delete, select, sort, hide, move the cursor): they would change a
  grid nobody sees. Export, copy as, filter and the page keys go on
  working, as the `?` menu lists them. A chart never loads more of a
  browsed table: it draws what is loaded.

### 2026-12-03 — What a chart of a result draws first

The first step of charts from results (milestone 29.1): a function,
`chart::guess`, from a result's columns to a chart's settings (what goes
across, what goes up, lines or bars), following the table of [the
plan](docs/plans/milestone-29.md). It draws nothing, so every row of the
table is checked by a test on its own.

- **What a column holds comes from its values,** nulls aside, as the
  grid decides which columns to right-align: integers, floats and
  decimals are numbers; dates and timestamps are time. A text column
  whose values all read as numbers stays text, since the database said
  what it is. Only when a column has no value but nulls does its type's
  name decide, so a column of nulls typed `integer` still counts as
  numbers (and draws nothing).
- **Keys are left out of the guess:** a column the grid marks as a key
  and one named `id` or ending in `_id`. A line of order IDs tells
  nothing. They stay choosable by hand.
- **A result whose only numbers are keys is still offered a chart,**
  with nothing up until a column is chosen, rather than no chart at all:
  the switch appears for any number column, as the plan says.

### 2026-12-03 — Charts are planned too, and the dashboard gets its own connection

Milestone 29 is planned ([the plan](docs/plans/milestone-29.md)): a
`Grid │ Chart` switch in the results pane for any result with a number
column. Three decisions in it:

- **The first chart is guessed** from the columns (lines over a time
  column, bars for a text column), because a chart that first asks which
  column goes where is one more thing to learn. The guess is a function
  with no drawing in it, tested on its own.
- **The chart does not compute.** It draws the rows the grid shows, in
  the grid's filter and sort, one bar per row. Adding up is the query's
  work; a chart that groups on its own would show numbers the result
  does not contain.
- **No new dependency:** ratatui's line chart and bars are already in
  the build.

Milestone 28's plan was written out in full before work starts. One
decision is new: **on a server the dashboard has a connection of its
own**, opened when it is first shown and closed with its tab. A session
runs one statement at a time, so on the tab's connection the dashboard
would wait behind the very query one opens it to look at. It also got a
limit on the messages one statement may keep (a function can raise a
million notices), and the rule that a value of a row that goes into a
statement, such as a process ID to cancel, is written as a literal.

Both milestones are worked on at the same time. The schema diff stays
third.

### 2026-12-03 — A plan for what administrators ask a server first

Milestone 28 is planned ([the plan](docs/plans/milestone-28.md)): a
dashboard per connection (sessions, locks, queries per second, sizes,
slow queries), maintenance actions that each say what they do and lock,
and the messages a server sends back (`NOTICE`, `RAISE`), which are
dropped today. Postgres first, then MySQL and MariaDB, SQLite and DuckDB.

Why this, and why now: a reader of the first announcement said they use
such a tool where they have no pgAdmin, and a comparison with pgAdmin
showed that everything it has for the daily state of a server is typed
SQL here. Three decisions in the plan:

- **On screen, not behind a key.** A button in the top bar and a first
  row under each connection in the catalog. A feature only a key opens is
  found by those who read the manual.
- **Pages are data an adapter returns** (a title, a query, a shape,
  actions on a row), so an adapter or a plugin gets a dashboard without a
  change to the binary.
- **Nothing runs on its own.** A page asks the server when it is shown; no
  connection is polled in the background, which would put queries nobody
  asked for on a production server.

Charts from results and a schema diff follow as milestones 29 and 30,
outlined in [the plans' roadmap](docs/plans/README.md). The order: the
dashboard answers what was asked for, charts then give its figures a line
over time, and the diff is the largest of the three because it ends in a
script that alters a schema.

### 2026-12-02 — Why lazysql's time is the same at 1,000 and 10,000 rows

The [comparison page](docs/comparison.md) said lazysql takes 36 ms to the
first rows at either limit and left the reader to ask whether the setting
had done anything. It had: read off lazysql's screen, the result ends with
"10000 rows shown — result truncated (maximum 10000)" and its last row is
the 10,000th, against 1,000 with the default. The time is the same because
lazysql shows rows as they arrive, 100 at a time, as tablecli does; the
page now says that, and that Harlequin's time follows the limit because it
shows a result once it is complete.

### 2026-12-02 — The comparison has lazysql at the same row limit too

The [comparison page](docs/comparison.md) had tablecli and Harlequin at
the same number of rows loaded (10,000), and lazysql only with its default
of 1,000, a tenth of the work. lazysql 0.7.0 has a setting for it,
`max_query_rows`, so `scripts/bench-compare.py` gained a `lazysql-10k`
variant (it writes a settings file with that one line and starts lazysql
with `-config`), run only when `--only` names it, like `harlequin-10k`.

Measured in eleven rounds next to tablecli and lazysql with its default:
36 ms to the first rows and 60 MiB with the result on screen, against
38 ms and 33 MiB at 1,000 rows. So the time lazysql takes was never a
matter of the smaller limit, and the page now says so with a number
instead of leaving the reader to wonder. Why it matters: a table that
compares times for different amounts of work invites the objection, even
where, as here, the answer changes nothing.

### 2026-12-02 — The converted tests hold on a machine made slow on purpose

Task 27.5 of [milestone 27](docs/plans/milestone-27.md), done by someone
other than the implementer: a pause of 400 ms, longer than the 300 ms of
quiet the old tests took for "done", was put by hand before ten answers of
the app's background tasks (catalog loads, the end of a run, the answers
behind the diagram, the structure page, references and a connection
opening) and the tests of the binary were run before and after the
conversion. The pause is not committed.

- Before: 25 tests fail and one, `sqlite_file_tools`, never ends.
- After: 364 of 365 pass. The one failure was a different weakness, in
  `declining_a_preview_over_unapplied_edits_leaves_the_tab_as_it_was`: it
  waited for any hit in the catalog search, and the database's node is a
  hit before its tables are loaded. It now waits for the table itself, and
  all 365 pass with the pause, three runs in a row.

`sqlite_file_tools` walked down the catalog in a loop without a limit,
which is why it ran for ever on a catalog that had not loaded; the loop
now fails after 100 steps. Why both: a test that can only pass or hang
tells a contributor nothing when it hangs.

Without the pause, `cargo test -p tablecli --bin tablecli` takes 14 to
17 s where it took 17 to 19 s (three runs each, one after the other on
the same machine): most of the time was never the waits.

One test still waits a fixed 300 ms,
`sqlite_a_cancel_that_rolls_back_clears_the_mark`: a statement has to be
under way before the cancel and nothing the app shows says when it is.
Changing that is a change to the app, so it is in the backlog and not
here.

### 2026-12-01 — The MySQL integration test's pump is not a wait

The `pump` in the MySQL adapter's integration tests
(`crates/adapters/tablecli-mysql/tests/mysql.rs`) was read as task 27.4
of [milestone 27](docs/plans/milestone-27.md) asked: it does not wait for
quiet. It copies one direction of a forwarded TCP connection, which lets
the test hold the adapter's side connection, and ends when either end
closes. Nothing in it takes a pause to mean something is done, so it stays
as it is.

### 2026-12-01 — The wait while an apply waits for its turn says time is its subject

The Postgres test of an apply and a run taking turns on one session
(`edit_tests.rs`) checks that the apply keeps waiting while another tab's
query is held, by handing the app its messages for half a second. That
window is the point of the check, so it becomes `pump_for` with a comment
saying so ([milestone 27](docs/plans/milestone-27.md), task 27.2). With
it, no test of the binary takes a quiet period to mean the work is done;
the file's own wait for a condition was never one and stays.

### 2026-12-01 — The two one-off waits of the CI failures become settle

The two waits written earlier today, when CI failed, give way to `settle`
([milestone 27](docs/plans/milestone-27.md), task 27.3), so the binary's
tests have one way to wait. `pump_quiet` in `edit.rs` waited for quiet and
then, while a tab was still running, for more quiet; every wait of the
grid edit tests went through it and now calls `settle`, which also covers
work that runs outside a tab. The loop after the drop in
`count_and_drop_from_the_menu` waited up to 30 s for the table to leave
the catalog; `settle` follows the drop and the catalog refresh its answer
starts, and the check that the table is gone follows it.

### 2026-12-01 — Transaction tests wait with settle

The transaction tests (`transactions.rs`) no longer take 300 ms without a
message to mean the background work is done: the local `pump` helpers and
the harness's method become `settle`
([milestone 27](docs/plans/milestone-27.md), task 27.2). One wait cannot
be one: the SQLite cancel test starts an insert that runs for minutes and
must cancel it while it runs. SQLite drops an interrupt that comes before
the statement starts, and nothing the app shows says when it has started
(the start of a run's first statement leaves its index at 0), so that wait
stays a fixed 300 ms with `pump_for`, as before, with a comment saying why.
A cancel that comes too early makes the next `settle` fail after 30 s,
saying a task is still running.

### 2026-12-01 — Hostile data tests wait with settle

The harness of the hostile names and values tests (`ui/hostile_tests.rs`)
no longer takes 300 ms without a message to mean the app has read what it
asked for: its `pump` method becomes `settle`, which calls the shared
helper and returns once no background task is left
([milestone 27](docs/plans/milestone-27.md), task 27.2). Building the
screens to check, which loads the catalog, the grid, the referencing rows
and a diagram, no longer waits for a quiet period after each step.

### 2026-12-01 — Connection and screen tests wait with settle

The app tests in `connections.rs` and `ui/tests.rs` no longer take 300 or
400 ms without a message to mean the background work is done: each such
wait becomes `settle` ([milestone 27](docs/plans/milestone-27.md), task
27.2). The read-only data file test already waited for a condition with a
loop of its own; it now uses `pump_until`, so there is one way to wait.

### 2026-12-01 — Tab turn tests wait for what they check, not for quiet

The tests of whose turn it is on a connection (`tabs.rs`) hold a
statement on purpose, so the work never settles while they look at the
app; they used to take 100 ms without a message as the moment to look
([milestone 27](docs/plans/milestone-27.md), task 27.2). Where a check
needs the held statement to have reached the connection, the test now
waits for exactly that with `pump_until`. Where a check says something
did not happen and that something would be a cancel (a task that sends
the app no message), the test keeps a 100 ms window with `pump_for`, and
says so. The test of the query timeout lets 500 ms pass with `pump_for`,
since time is its subject. The file's own wait for a condition gives way
to `pump_until`, so there is one way to wait. To serve these tests,
`pump_until` now asks its condition again every few milliseconds, not only
after a message, because a condition can depend on what a test connection
was sent, which no message announces.

### 2026-12-01 — Browse, references, diagram and structure tests wait with settle

The app tests in `browse.rs`, `references.rs`, `erd.rs` and
`structure.rs` no longer take 300 ms (400 ms in `browse.rs`) without a
message to mean the background work is done: every such wait becomes
`settle`, which returns once no task is left
([milestone 27](docs/plans/milestone-27.md), task 27.2). Each wait was
followed by a check of the finished outcome, which is what `settle`
guarantees.

### 2026-12-01 — Catalog cache, run view, columns and search tests wait with settle

The tests in `catalog_cache.rs`, `view.rs`, `columns.rs` and `search.rs`
no longer take 300 ms without a message to mean the background work is
done: every such wait becomes `settle`, which returns once no task is left
([milestone 27](docs/plans/milestone-27.md), task 27.2). None of them looks
at the app while work is still running, so no other kind of wait was
needed.

### 2026-12-01 — Catalog menu tests wait with settle

The catalog menu's tests (`catalog_menu.rs`) no longer take 300 ms
without a message to mean the background work is done: each such wait
becomes `settle`, which returns once no task is left
([milestone 27](docs/plans/milestone-27.md), task 27.2). The wait after
the drop in `count_and_drop_from_the_menu` follows with task 27.3.

### 2026-12-01 — Test helpers that know when the background work is done

A new test-only module, `crates/tablecli/src/test_support.rs`, gives the
binary's tests three ways to hand an `App` its messages
([milestone 27](docs/plans/milestone-27.md), task 27.1). `settle` waits
until no background task is left and the queue is empty: every task holds
a clone of the app's message sender until its last message, so a sender
count of one (the app's own) means nothing more will come. It has no fixed
pause and fails after 30 s, saying how many senders are still alive, so a
task that never ends is a clear failure. `settle_keeping` is the same for a
test that holds clones of the sender itself. `pump_until` waits for a
condition, for tests that look at the app while work still runs, and
`pump_for` handles messages for a fixed time, only where time itself is
what a test is about. Inside `settle` the count is read before the queue
is looked at once more, because a task sends its last message before it
drops its sender; a test checks that order, and others check that a slow
answer and a chain of tasks are waited for. The tests still wait for 300
ms of quiet for now; they move to these helpers next.

### 2026-12-01 — Plan: milestone 27, tests wait for the work, not for quiet

Three tests failed in CI today because they took 300 ms without a message
to mean the background work was done, and about 110 calls in 14 files
wait the same way. With CI a required check for pull requests, such a
failure blocks a contributor who can't tell it from one their change
caused. [Milestone 27](docs/plans/milestone-27.md) replaces the wait with
one that knows: every background task holds a clone of the app's message
sender until its last message, so a test can ask the receiver whether a
task is left. Test code only.

### 2026-12-01 — A test waits for the catalog's refresh, not for quiet

`count_and_drop_from_the_menu` failed once in CI on Linux, on a commit
that changed only documentation: "the catalog refreshes after the drop".
The test took 300 ms without a message to mean the work was done, but the
drop and the refresh that follows it are two pieces of background work,
and on a busy machine the second answered later than that. With the wait
shortened to 1 ms the old test failed 3 times of 5 with the same message;
waiting until the table is gone from the catalog (30 s at most) passed 5
of 5 with the same 1 ms. Nothing in the app changed. The other tests with
the same kind of wait are still in the backlog.

### 2026-12-01 — Benchmark and comparison pages measured again, on the released 0.1.0

Both pages still had the numbers of 0.1.0-rc.3 from 2026-11-22, and the
README links to them in its first lines. They are measured again with the
released binary, as Homebrew installs it, and with today's versions of
the other tools (Harlequin 2.18.0, sqlit 1.7.0; lazysql and rainfrog are
unchanged). tablecli's own numbers moved by a millisecond or two; nothing
in the code changed between the two measurements.

What changed on the comparison page, and why:

- **A second table with the same row limit.** Harlequin shows 100,000
  rows of a result by default and tablecli 10,000, so the two query rows
  of the table compared different amounts of work. The page said so in a
  note, but the table is what gets quoted. Harlequin started with
  `--limit 10000` shows its first rows in 134 ms and holds 135 MiB (1.12 s
  and 364 MiB with its default). `scripts/bench-compare.py` runs it as
  `harlequin-10k`, only when `--only` names it, so the default run is
  still every tool with its default settings.
- **sqlit now loads 100,000 rows by default**, not the 10,000 the page
  had for 1.6.5, so the sentence that called tablecli and sqlit the
  like-for-like pair is gone.
- **Eleven rounds instead of five, with the range of every tool.**
  tablecli's start came out at 7 ms in one run and 26 ms in the next.
  Splitting a launch into the script's fork, the exec and the program
  showed every part slower by the same factor in the slow launches, the
  script's own part included: the machine, busy with other programs, runs
  a short program up to three times slower at such moments. It costs
  every tool a similar number of milliseconds, so it shows most on the
  fastest. The table has the slower run (24 ms); the page gives the
  quieter one (7 ms) in a note, for all five tools.
- **The install size cell shows tablecli with DuckDB too** (59 MiB), next
  to the 15 MiB without: Harlequin's figure includes DuckDB.
- **"On screen" is described as it is measured:** the connected mark in
  tablecli's status bar, not its catalog pane.
- **A sentence that loading more rows by default is a choice, not a
  fault.** The page compares weight and speed; it should not read as a
  verdict on the other tools.

On the benchmark page, the MySQL figure (80 ms instead of 1.55 s) now
says where it comes from: the measurement made for ADR 0019 with a debug
build, not the script. `scripts/bench.sh` takes `TABLECLI_BIN` to measure
an installed binary instead of building one, which is how the released
binary was measured.

### 2026-12-01 — Release 0.1.0 is out

The first release is published, for macOS and Linux, with Windows as a
preview: binaries for five targets, the installers, and for the first
time the Homebrew formula, committed to `tablecli/homebrew-tap` by the
release job. `releases/latest` now points at 0.1.0.

The first run of the release stopped before building anything: the
download of the release tool's own installer from GitHub answered with
an error. Run again on the same tag, it passed. Nothing had been
published by the failed run, so no new tag was needed.

Checked from what was published: the formula's four checksums are those
of the release's archives; the README's installer command, run with a
home folder of its own on macOS (Apple silicon), installs `tablecli`
0.1.0 and the DuckDB plugin, and a query on a CSV file runs through
both. `brew install` itself was not run here.

Open after the release: crates.io, the benchmark pages (numbers from
0.1.0-rc.3), notarised macOS binaries, and a first use of the Windows
build by hand. All are in the backlog.

### 2026-12-01 — Version 0.1.0

The release candidate of the same day built for every target and its
installer and binaries ran on macOS and Linux, so the same code is
released as 0.1.0, with nothing changed but the version, the README and
these notes. It is the first release that isn't a pre-release, which
makes three things happen for the first time: `releases/latest` points
at it, so the installer commands in the README work; the release job
publishes the Homebrew formula to `tablecli/homebrew-tap`; and the
promise in the plan takes effect, that settings files, the plugin
protocol and `state.db` stay compatible from here on.

Not part of this release: publishing the crates to crates.io (the
README installs from git, and the name is still to be checked), a
re-run of the benchmark pages (their numbers are from 0.1.0-rc.3; a
comparison of old and new binaries on the same machine showed no
change), and Windows beyond a preview.

### 2026-12-01 — README: Homebrew first, Windows as a preview, a word on browser downloads

The first release is launched for macOS and Linux. The install section
says so: Homebrew comes first, then the installer script and Nix, for
those two systems.

Windows is called a preview. Its build is published and passes the
automated tests, and three things that would have failed there were
fixed on the way to this release, but all of that was found by CI and by
reading: nobody has yet sat in front of tablecli in a Windows terminal.
The README shouldn't promise what hasn't been seen.

One sentence for people who download an archive on macOS with a browser:
the binaries are signed ad hoc and not notarised, so macOS may refuse a
quarantined one, and `xattr -d com.apple.quarantine` removes the mark.
Homebrew and the installer script don't set it. Notarising needs an
Apple developer account and stays in the backlog.

### 2026-12-01 — Release 0.1.0-rc.4 is out

The release workflow ran for the first time in this repository and
passed: five targets, each with the DuckDB plugin, in 40 minutes (the two
macOS builds are the slow ones), a pre-release with 17 files, and no
change to `releases/latest` or to the Homebrew tap, as intended.

Tried afterwards, from the published files:

- macOS, Apple silicon: the archive's checksum matches; `tablecli` and
  `tablecli-duckdb` from it run (a SQLite query, a read-only refusal, a
  CSV file through the plugin); the shell installer, run with a home
  folder of its own, installs both.
- Linux, arm64 (Debian, glibc 2.41, in a container): the shell installer
  installs both, and the same queries run.

Not tried: the Intel macOS, x86_64 Linux and Windows files, the
PowerShell installer, and an archive downloaded with a browser on macOS.
The macOS binaries are signed ad hoc, not notarised, so macOS is likely
to refuse one that carries the browser's quarantine mark; the installer
and Homebrew don't set that mark. Noted in the backlog.

### 2026-12-01 — Version 0.1.0-rc.4, a release candidate from the public repository

The release workflow has never run in this repository: the earlier
candidates were built in the one it replaced. Before 0.1.0, a fourth
candidate runs it once, for five targets with the DuckDB plugin and the
installers, without moving `releases/latest` (a pre-release doesn't) and
without publishing the Homebrew formula (the release job skips it for
pre-releases, so that part runs for the first time at 0.1.0).

The version is set in the workspace and, since the crates carry versions
for packaging, in the eleven dependency entries next to it. The release
notes above are what changed for a user since rc.3.

### 2026-12-01 — Read-only mode: the refused functions follow the PostgreSQL documentation

In read-only mode tablecli refuses a statement that calls certain
functions, because a `SELECT` can change things through them that a
read-only transaction doesn't stop: `pg_terminate_backend` ends someone
else's session, `lo_export` writes a file on the server, `dblink_exec`
runs anything on another server.

That list had 23 names and nothing said where they came from or why
these and not others. It has been written again from the PostgreSQL 19
documentation, section by section (configuration, server signaling,
backup, recovery, snapshots, replication, collations and statistics,
index maintenance, advisory locks, the statistics counters, `NOTIFY`,
sequences, large objects, adminpack, dblink): every function of a section
that acts is in, those that only report are out, and the names are in
alphabetical order within each section, so that each one can be traced
to a page. It now has 90 names; all 23 of the old ones are among them.

New in what is refused:

- more of the same kinds as before: `pg_backup_start` and `pg_backup_stop`,
  `pg_create_restore_point`, `pg_wal_replay_pause` and `_resume`, the
  replication slot and origin functions, `pg_logical_emit_message`,
  `lowrite`, `lo_creat`, `lo_truncate`, the rest of adminpack,
  `dblink_connect`, `dblink_connect_u` and `dblink_open`;
- locks that other sessions wait for: the advisory lock functions, and
  MySQL's `get_lock`. A session that only looks shouldn't be able to make
  a production job wait; `SELECT … FOR UPDATE` was already refused for
  the same reason;
- `pg_notify`, which makes listening applications act;
- counters and statistics: `pg_stat_reset` and its variants, the
  functions that clear or restore planner statistics, the index
  maintenance functions.

Not refused, as before: functions that read the server's files
(`pg_read_file`, `pg_ls_dir`). They change nothing, and whether a user
may call them is the server's permission system's question, not
read-only mode's.

The names are matched wherever they appear in a statement, quoted or
not, so a table or column called exactly `get_lock` or `pg_notify` can't
be queried by that name on a read-only connection. That was already so
for the 23 old names, and the new ones are as unlikely to be column
names. Tests: one call
from each section is refused (they failed against the old list at
`pg_backup_start`), the reporting functions next to them pass, and the
list has each name once, in lower case. The usage page lists them by
what they touch.

### 2026-12-01 — CI is back on and green (19.4)

The first day of public CI ended with the Linux and Windows jobs passing
three times in a row, and the Nix flake building and running on Linux and
macOS. Getting there took the fixes recorded above: tests that assumed
Unix or a quiet machine, and four things that were wrong in the product
(`--demo` on Windows, quotes in commands on Windows, the external editor
outliving a signal on Linux, the flake's missing AWS-LC). 19.4 is done.

The macOS Nix job needed a second start: GitHub cancelled the first
before any runner took it, for lack of arm64 macOS runners. If that keeps
happening, the Intel macOS runner the release build already uses is the
fallback.

### 2026-12-01 — Windows: quotes in a command line reach `cmd` as written

A `password_command`, a `before_connect` command and the external editor
are run through the shell: `sh -c` on Unix, `cmd /C` on Windows. On
Windows the line was passed as an ordinary argument, and an ordinary
argument is written for programs that read their command line the usual
way: every `"` in it becomes `\"`. `cmd` doesn't read it that way and
passes the backslashes on. So `op read "op://vault/item"` reached `op`
with the backslashes and quotes in the argument, and the external editor,
whose file path tablecli itself puts in quotes, was given a path that
doesn't exist.

The three places now share one function (`shell::command`), which on
Windows gives `cmd` the line unchanged, inside one pair of quotes that
`/S` makes `cmd` remove again. Nothing changes on Unix.

This was found by reading, while porting a test to Windows, not seen on a
Windows machine. Three tests that only CI's Windows job can run check it:
`echo "a b" c` comes back with its quotes and no backslash; the same line
as an ordinary argument does come back with backslashes (the reason for
the change, and the sign that it can go if that ever stops); and an
"editor" that is `cmd`'s `echo` redirected into the quoted file writes the
file. The Windows build was type-checked before pushing.

### 2026-12-01 — Nix: `flake.lock` committed, macOS built again

With AWS-LC provided, the flake built on Linux in CI and
`nix run . -- --version` printed the version: the first passing Nix build
since the SQLite link fix. Two things follow.

`flake.lock` is now in the repository: the file that passing run wrote
(nixpkgs `nixos-unstable` of 2026-11-29). Without it every
`nix run github:tablecli/tablecli` took whatever nixpkgs was newest that
day, so a change there, like the hook that asked for a system AWS-LC,
broke the install for users before CI could see it. With it, users build
with the inputs CI built with, and moving to a newer nixpkgs is a commit
that the Nix workflow checks (`nix flake update`).

`macos-latest` is back in the Nix workflow's matrix. It was dropped while
the repository was private, where macOS minutes cost ten times as much;
the README offers the Nix install for macOS too, and nothing checked it.

### 2026-12-01 — Linux: a signal while the external editor is open ends the editor too

Found by the first Linux CI run of
`an_editor_killed_by_force_does_not_leave_its_terminal_mode`, which had
only ever run on macOS: the terminal was left in raw mode.

The editor is started through the shell (`sh -c "$VISUAL file"`), so that
values like `code --wait` work. On macOS `sh` replaces itself with the
last command, and the process tablecli holds is the editor. `dash`, which
is `sh` on Debian and Ubuntu, doesn't: it stays in between and waits. So
when tablecli was told to end (`SIGTERM`, a closed terminal) with the
editor open, it signalled that shell, the shell ended, and tablecli took
the editor for ended: the editor kept running with no one waiting for it,
and the terminal stayed in the editor's mode.

The shell line now starts with `exec` when the editor value is a plain
command, so the process started is the editor on every shell. A value
that needs the shell itself (`A=1 vi`, `cd dir && vi`, a pipe, a group)
is run as written, as before; for those the old limit remains. An editor
that itself starts another program and waits for it is beyond this too.

Checked in a Linux container (Debian, `dash` 0.5.12) against the old
behaviour: the new unit test failed there, and the CI failure reproduced
3 times in 3; with the change the 13 signal tests and the 4 process tests
pass on Linux and on macOS. That container run is also the first time the
process-group handling of milestone 26 (26.8) ran on Linux.

### 2026-12-01 — The edit tests wait for a run to finish, not only for quiet

`a_failed_apply_rolls_back_and_keeps_the_edits` failed once on the Linux
CI runner: the rows were committed, the edits not yet cleared. The tests'
helper handled messages until none came for 300 ms and took that for
"done"; on a busy machine the apply's last message came later. The helper
of the edit tests now keeps waiting while a tab is still running (for at
most 30 seconds). Reproduced by shortening the quiet time to 1 ms in that
one place (failed 1 time in 3 with the same assertion); with the new
helper and the same 1 ms it passed 15 times in 15. The other test modules
have helpers of the same kind and haven't failed; they are left as they
are and noted in the backlog.

### 2026-12-01 — Windows: three more tests assumed Unix

Found by the Windows job once it got further:

- `saves_at_the_same_moment_lose_nothing` (store): with six threads saving
  in a loop, one waited more than the five seconds a save is willing to
  wait for its turn, got "another tablecli is saving this file; try
  again", and the test took that for a failure. The wait polls, which
  isn't fair to whoever waits longest, and a Windows runner is slow
  enough to show it. Nothing was lost or written twice. The test now
  tries again when told to, and still requires all 240 saves to be there.
  For two people saving by hand the five seconds are ample.
- `an_untrusted_project_asks_before_anything_runs`: the test wrote a
  Windows path into a quoted TOML string, where `\U` starts an escape,
  and its password command was `sh` syntax. The command is now written as
  a literal string, in the syntax of the shell that runs it (`cmd` on
  Windows).
- `column_width_bytes_as_text_and_suspend`: it expected Ctrl+Z to suspend,
  which exists on Unix only.

### 2026-12-01 — `--demo` says why it can't replace the demo database

`tablecli --demo` deletes the previous demo file and builds a new one. The
result of the deletion was ignored, and Windows doesn't delete a file that
is open (in another tablecli showing the demo, for instance): the old file
stayed and the build failed on it with "table customers already exists".
A deletion that fails for any reason but "there is no such file" is now
the error, with the path and a hint. Found by the application's tests
running on Windows for the first time: the test builds the demo twice,
and the first connection, which closes on a thread of its own, still had
the file open. The test now waits for it.

### 2026-12-01 — CI shows every failing test in one run

The first runs on the public repository each stopped at the first failing
test program, and skipped the steps after it, so each fix uncovered the
next failure a run later. `cargo test` now runs with `--no-fail-fast` in
both jobs, and the later steps (the application's tests on Windows; the
ODBC plugin, MariaDB and the slim build on Linux) run unless the run was
cancelled. A failing run takes longer; a passing one is unchanged.

### 2026-12-01 — Rust 1.95 or newer; the AWS SDK's JSON reader updated for a security fix

GitHub's dependency alerts flagged `aws-smithy-json` 0.62.3, the JSON
reader of the AWS SDK that the DynamoDB and S3 support is built on
([GHSA-8ffr-xgwf-xj56](https://github.com/advisories/GHSA-8ffr-xgwf-xj56)):
deeply nested JSON makes it recurse until the stack runs out and the
process aborts. The advisory is written for servers; for tablecli it
means an endpoint that answers with such JSON on purpose could crash it.
That is a small risk for a client, but the fix is an update.

The fixed version, 0.62.7, and the crates it needs with it
(`aws-smithy-runtime-api` 1.22.1, `aws-smithy-types` 1.9.5,
`aws-smithy-async` 1.3.1, and two new small ones from the same project,
`aws-smithy-schema` and `aws-smithy-runtime-api-macros`, both Apache-2.0)
require Rust 1.94.1. With `rust-version = "1.92"` cargo's resolver kept
choosing older versions, which is also why the automatic update failed.
So the minimum supported Rust version goes from 1.92 to 1.95.

The cost falls on people who build from source with an older toolchain;
the released binaries, the installers and the Homebrew formula are
unaffected, and CI builds with the current stable. Only those five crates
moved in `Cargo.lock`; the rest of the SDK stays where it was. README,
CONTRIBUTING and the usage page say 1.95, and
[ADR 0014](docs/decisions/0014-erd-layout-engine.md), which set 1.92,
has a note.

### 2026-12-01 — The external editor's test reads the file mode with GNU `stat` first

The first Linux CI run failed in `external_editor_round_trip`. Its stand-in
editor wrote the temporary file's mode with `stat -f %Lp … || stat -c %a …`
(BSD first). GNU `stat` takes `-f` to mean "describe the file system":
it printed five lines about the disk, failed on `%Lp` as a file name, and
the fallback then added the mode, so the test compared six lines with
`600`. The mode itself was right. The order is now GNU first, whose `-c`
BSD `stat` rejects without printing anything. Checked with GNU coreutils
9.7 in a container (old order: six lines; new: `600`) and on macOS.

### 2026-12-01 — Nix: AWS-LC comes from nixpkgs

The flake's build failed in the first CI run since the repository became
public: `aws-lc-sys` stopped with "AWS_LC_SYS_USE_SYSTEM=1 requires a
system-installed AWS-LC, but none was found". nixpkgs' cargo setup hook
sets that variable for every Rust package (as it sets
`LIBSQLITE3_SYS_USE_PKG_CONFIG=1`, the reason SQLite is already a build
input), so the crate no longer builds its own copy. `pkgs.aws-lc` is now a
build input, which is how packages in nixpkgs itself answer the hook.
Not built on a machine with Nix before the commit: the Nix workflow, which
runs when `flake.nix` changes, is the check.

### 2026-12-01 — Windows: the test of simultaneous saves allows the lock file

The first Windows CI run failed in one test,
`saves_at_the_same_moment_lose_nothing`: all 240 saves from six threads
were kept, which is what the test is for, and then its last check, "no
other file is left in the folder", found `.connections.toml.lock`. That
file is how the connections file is locked on Windows (a folder can't be
locked there as it is on Unix), and it stays by design. The check now
allows it where the lock is a file. So the Windows lock from milestone 26
has now run for real, and holds.

### 2026-12-01 — The repository is public, in the `tablecli` organization

The repository moved from a personal account to an organization of the
project's own name, `github.com/tablecli/tablecli`, and was made public.
The reason is the addresses people copy: `brew install
tablecli/tap/tablecli`, `nix run github:tablecli/tablecli` and the
installer URLs are hard to change once they are in shell histories and
blog posts, and moving before the first release costs nothing (GitHub
redirects the old address, but a tap's name doesn't redirect). An
organization also gives the Homebrew tap, and later a website or plugin
repositories, a place next to the code.

Every live reference now names the new address: README, CONTRIBUTING,
SECURITY, the issue template links, `Cargo.toml` (`repository`,
`homepage`), `flake.nix`, the crash report's issues link, the usage and
comparison pages, and the tap in `dist-workspace.toml` (with
`release.yml` regenerated by `dist generate`; one line differs). Earlier
entries in this log keep the address they were written with.
`docs/plans/milestone-19.md` lists what is left now that it is public.

### 2026-12-01 — Windows: test helpers used only by Unix tests are built only there

Four helpers in test code (`starts` and `path_values` in the plugin host's
tests, `ExternalEdit::wait` and `run_external_editor` for the external
editor's tests) are called only by tests marked `#[cfg(unix)]`. On Windows
they were unused, and CI builds with `-D warnings`, so the Windows job
would have stopped at the first of them. They are now compiled on Unix
only, like the tests that call them. Found by type-checking the workspace
for `x86_64-pc-windows-msvc` before the first Windows CI run; nothing was
linked or run there, so that run is still the first real one.

### 2026-11-30 — README Nix install and plan statuses updated for going public

`README.md` now lists `nix run github:tgdn/tablecli` under Install (`19.4`),
`docs/plans/milestone-14.md` marks `0.1.0-rc.3` (14.4) as Done, and
`docs/plans/milestone-19.md` lists the GitHub repository steps to run once
the repository is switched to public.

### 2026-11-30 — cargo-deny check added to CI

The Linux CI job now runs `EmbarkStudios/cargo-deny-action@v2` (`cargo deny
check`) on every push and pull request to verify dependency advisories,
licences, bans and sources against `deny.toml`.

### 2026-11-30 — Workspace crates carry versions for packaging

Each publishable workspace dependency in `Cargo.toml` now declares its
version alongside its `path`, so `cargo package` succeeds across the whole
workspace in preparation for publishing to crates.io (`19.5`).
`tablecli-testdb` (`publish = false`, used only as a dev-dependency) stays
path-only, and `deny.toml` tightens `wildcards` from `"allow"` to `"deny"`
with `allow-wildcard-paths = true` for that dev-dependency.

### 2026-11-23 — Milestone 26 put together and checked

The four branches of [milestone 26](docs/plans/milestone-26.md) were put
on one, and every defect of the plan was run again on the combined code:
in a terminal against SQLite, MySQL 8.4 and SQL Server 2022, with two
running instances for the connections file, and with a release build for
the crash. Nine tasks are done; all nine defects had reproduced. Checking
found three things the first round had not: the word that the server
ended a transaction was replaced by the statement's own error, the SQL
Server question after every read changed `@@ROWCOUNT` for the next
statement and doubled a read's round trips, and a session's first
statement was still an exception to the fix for that. Each has its own
entry below. The plan says what was built differently from what it
proposed, what was checked and how, what was not verified (Windows; the
process groups on Linux), and what goes to the backlog.

### 2026-11-23 — SQL Server: a session's first read is a read like any other

The entry below left one case out: whether implicit transactions are on
was learned after a session's first statement, so that statement was
always followed by the question. A script whose first statement is a
read (`tablecli … -e "select n from t; select @@rowcount"`) still got 1
for the count. The setting is now asked when the session is opened or
reopened, one round trip a session instead of one after its first
statement, and the first statement is treated like the rest.

### 2026-11-23 — Usage: lost sessions and the transaction mark, for every database they apply to

The usage page described a session lost inside a transaction for
Postgres only, and said nothing of a transaction the server ends by
itself. It now says what 26.1 and 26.2 do: the loss is reported on MySQL
and SQL Server too, and on SQLite, MySQL and SQL Server the mark follows
what the server says after each statement, with the cases a user is most
likely to meet (DDL in MySQL, a cancelled change in SQLite, `XACT_ABORT`
in SQL Server) and what the status line says then.

### 2026-11-23 — The end of a transaction is said together with the statement's own error

When the server ends a transaction that no statement of the user's ended
(26.2), the status line says so. A statement that failed after an earlier
result set of the same run, or inside an apply, put its own message in
the status line right after, and the word about the transaction was never
seen: a trigger raising `ROLLBACK` in SQLite left "Statement 4/4 failed"
and nothing else. Both are shown now, the transaction first, since the
statement's error is also in the results pane and the status line may be
cut short.
### 2026-11-23 — SQL Server: a plain read isn't followed by the transaction question

Since the change "Connections say whether a transaction is open" the SQL
Server adapter asked `@@TRANCOUNT` after every statement, also after a
read. That doubled the round trips of the commonest statement (every
page of a browsed table, every small read: one more network round trip
each), and it changed what the user's next statement saw: `select n from
t` (3 rows) then `select @@rowcount` returned 1 instead of 3. That entry
said a read costs one more round trip; that is no longer so for a plain
read.

Now the question isn't asked after a read that succeeded when the text
can't have changed the transaction (it starts with `SELECT` or `WITH`
and has none of the words that open, end or run something:
`BEGIN`, `COMMIT`, `ROLLBACK`, `SAVE`, `EXEC`, `EXECUTE`, `SET`,
`INSERT`, `UPDATE`, `DELETE`, `MERGE`, `INTO`, `OPENQUERY`,
`OPENROWSET`, `OPENDATASOURCE`), the transaction state is known, and
implicit transactions are known to be off. Whether they are is learned
with no extra round trip, in the question asked after other statements
(`@@OPTIONS & 2`); a new or reopened session asks after its first
statement. With `SET IMPLICIT_TRANSACTIONS ON`, where a read opens a
transaction, reads are asked again. `:explain analyze`, which runs the
statement, now leaves the transaction state right too, asked in the
batch that switches the plan setting off.

Measured as before (2,000 statements each, four rounds, release build,
on a new local SQL Server 2022 container, so the numbers compare with
each other better than with the earlier ones): `SELECT 1` 0.49–0.51 ms
a statement, an `UPDATE` (statement plus the question) 0.94–0.98 ms.
The server's count of requests read from the session shows one per
plain read and two per other statement. Completes 26.2; see the
amendment to [ADR 0012](docs/decisions/0012-sqlserver-driver.md).

### 2026-11-22 — MySQL, SQL Server: a session lost inside a transaction is reported

Milestone 25 made Postgres say so when the session is lost with a
transaction open. Seen before this change, on MySQL 8.4 and SQL Server
2022: `BEGIN`, an `INSERT`, then another session ends this one with
`KILL`. On MySQL the next statement failed with "connection closed" and
so did every statement after it, for good, while the transaction mark
stayed. On SQL Server the next statement failed with an I/O error, the
one after ran on a new session and committed on its own, the `COMMIT`
failed with "no corresponding BEGIN TRANSACTION", and the mark stayed;
a cancel that cost the session said the transaction was gone, but as an
ordinary error, so the mark stayed too.

Now both work as Postgres does: the statement that finds the session
lost with a transaction open fails with `TransactionLost`, saying the
transaction was rolled back and nothing of it committed (or, lost during
a `COMMIT`, that it isn't known whether it committed); the mark is
cleared, and the next statement runs on a new session. A statement that
wasn't sent yet isn't run. Without a transaction open the statement that
meets the closed session fails with its own error and the next one runs
on a new session, without a word: MySQL now opens a new session at all
(and `KILL QUERY` names it), so a server restart or `wait_timeout` no
longer leaves the connection failing until it is opened again by hand.
The core gives adapters the two messages
(`Error::transaction_lost_before`, `Error::transaction_lost_during`).
See the amendments to [ADR 0012](docs/decisions/0012-sqlserver-driver.md)
and [ADR 0019](docs/decisions/0019-row-limit-on-the-server.md).

### 2026-11-22 — The "transaction open" mark follows the server where the server says

The mark of an open transaction (and Manual mode, which opens a
transaction for a run only when none is open) followed the words of the
statements. Seen on real servers before this change, through the
application: in SQLite a cancelled `INSERT` inside a transaction rolled
all of it back and the mark stayed, so the next statements committed on
their own while `TRANSACTION OPEN` was shown; in MySQL a `CREATE TABLE`
committed the open transaction, the mark stayed, and `:rollback` rolled
back nothing; in SQL Server `BEGIN TRY` showed a transaction as open, the
first `COMMIT` of two nested `BEGIN TRANSACTION`s cleared the mark of a
transaction still open, `ROLLBACK TRANSACTION t1` (the transaction's own
name) left the mark of one that had ended, and so did an error with
`XACT_ABORT ON`.

Where the connection says whether a transaction is open after a
statement (SQLite, MySQL, SQL Server), the mark now follows that,
whether the statement succeeded or failed; elsewhere the words decide as
before. When the transaction ends and no statement of the user's could
have ended it (no `COMMIT`, `ROLLBACK`, `END`, `ABORT`, `RELEASE` or `XA`
in it), the status line says the server ended it, that DDL commits and a
cancel or an error can roll back, and that statements now commit on their
own (or, in Manual mode, that the next run opens a new transaction). A
transaction the server opened without the words saying so (a `SAVEPOINT`
outside one in SQLite, `SET autocommit = 0` in MySQL, a `BEGIN
TRANSACTION` inside a `BEGIN TRY` block) now shows as open. Completes
26.2.

### 2026-11-22 — A statement's result carries the transaction state of that moment

The task that runs a tab's statements now asks the connection whether a
transaction is open right after each statement and sends the answer
with the statement's result. Asking later, when the application handles
the result, could see a later statement's state: a run goes on to its
next statement while the screen catches up, so a `COMMIT` that follows
an `INSERT` in the same run could make the `INSERT` look like the end of
the transaction. Nothing uses the answer yet. Part of 26.2.

### 2026-11-22 — Connections say whether a transaction is open

A connection can now say whether a transaction is open on its session
after the statement it just ran, failed or not
(`Connection::transaction_open`, `None` by default: the connection can't
tell). It answers from what it learned while the statement ran, without
asking the server again when asked. Whether a transaction is open has so
far been worked out from the words of the statements, and the server
doesn't always agree: SQLite rolls the whole transaction back when an
`INSERT`, `UPDATE` or `DELETE` in it is cancelled, MySQL commits it before
DDL, SQL Server keeps one open after the first `COMMIT` of two nested
`BEGIN TRANSACTION`s, ends it on `ROLLBACK TRANSACTION name` with the
transaction's name, and on an error with `XACT_ABORT ON`.

- SQLite answers from its autocommit state, at no cost.
- MySQL answers from the status flags the server sends with each reply,
  at no cost after a statement that succeeded. An error reply carries no
  flags, so after a failed statement it asks with `SHOW COUNT(*)
  WARNINGS`: one round trip, and unlike `DO 0` it leaves the error for a
  `SHOW WARNINGS` of the user's.
- SQL Server answers from `@@TRANCOUNT`. After a statement without a
  result set it was already asked for `@@ROWCOUNT`, and both now come in
  that one query: no extra round trip. After a statement with a result
  set, and after a failed one, it costs one more round trip. Measured on a
  local SQL Server 2022 container (2,000 statements each, four rounds):
  `SELECT 1` went from 0.43 ms to 0.85–0.93 ms a statement, an `UPDATE`
  stayed at 0.76–0.94 ms (0.85–0.87 ms before, within the noise). Over a
  network a read costs one more network round trip.

DuckDB, Postgres (whose driver doesn't expose the server's transaction
status) and plugins don't say; for them the words decide as before. Part
of 26.2; the application uses it in the next change.

### 2026-11-22 — `BEGIN TRY` and `BEGIN … END` don't open a transaction

Whether a statement opens a transaction was read from its first word:
any statement starting with `BEGIN` did. In SQL Server `BEGIN TRY … END
TRY`, `BEGIN … END` and `BEGIN DIALOG` are blocks, so running one showed a
transaction as open that wasn't, and in Manual mode the next run opened
none. `BEGIN` now opens a transaction alone or followed by what follows
it in a transaction statement of some dialect (`WORK`, `TRANSACTION`,
`TRAN`, `DEFERRED`, `IMMEDIATE`, `EXCLUSIVE`, `ISOLATION LEVEL`, `READ
ONLY`/`READ WRITE`, `[NOT] DEFERRABLE`, `DISTRIBUTED`); followed by
anything else it is taken for a block. The Postgres adapter, which uses
the same rule to know whether it is inside a transaction, sees no
difference: none of its transaction statements changed. Part of 26.2.
### 2026-11-22 — An apply without a transaction says what was applied (26.4)

On a connection without transactions (ClickHouse, DynamoDB, ODBC) an
apply of grid edits runs its statements one after the other. When a later
one failed, the status line said "Not applied … the edits are kept", as
with a transaction, though the earlier statements had been applied and
stayed; the grid kept every edit as pending, so applying again would have
repeated them (an `INSERT` twice). A test with SQLite presented as a
database without transactions reproduced it.

Now the status line says how many changes were made before the failure,
that they stay, and how many were not made, and the rows are read again,
so the grid shows the table as it is and nothing is applied twice; the
changes not made have to be made again. Keeping only those as pending was
the alternative, but an applied `INSERT` has no key the grid knows and an
applied `DELETE` would have to leave the grid, so reading again is the
one answer that is always right. When the first statement fails nothing
was changed, and the edits stay to be corrected, as with a transaction.
The review says that the statements run one by one there. With a
transaction nothing changes.

### 2026-11-22 — One run at a time on a connection (26.3)

Tabs on the same connection share its session, and each ran on its own.
On Postgres, a query run in one tab (read through a cursor inside a
`BEGIN … COMMIT` of its own) while another tab applied grid edits
committed the first edits; a later edit failed, the rollback rolled back
nothing, and the message said nothing had been changed. A test reproduced
it on a multi-threaded runtime, as the application runs. On MySQL and
SQLite, `Esc` in the second tab cancelled the first tab's statement.

A connection now runs one thing at a time: a run (with the `BEGIN` it
opens and the `ROLLBACK` after a failure), an apply, an import, an export
that reads the rows again, a plan. A run asked for while another has the
connection waits for its turn: its tab shows it, the status bar says what
it waits for, and nothing of it is sent. `Esc` (or closing the tab) gives
up the wait and leaves the other run alone. Whether a waiting run opens a
transaction is decided when it starts, since another tab may have opened
one meanwhile. The query timeout doesn't count the wait. An import, an
export or a plan asked for while the connection is busy is refused with a
message saying what runs; a run no longer refuses to start during an
import, it waits. An open transaction doesn't hold the connection between
runs, and catalog loads don't wait. The trade-offs are in
[ADR 0003](docs/decisions/0003-async-streaming-execution.md).
### 2026-11-22 — Editing a project connection keeps its relative path

A project connection's relative SQLite or DuckDB `path` is opened from the
project's root, so the app keeps it resolved to an absolute path for
connecting. The edit form was filled from those resolved values, and
saving wrote them back: one edit put this machine's absolute path into
the shared `.tablecli/connections.toml`, a personal path in a file
committed to git and a broken connection for everyone else. This dates
from when project connections became editable (milestone 20); 25.7 moved
the resolution into one place without changing it. Now the form shows
and saves the path as the file has it (or as typed: another relative
path stays relative, an absolute one stays absolute), and only
connecting, including the form's Test button, resolves it against the
project's root. A connection moved from the project to the user's own
file is written there resolved, since a relative path would lose its
anchor; one moved into the project is kept as typed. The form's
defaults (`create`, `read_only`, `environment`, `confirm_writes`) are
still written on every save, to either file, as the form has always
done.

### 2026-11-22 — The trust dialog shows what a connection loads and where it connects

The dialog before a project's connections are used listed the commands
they run and the environment variables they read. A connection file can
do more: an ODBC connection string with `Driver=/path/to/library` loads
that library into the plugin process (shown by hand: a library whose
constructor writes a file did, after `--trust-project`), an `endpoint`
that isn't the service's own sends signed requests to a host the file
chose, and nothing showed where any connection connects. The dialog now
lists every connection with its adapter and all its settings as written
(passwords never shown), and, with the commands, every file a setting
names, whether a database file, a socket or a driver library, with
whether it is inside the project. It is generic over adapters: it uses
only what adapters already declare (which options are secret, which
name a file) and recognises other paths by their form, so a new adapter
or plugin needs nothing. Its text is wrapped to the screen and scrolls
with the arrows, page keys, Home/End and the wheel, so all of it can be
read on a small terminal before `y`; control characters and the
invisible characters that reorder text are escaped, also in connection
names, which weren't before. `--trust-project`'s help says what
trusting allows and that nothing is shown first. See the amendment to
[ADR 0017](docs/decisions/0017-project-trust.md).

### 2026-11-22 — Saving connections keeps what was written to the file meanwhile

The connections file was read at start and written whole at every save,
so a connection added by a second instance, by hand or by a `git pull`
after the start was lost at the next save of the first instance. A save
or delete now applies its one change (add, replace, remove) to the file
as it is on disk at that moment. Two instances saving at once both keep
their change: the change is made under an exclusive lock, taken on the
folder itself on Unix so that no lock file appears in a project's
repository (Windows, which can't lock a folder, uses a
`.connections.toml.lock` file next to it). The lock is `std::fs::File`'s
own, so no dependency was added; the wait is bounded at five seconds,
then the save fails saying another tablecli is saving. Compare-and-retry
without a lock was rejected: there is always a moment between the check
and the rename in which another save is lost. A file that no longer
parses (a half-finished hand edit, a newer format) is not overwritten:
the save fails and says why. A connection moved between the user's file
and the project's is now written to its new file before it is removed
from the old one, so a failure in between leaves it in both rather than
in neither.

The project's file is not merged: tablecli keeps a trusted project
trusted after its own write, and a merged write would trust whatever the
pull brought without showing it. When the project's file differs from
what was read, the save is refused, nothing is written or trusted, and
the message says the file changed and will be reviewed when tablecli is
opened in the project again. See the amendment to
[ADR 0017](docs/decisions/0017-project-trust.md).

### 2026-11-22 — Saving connections never follows a link at its temporary file

`connections.toml` is written to a temporary file that is then renamed
over it. That file was named after the process id and opened with
create-and-truncate, which follows a symbolic link. A project's
`.tablecli` folder comes from a repository, which could ship links at
those names (process ids are few and easy to cover): saving a project
connection then overwrote whatever file the link pointed to, outside the
repository. The temporary file now has a random part in its name and is
created new, failing instead of following anything already there. Found
while working on 26.6 and 26.7 of milestone 26.

### 2026-11-22 — `:save` in a project doesn't write through a symbolic link

`:save name` in a project wrote `.tablecli/queries/name.sql` with a plain
write, which follows links. A repository could ship `queries/name.sql` as
a link to a file outside it, or `queries` itself as a link to another
folder, and the next save of that query overwrote the link's target.
Saved queries need no trust, so this worked in a project nobody had
trusted. Now the query is written to a new temporary file in the folder
and renamed over `name.sql`: a link of that name is replaced, its target
is left as it was, and a crash leaves the old query or the new one, never
half of one. A `queries` folder that leads outside the project (or
nowhere) is refused, saying why; a link to a folder inside the project
still works. When `.tablecli` itself is a link, the project is the folder
it leads to (that is the folder opened, trusted and listed), and saves go
to that folder's own `queries`. Deleting a query already removed a link
and not its target; a test now says so. Reading a query through a link
is unchanged. The user's own saved queries live in `state.db` and are not
affected.
### 2026-11-22 — A plugin that doesn't answer `describe` is asked once (26.9)

A plugin that says it answers `describe` (a connection's label) and
doesn't, or answers with an error, was started again at every frame the
connections dialog drew: half a second and a process each time, for each
such connection (seen: a second call took 0.5 s and started a second
process; in the TUI, ten keys in the dialog started the plugin six more
times). The label is now asked once per set of values, and what came of
it is kept for the run like an answer: the label, or that there was
none, in which case the generic label stays. The question runs in a
thread of its own: the frame waits for it at most half a second, as
before, and the thread waits up to the 20 s a slow first start may take
(on macOS after a rebuild), so a label that comes late is shown from
then on rather than lost. Retrying a failure later was left out: after
20 s a plugin that hasn't answered isn't slow, and every retry would
stall a frame again.

The same was true of `parse_target`, which the connections dialog asks
for each Docker container it lists, at every frame: a plugin serving one
of those databases was started each time. Its answers (values, or "not
mine") are now kept per target for the run, with their secrets still
wrapped; a failure isn't kept, so a later use asks again, as before.
`docs/plugins.md` says what is kept.

### 2026-11-22 — What `before_connect` and `ssh` started ends with tablecli (26.8)

A `before_connect` command runs through `sh -c`, and stopping it killed
the shell only: with `sleep 300 | sleep 300`, `a && b` or a child in the
background, the shell's children kept running (and kept their port)
after the connection closed, after quitting and after `SIGTERM`; `ssh`
left its `ProxyCommand` behind the same way. And the release build
aborts on a panic, so nothing was dropped: a crash left every tunnel and
command running. All of it was seen before the fix, from a terminal and
as a test.

On Unix the command, and `ssh`, now run in a process group of their own
(`process_group(0)`), and the whole group is stopped: asked with
`SIGTERM` (and `SIGCONT`, for a member that is stopped), killed with
`SIGKILL` if anything is left half a second later. On exit every group
is asked at once and they share that half second. The signals go
through `rustix`, already a dependency, without `unsafe`. The panic
hook stops everything before it restores the terminal and writes the
report, waiting for no lock (`try_lock`; a list or a process held
elsewhere, or poisoned, can't hang it) and giving the groups a fifth of
a second; it does so wherever a panic aborts, and on the main thread in
a build that unwinds, where a task's panic is caught and tablecli goes
on. `-e`/`-f` get the same in front of the default panic report. The
hidden `--crash` flag can now panic later, on the UI's thread or in a
task (`--crash=main:3`, `--crash=worker:3`), so that this can be tried
with a connection open.

What a group of its own changes: the command is no longer in the
terminal's foreground, so it can't read from the terminal. In the TUI it
never could in practice (stdin is `/dev/null` and tablecli owns the
terminal), but with `-e`/`-f` a command that asked for a passphrase on
`/dev/tty` used to work and is now stopped by the system; tablecli sees
the stop and fails at once with `wants to read from the terminal`
rather than after the 20 s wait. The group also no longer gets the
terminal's hang-up by itself, only through tablecli, which handles
`SIGHUP`. A command that finished by itself by the time the port
answered (`docker compose up -d`, or one that starts something in the
background and returns) is left alone, as before. `kill -9` of tablecli
can't be covered, and `docs/usage.md` says so. Windows keeps stopping
the process itself: `cmd /C` has the same shape, but no code that was
never run there was added.

### 2026-11-22 — Plan: milestone 26, what the review traced and did not reproduce

Milestone 25 left two lists of findings that were read out of the code
and never reproduced. Nine of them touch something tablecli promises (a
transaction shown as open is open, "nothing was changed" is true, the
trust dialog shows what a project file can do, a save writes only what
it was asked to, nothing started is left running) and are planned as
[milestone 26](docs/plans/milestone-26.md). Each starts with reproducing
it: what can't be reproduced gets no fix, only a note of what was tried.
The rest stays in the backlog: none of it loses data without saying so.

### 2026-11-22 — Milestone 25 put together and checked

The six branches of milestone 25 were put on one, and every defect of
the plan was run again on the combined code, on real servers where it
had been seen on one. That found two things the first round had not
finished, each fixed in a commit of its own: `EXEC('…')` still ran on a
read-only SQL Server connection (a word before a parenthesis was taken
for a function), and the TUI still refused its own view when opening a
data file read-only. The plan now says what was built differently from
what was planned and why, what was checked afterwards, and what goes to
the backlog: the findings that were traced and not reproduced, and what
was seen while fixing. Plan: [milestone 25](docs/plans/milestone-25.md).

### 2026-11-22 — TUI: `--read-only` opens a data file too (completes 25.5)

25.5 let headless mode open a data file under `--read-only` and left the
TUI: `tablecli --read-only s.csv` started with `Not run: read-only
connection: CREATE isn't allowed`, and `select * from s` had nothing to
read. The view that opens the file went through `App::run` like a
statement the user typed. The run that opens the file now names its
first statement, the view, in a one-shot field that the next run takes
whatever becomes of it; the read-only check skips that statement only,
and only when it is the text tablecli built, so no later run, and no
other statement of that run, gets past the check. That run also goes
straight to running, past the write confirmation of a production
connection, which is for the user's writes too. Only a data file given
on the command line takes this path: restored tabs only put text back,
and the Files adapter opens its files without a statement.

### 2026-11-22 — Read-only: `EXEC('…')` after a read is refused, completing 25.2

Verifying 25.2 on SQL Server 2022 found `select 1 exec('delete from
dbo.r2')` still ran under `--read-only` and emptied the table. The check
leaves out a word followed by `(`, so that string functions such as
`replace(…)` pass, and `exec(` and `execute(` went with them; in T-SQL
they aren't calls but run a string as a batch (with `AT server`,
elsewhere). For the SQL Server and ANSI dialects they now count with
their parenthesis, `EXEC (@sql)` and `EXEC(@a + @b)` included. Each
writing word followed by `(` was gone through, per dialect: the
`TSQL_STATEMENTS` words were already counted in any form; `INSERT (`,
`MERGE (`, `UPDATE (`, `DELETE (` and `TRUNCATE (` can't start a T-SQL
statement (`UPDATE()` is the trigger function, `insert(` and
`truncate(` MySQL's string and number functions, which still pass); a
later `CALL(…)` can't follow a read in MySQL, which needs `;` between
statements, and a first word is checked whatever follows it; Postgres
`EXECUTE stmt(1)` has a name between the word and the parenthesis, so
it was refused already. While there, `OPENQUERY`, `OPENROWSET` and
`OPENDATASOURCE` were added to the functions refused by name, beside
`dblink`: they run a query on another server, which can write there.
`docs/usage.md` says so.

### 2026-11-22 — SQLite: rows affected doesn't count what triggers did (25.24)

The count after a statement was the difference of `total_changes()`
before and after it, which also counts the rows its triggers and
foreign-key actions changed: a one-row `UPDATE` on a table whose trigger
inserts two rows elsewhere printed `3 rows affected`, and a `DELETE` of
one parent row with three cascading children printed 4. It is now
SQLite's `changes()`, the statement's own count, which leaves those out.
`changes()` alone isn't enough: it keeps the count of the last `INSERT`,
`UPDATE` or `DELETE` through any statement that changes nothing, so a
`CREATE TABLE` after an `INSERT` would repeat it. The difference of
`total_changes()` still decides whether the statement changed anything
at all, and only then is `changes()` reported (never more than that
difference). `INSERT ... RETURNING` reports its own count with its rows,
also when the row limit stops reading early, since SQLite makes every
change on the first step. A `DROP TABLE` that deletes rows through
foreign keys reports the rows of the dropped table, as SQLite counts
them.

### 2026-11-22 — DynamoDB: the columns come from the first page that has items (25.23)

A filtered PartiQL scan reads a megabyte per page, and a page whose
megabyte matches nothing comes back empty with a token for the next. The
adapter fixed the result's columns on the first page whatever it held,
so when that page was empty there were no columns and every item found
later was shown as an empty row. The columns now come from the first
page that has items, the table's keys are asked for only then, and pages
that never hold an item give an empty result, as one empty page did.
Traced in the code first; DynamoDB Local shows it too: with 1.5 MB of
items that don't match, and the one that does being the last a scan
reads, the first page is empty with a token. The paging moved out of
`execute` into a function that takes the page fetch and the key lookup
as closures, so a unit test runs it on scripted pages without a server;
the integration test builds that table on DynamoDB Local (the item read
last is found by scanning first, so it doesn't depend on the order the
store keeps). Left as before: attributes that only items of later pages
have are not shown, since the columns are fixed once rows are on screen.

### 2026-11-22 — ClickHouse: Strings that aren't UTF-8, and integers wider than 64 bits (25.22)

`SELECT number, MD5(toString(number)) FROM numbers(3)` failed as a whole
with "stream did not contain valid UTF-8": ClickHouse writes a `String`
(or `FixedString`) as the bytes it holds, and the adapter read the
response as lines of text. And `toInt128(...)` at its maximum showed
`170141183460469230000000000000000000000`: with
`output_format_json_quote_64bit_integers=0` the server writes integers of
128 and 256 bits as bare numbers, which `serde_json` reads as `f64`.
The adapter now reads lines as bytes and splits a row into its cells'
raw text itself (a small scanner for the one array ClickHouse writes per
row), so `serde_json` no longer sees cells. A `String` whose bytes are
UTF-8 is text, as before; one whose bytes aren't is shown as bytes
(`\xcfcd20…`), and the rest of the row and result with it. A number
keeps the digits the server wrote: a wide integer is shown in full,
arrays, tuples and maps are the server's own JSON text, so the wide
integers inside them keep every digit too. Showing such a String as text
with the invalid parts marked (U+FFFD, also what
`output_format_json_validate_utf8` would do on the server) was the other
way: it reads well for text with one stray byte, but it destroys a hash
or any binary value, which is what a String that isn't UTF-8 mostly
holds, while bytes lose nothing and export as bytes. Inside an array,
tuple or map, and in the catalog (names may hold any bytes in
ClickHouse), the parts that aren't UTF-8 are marked, since those are
shown as text. Quoting the 64-bit integers instead
(`output_format_json_quote_64bit_integers=1`) would have kept the digits
at the top level only by turning every number in a container into a
quoted string; enabling `serde_json`'s `arbitrary_precision` would have
changed number handling for the whole workspace. The unit test now feeds
lines as a ClickHouse 25.8 server writes them (the Int128 case had used a
quoted string the server doesn't send with these settings); the
integration test runs both statements, wide integers inside `Array`,
`Tuple`, `Map`, `Nullable` and `LowCardinality`, `Decimal128` and
`Decimal256`, `Int64` and `UInt64` at their limits, and a table whose
name isn't UTF-8. See [ADR 0011](docs/decisions/0011-clickhouse-over-http.md).

### 2026-11-22 — DuckDB: a result is told from a row count by the statement, not a column name (25.21)

DuckDB answers an `INSERT`, `UPDATE`, `DELETE`, `MERGE` or `COPY` with
one BIGINT column named `Count`, and the adapter took any result of that
shape for a row count: `select count(*) as "Count" from range(42)` printed
`42 rows affected`, and `select range as "Count" from range(5)` printed
nothing at all. The driver knows the statement's type but keeps it to
itself, and reaching it through DuckDB's C API would take `unsafe`, which
the workspace denies. So DuckDB's own parser is asked, and only when the
statement has that one-BIGINT-column shape: `json_serialize_sql`
serializes queries (`SELECT`, `FROM`, `VALUES`, `WITH`, `SHOW`,
`DESCRIBE`, ...) and refuses everything else. A query streams as rows,
whatever its column is called. Anything else runs whole, and the count
DuckDB reports for it (nonzero only for a statement that changes rows)
is the rows affected; a result of one row holding 0, or none, under the
name `Count` is a statement that changed nothing. Classifying by the
first keyword was the other way, and was rejected: `WITH` before an
`INSERT`, comments and DuckDB's `FROM`-first queries make it a parser of
its own. What remains ambiguous: `INSERT ... RETURNING x AS "Count"` that
returns exactly one 0 is taken for "nothing changed"; a statement that
isn't a query but streams a large one-BIGINT result (`EXECUTE` of a
prepared query, `CALL`) is read whole before it's shown.

### 2026-11-22 — DuckDB: NULL-typed parts of lists and structs, `TIME_NS` and the rest of the types (25.20)

`select [null]`, `select {'a': null}`, a JSON file holding
`{"a":[null],"b":{"c":null}}` and any `TIME_NS` value ended the DuckDB
plugin ("connection closed"), or the whole app with DuckDB built in: the
driver's row API (`Row::get`) panics on an Arrow type it has no
conversion for, and the adapter's guard only caught a NULL-typed column
at the top level. Reading the driver showed more of the same: string and
list views (`SET produce_arrow_string_view` / `arrow_output_list_view`),
other interval and dictionary kinds, Decimal256, and invalid UTF-8 all
end in `unreachable!`, `unimplemented!` or `expect`. The adapter now
steps DuckDB's Arrow chunks itself (`Statement::step`, still streaming)
and converts every cell in a new module, `cells.rs`: the Arrow types
DuckDB gives, decoded; anything else through Arrow's own formatter; and
what even that can't show, as its type name. Nothing there panics on
data. Each column carries its DuckDB type tree down to the nested parts,
which also fixes what Arrow alone can't tell: a UHUGEINT inside a list
(Arrow gives it the shape of a signed HUGEINT, so a large one came out
negative), BIT shown as `101` instead of its internal bytes, BIGNUM as
its digits instead of an encoding, and, with `arrow_lossless_conversion`,
UUID and HUGEINT as values instead of 16 bytes. Casting in SQL was the
other way and was rejected: the adapter would have to rewrite the user's
statement around every column whose type tree holds such a part, and
statements other than a `SELECT` can't be wrapped. The test that goes
through the types now runs every column of DuckDB's `test_all_types()`
alone and inside lists, nested lists, arrays, structs, maps and unions,
and again with the settings that change the Arrow types. Left as before:
`TIME_NS` and `TIMESTAMP_NS` are shown to the microsecond like other
times; `TIMETZ` arrives through Arrow without its offset; a `VARIANT`
column is refused by the driver with an error before anything is read.
See [ADR 0004](docs/decisions/0004-value-representation.md).
### 2026-11-22 — `--help` names `--paths` (25.8)

The help for `--log` said the log goes to the state directory, "see
`tablecli paths`": there is no such command, and `tablecli paths` would
try to open a connection or file named `paths`. The flag is `--paths`,
and the help now says so; a test holds the help to it.

### 2026-11-22 — Headless: a project connection's relative path is the project's (25.7)

Known since milestone 20: the TUI resolved a project connection's
relative SQLite or DuckDB `path` against the project's root, `-e` and
`-f` against the working directory. Started from a subfolder holding a
file of the same name, headless mode read or wrote that file instead,
without a word. The resolution now lives in one place,
`Project::connections`, which the TUI and headless mode both take the
project's connections from, so they can't drift apart again. The rule
is the TUI's, unchanged: a relative path that holds no `:` (not
`:memory:`, a URL or a Windows drive) is joined to the folder that holds
`.tablecli`.

### 2026-11-22 — Table format: control characters in column names (25.6)

Headless mode's table format, the default on a terminal, escapes
control characters in cells (`x\x1b[31mRED`) so that data can't send
escape sequences to the terminal, but wrote column names as they came:
`select 1 as "a<ESC>[31mRED"` coloured the rest of the output red, and a
name is as much the database's text as a value is (a view's column, a
query someone else wrote). Column names now go through what cells go
through: control characters escaped, line breaks and tabs as spaces,
cut at 60 columns, and the column widths are measured on that text. CSV,
TSV and JSON keep names exactly as they are: they are data for programs,
and their own quoting applies.

### 2026-11-22 — `--read-only` with a data file; a byte-order mark in a `-f` file (25.5)

`tablecli --read-only s.csv -e "select * from s"` was refused with
`CREATE isn't allowed`: headless mode put the view tablecli creates to
open the file in front of the user's SQL, and the read-only check took
it for the user's. And a `-f` file that starts with a UTF-8 byte-order
mark, as some Windows editors write, was refused under `--read-only`
(`﻿SELECT isn't allowed`): the mark was glued to the first word. The
view is now a setup statement of the run, executed after connecting and
before the user's statements, neither checked nor printed; the user's
own statements are checked as before. A leading byte-order mark is
dropped from the text before it is split, for `-f`, `-e -` and `-e`
alike. With the view through, DuckDB itself refused: it can't open an
in-memory database read-only. The DuckDB adapter now opens `:memory:`
as it is, as the Files adapter already did: there is no file to
protect, and `docs/usage.md` already lists in-memory DuckDB among the
connections that rely on tablecli's check alone. That also lets
`--read-only duckdb::memory:` connect at all. Left out: the TUI runs
the same view through its own read-only check when a data file is opened
with `--read-only`, which is code outside headless mode.

### 2026-11-22 — Headless: a saved connection's read-only setting is enforced (25.3)

With `-e` or `-f`, only `--read-only` turned tablecli's read-only check
on; the TUI checks the flag or the connection's own setting. A saved
SQLite connection with **Read only** ticked ran `create temp table z(a);
insert into z values (1); select * from z` and exited 0: the file was
opened read-only, but a temporary table lives elsewhere, and on the
connections where the check is the only protection (SQL Server, ODBC,
plugins) everything would have run. Headless mode now applies the check,
and opens the connection read-only, when either is set, the same rule as
the TUI's. The setting also comes from a URL or target that sets
`read_only`.

### 2026-11-22 — `ROLLBACK … TO SAVEPOINT` in all its forms keeps the transaction open (25.4)

`transaction_effect`, which tells what a statement does to the
transaction, knew `ROLLBACK TO` but took `ROLLBACK TRANSACTION TO
SAVEPOINT a` and `ROLLBACK WORK TO SAVEPOINT a` for the end of the
transaction, and `COMMIT AND CHAIN` and `ROLLBACK AND CHAIN` too. The
Postgres adapter then ran the next row-limited `SELECT` in its form for
"no transaction open", whose closing `COMMIT` committed the user's
transaction: on Postgres 17 with `--limit 5`, `BEGIN; INSERT …; SAVEPOINT
a; INSERT …; ROLLBACK TRANSACTION TO SAVEPOINT a; SELECT …; ROLLBACK`
left the first row in the table. The transaction indicator was wrong the
same way. An optional `WORK` or `TRANSACTION` is now skipped before
looking for `TO`, and `AND CHAIN` (not `AND NO CHAIN`) after `COMMIT`,
`ROLLBACK`, `END` or `ABORT` leaves a transaction open. SQL Server's
`ROLLBACK TRAN[SACTION] name` rolls back to a savepoint or the whole
transaction depending on what the name was given to, which the text
doesn't say; it is taken for a savepoint, the way it is mostly used (a
plain `ROLLBACK` ends a transaction). Taken the other way, a rollback to
a savepoint would make Manual mode open a second, nested transaction
that `:commit` wouldn't commit. Nested `BEGIN TRAN` counts in SQL Server
are still not followed.

### 2026-11-22 — Read-only: T-SQL statements that follow without a semicolon are refused (25.2)

T-SQL runs a statement that follows another in the same batch without
`;`, and the read-only check looked at the first word and then for words
that write: `DBCC`, `KILL`, `SHUTDOWN`, `BACKUP`, `RESTORE`, `DENY`,
`RECONFIGURE` and `DISABLE` / `ENABLE TRIGGER` weren't among them. On SQL
Server 2022 with `--read-only`, `select 1 dbcc checkident('dbo.r2',
reseed, 500)` ran and moved the table's identity. On a standalone SQL
Server, ODBC and plugins that check is the only protection. Those
statements, with `SETUSER`, `WRITETEXT`, `UPDATETEXT` and the Service
Broker ones (`RECEIVE`, `SEND ON CONVERSATION`, `END CONVERSATION`, …),
are now refused wherever they start, for the SQL Server and ANSI dialects
(an ODBC connection may reach SQL Server). A word next to a `.` is part
of a qualified name and a quoted one is a name, so `t.backup` and
`[backup]` still read; a bare `backup` is refused, which costs nothing on
SQL Server, where these words are reserved and must be quoted to be names
anyway. `DISABLE`, `ENABLE`, `SEND` and `END` aren't reserved, so they
count only with the words that make them a statement (`DISABLE
TRIGGER`), and a column named `send` passes. Postgres, MySQL and the
other dialects keep reading these words as names: they have no such
statements, or a server-side mode that catches them. `docs/usage.md`
lists them.

### 2026-11-22 — MySQL: `--` starts a comment only before whitespace (25.1)

In MySQL and MariaDB `--` is a comment only when whitespace or a control
character follows it, or the text ends; `5--3` is 5 minus minus 3. The
splitter, the tokenizer and so the formatter, the editor's colours and
the read-only check took every `--` for a comment to the end of the line.
`select 5--3; select 2` printed 5 and never ran `select 2`; worse, under
`--read-only`, `select 1 --1; set session transaction read write; delete
… ` followed by a line break was one statement to tablecli whose words
after `--1` went unseen, passed the check, and the server, which accepts
several statements in one text, ran all three. One function now says
where a line comment starts, with the MySQL rule, and the splitter and
the tokenizer both use it. The tokenizer also no longer lets a run of
operator characters swallow the start of a comment (`1=-- c` in any
dialect, `*/*`), and never makes `--` one operator token: the formatter
writes `- -` between two minus signs, where `-- ` would have turned code
into a comment. Tested against MySQL 8.4 and MariaDB 11, whose lexers
agree. The second line of defence the plan asked for, a connection that
refuses several statements in one text, isn't available: mysql_async
asks the server for the multi-statement capability unconditionally and
has no option to leave it out, nor a public way to send
`COM_SET_OPTION` afterwards; tablecli sends one statement at a time
either way, so the splitter is what has to be right.
### 2026-11-22 — Postgres: types without a decoder are shown as Postgres writes them (25.19)

tokio-postgres asks for every result in binary, and the adapter decodes
the common types from it; anything else fell through to "UTF-8 if it
happens to be, else bytes". On Postgres 17, `'[1,10)'::int4range`,
`to_tsvector('cat')`, `'pg_catalog'::regnamespace` and `'1/2'::pg_lsn`
came out as control characters, `row(1,'a')`, `B'101'` and `point(1,2)`
as hex like a `bytea`, and `'pg_class'::regclass` as `1259`; the comment
claiming extension types are text in binary is true of a few (`citext`)
only. The driver can't ask for text column by column, so the server is
asked to write those columns as text: the column types are known once
the statement is prepared (or the cursor's `FETCH` is), and a statement
with a column of a type without a decoder runs as `WITH tablecli_q("1",
"2", …) AS (<statement>) SELECT "1", "2"::text, …`, with `text[]` for
arrays so they stay lists. Through the cursor, the cursor is declared
again over that query (`DECLARE` only plans, so nothing runs twice); a
`WITH` rather than a subquery so `INSERT … RETURNING` fits too, and it is
inlined, so the plan is the statement's. Such values are `Other` and keep
their column's type name; decoded types are unchanged, and `bytea` stays
the only thing shown as bytes. `regclass`, `regtype` and `regproc` lost
their decoder, so they show the name, not the number. A statement that
can't be nested (`FETCH`, `EXECUTE`, `CALL`, a data-modifying `WITH`)
runs with the simple query protocol, where every value is text and the
adapter reads numbers, booleans, `bytea`, JSON, dates and arrays back
into the same values (only `money` then shows in the session's currency
format); inside a transaction a savepoint keeps the refused rewrite from
aborting it. Statements whose types all have decoders run exactly as
before. Writing binary decoders for more types was rejected as the main
answer: the list never ends (extension types), and `regclass` needs the
server to name the class. Running every such statement with the simple
query protocol was rejected because every other column would then be
parsed back from text, in formats that follow session settings
(`DateStyle`, `IntervalStyle`, `bytea_output`, `lc_monetary`). Amends
[ADR 0004](docs/decisions/0004-value-representation.md); plan:
[milestone 25](docs/plans/milestone-25.md).

### 2026-11-22 — Postgres: a session lost inside a transaction is reported (25.18)

After `BEGIN` and an `INSERT`, a session ended by the server
(`pg_terminate_backend`; an idle-in-transaction timeout, a restart or a
failover does the same) was opened again on the next statement without a
word: the next `INSERT` and the `COMMIT` succeeded on the new session,
the table held only the second row, and the status bar still showed a
transaction open. The adapter already tracked whether a transaction was
open; now, when it finds the session closed with one open, the statement
is not run and fails with a new core error, `Error::TransactionLost`,
saying the session was lost and the transaction rolled back. The
statement after runs on a new session. A statement that is running when
the session ends (the driver sees the socket close, or the server's
`FATAL`) fails with the same error and the server's reason; during a
`COMMIT` the message says it isn't known whether it committed. A catalog
load that meets the closed session first still reconnects, and the next
statement reports the loss. The application resets its "transaction
open" mark on that error, in both commit modes, so manual commit opens a
fresh transaction on the next run; the error travels through the plugin
protocol as `transaction_lost`. A distinct error rather than a message
to match: the app has to act on it, and other adapters that reconnect
can use it. Not reconnecting at all after a loss inside a transaction
was rejected: the user would have to reconnect by hand for nothing,
since the transaction is gone either way. Outside a transaction the
silent reconnect stays. MySQL and SQL Server reconnect too and weren't
looked at here. Amends [ADR 0013](docs/decisions/0013-postgres-server-side-cursors.md);
plan: [milestone 25](docs/plans/milestone-25.md).
### 2026-11-22 — Sort or filter with unapplied edits: declining leaves the tab as it was (25.12)

Sorting, filtering or loading more of a browsed table rewrote the tab
(its table link, its editor text, "not in history") before `run()` asked
whether to drop the grid's unapplied edits. Answered with Esc, nothing ran
but the link no longer matched the rows: `w` said "Edit a table's rows:
preview or open a table first", and the edits could be neither applied
nor sorted away. The same after `s` while a statement ran in the tab
(the run was refused, the tab rewritten anyway), and after `p` in the
catalog over a tab with edits. What such a run makes of the tab is now
set aside with it and taken into the tab when the run starts, only for
that statement; a declined question or a refused run drops it. Doing it
here, rather than asking before rewriting in each place, keeps one rule
for every question `run()` may ask, the write prompt included. The
connection the run goes to is still chosen first (the table's), so the
questions are about the right one. Plan:
[milestone 25](docs/plans/milestone-25.md).

### 2026-11-22 — An apply that changes no row, or more than one, says so (25.11)

A row deleted by another connection after it was read: the generated
`UPDATE … WHERE "id" = 2` changed nothing, the transaction was committed,
the pending edit was dropped as if applied, and the status line stayed
empty. Each generated statement is now checked as it finishes, in the
task that runs the statements, before anything else is sent: it must
change exactly one row (one row by its whole primary key). Otherwise it
counts as failed, so what a failed statement does follows: the
transaction the apply opened is rolled back before its `COMMIT`, the
edits stay in the grid, and the status line names the statement and the
rows it changed (`… WHERE "id" = 2 changed no row: it was deleted or its
key changed`). The SQL adapters report a count above zero only, so on a
connection with transactions no count means no row; on one without
(ClickHouse, DynamoDB, ODBC), it means unknown and the statement is taken
as applied, as before, since nothing could be rolled back there anyway.
The MySQL adapter now asks the server for matched rows
(`CLIENT_FOUND_ROWS`): by default MySQL counts only the rows whose value
differed, and an `UPDATE` to an equal value looked like a row that was
gone. ADR [0003](docs/decisions/0003-async-streaming-execution.md) has
the trade-off. Plan: [milestone 25](docs/plans/milestone-25.md).

### 2026-11-22 — A typed number is kept exactly; a BLOB cell isn't replaced by its display text (25.10)

A number typed into a numeric cell went through a 64-bit float:
`123456789.123456789` was written `123456789.12345679`, and
`12345678901234567890` became `12345678901234567000`. Opening a cell and
pressing Enter without a change typed its display text back in, so a
Postgres `numeric` (sent as its exact text, `1.5000000000`) became a
float and a pending change, and a BLOB became the text `\x00010203` (in
SQLite, `typeof` then said `text`). Now an integer that fits 64 bits is
still an integer, and any other plain decimal number (an optional sign,
digits with one point, an optional exponent) is kept as the text typed
and written unquoted as it is; everything else stays text and is quoted,
so nothing that isn't a number reaches the SQL bare. Enter on text that
is the value's own display changes nothing. A binary value isn't opened
in the cell editor at all, and the status line says to change it with an
`UPDATE` in the editor: its display is cut short after a few hundred
bytes, so it can't be taken back as the bytes, and hex is no way to edit
binary data. A NULL in a binary column can still be given text, as
before. Plan: [milestone 25](docs/plans/milestone-25.md).

### 2026-11-22 — Edits go to the connection the rows came from (25.9)

A tab opened from a table took the shown result for that table's rows
whenever the result's SQL text was the table's, and statements ran on
the connection selected in the catalog. Open `t` on one connection, move
the catalog to another of the same schema (staging and production), run
the tab again: the grid showed the second connection's rows, and an
edit of them was reviewed, checked against read-only and the production
prompt, and applied on the first. Following a key (`o`), the rows that
reference a row (`O`), `:compare`'s key, the remembered column layout
and the saved browse state hung on the same test. A result now records
the connection it ran on, and is a table's rows only when that is the
table's connection as well as its SQL; every user of the link goes
through that one test. Such rows can't be edited, and the status line
says where they came from and that the table must be opened on that
connection to change them there. Re-linking the tab to the other
connection was not done: the same text there may name a table of
another shape, and the user didn't open it. The review now names the
connection (with its `PROD` or `STAGING` badge), and applying asks what
running the statements by hand asks on it (`protect.rs`): on production
a second prompt, after the review. Sorting or filtering a browsed table
runs on the table's connection, wherever the catalog's cursor is. Plan:
[milestone 25](docs/plans/milestone-25.md).
### 2026-11-22 — Popups on short terminals (25.17)

On a terminal of 7 rows, the completion popup (10 candidates) and the
copy-as dialog wrote below the last row, and indexing a ratatui buffer
outside its area panics, in release builds too. The export dialog,
alerts, the About box, the empty connections list, the form's drop-down
and most lists did the same at fixed rows, their scrollbars subtracted
from a zero width, and on 3 rows or fewer the status bar itself wrote
into a row the layout hadn't given it. Every popup now stays inside its
area: rows are written through one function, `ui::put_in`, that writes
only inside a given area and cuts at its edge, so rows that don't fit
are not drawn; text rectangles and scrollbar tracks are cut to the
popup; popup sizes from a count saturate instead of wrapping; the bars
are drawn only when the layout gives them a row; the completion popup
and the drop-down show as many rows as fit, scrolled to keep the
selected one in view. A test draws every view, overlay, the completion
popup and the form (the same walk as the escape-sequence test, from the
same hostile database) at 1×1, 20×3, 80×7, 2,000×50, 7×30 and 300×5,
and lists every screen that panics; before the fix 217 did. A second
test draws the completion popup at each corner of those sizes. Not
done: below about 20×6 the panes have no room to show anything useful,
and nothing says so; it only no longer crashes.

### 2026-11-22 — Results: many wide columns (25.16)

1,700 columns with 40-character names, `$` in the grid: a debug build
panicked, a release build showed columns far from the selected one. To
keep the selected column on screen, the grid summed the widths from the
window's first column to it in 16 bits, which 71,400 columns of text
overflow; it also did that sum once per column it moved the window by.
Now it walks left from the selected column, summing in `usize` only what
fits on screen, and starts the window at the last column that still
fits: correct for any number of columns, and the work per frame is the
width of the screen, not the number of columns. The same kind of sum was
in two other places, both fixed: the status bar gave its message 55% of
the width computed in 16 bits, which overflowed on a terminal wider
than 1,191 columns, and a tab whose name is wider than 65,535 columns
overflowed the tab bar's arithmetic (now saturating). Tests: the 1,700
columns with `$`, `0`, moves by one and by many, and a jump, at 120 and
30 columns; a 2,000-column terminal's status bar; a tab named with
70,000 characters.

### 2026-11-22 — Editor: lines and rows past 65,535 (25.15)

One pasted line of 70,042 characters (a dump's `INSERT` is longer), then
`#`: the text became 74,552 characters, its tail doubled (a debug build
panicked). The editor's widget, `ratatui-textarea`, moves the cursor to
a position with 16-bit numbers; every line edit selected its lines that
way, so the selection stopped at column 65,535 or row 65,535 and the
replacement went over the wrong text. Comment, format, indent, the vim
line operations (`dd`, `yy`, `V`), find and go-to-line all shared it.
Positions now go through one function, `editor::goto`, that reaches a
row past 65,535 with `Down` from row 65,535 (a step costs nothing), a
line's end with `End`, and a column of a short line on such a row with
`Forward`; it says whether it got there exactly. Line edits only ever
select from a line's start to a line's end, so they are always exact and
work on any line and row as on short text; an edit whose selection
can't be made exactly isn't made. What can't be reached is a column past
65,535 inside a line (a move by one character scans the line, so getting
there would take seconds): a find whose match is there says so, with
the text and the selection untouched, and the cursor put back after an
edit goes to the line's end. Rewriting the whole buffer for each edit
was the other way, but every comment toggle would then keep two copies
of the buffer in the undo history. `app.rs` changed by three lines to
show find's message. Left out: the widget itself draws with 16-bit
columns, so on such a line the view scrolls oddly, and a debug build of
it can still overflow when the cursor sits just below a multiple of
65,536.

### 2026-11-22 — Sorting a column that holds NaN (25.14)

`s` on a column where every third value was the text `nan` aborted the
app: Rust reads `nan` as a float, NaN compares to nothing, the
comparison fell back to "equal" for it, which isn't a total order, and
the standard sort panics when it finds that out. A NaN float from
Postgres or DuckDB took the same path. The sort now has an order that
is total: values, then NaN, then NULL, NaN and NULL in that place in
both directions (NaN is "not a value" much as NULL is, so it gets one
place too rather than moving with the direction as in Postgres, where
it is the largest number). Text is a number only when written as one
(digits, sign, point, exponent), so `nan`, `inf` and `infinity` in a
text column are words and the column sorts as text; a typed number
stays one, and a Postgres NUMERIC `NaN` sorts as NaN. The filter's
`col > 5` reads numbers the same way. Tests: NaN and infinities sorted
both ways, and a property test over mixed values (numbers, NaN,
infinities, NULL, numbers as text, words) that checks the comparison is
antisymmetric and transitive on every pair and triple, and that sorting
gives every row once in an order that doesn't depend on the input's.
Usage describes the order.

### 2026-11-22 — ER diagram: control characters never reach the terminal (25.13)

A SQLite table named `a<ESC>]0;PWNED<BEL>b` and `:erd`: the sequence
that sets the window title went to the terminal as it stood (a debug
build panicked in ratatui instead). The diagram is the one view that
writes cells one character at a time with `set_char`, which takes what
it is given, and the table, column and type names reached it uncleaned;
everything else goes through ratatui's string writers, which drop
control characters, or through the grid, which replaces them. A Mermaid
file opened from disk took the same path. Now the drawing replaces
control characters as the grid does (a line break as `↵`, a tab as a
space, the rest as `�`, one function, `ui::printable`, for both) before
the layout measures a name, so a newline doesn't add a line to a box,
and the view passes every character through the same function as it
writes it, so the screen is safe whatever the drawing holds. Replaced
rather than dropped, as in the grid: a name that differs only by an
escape sequence stays visibly different. A new test builds the app on a
SQLite database whose table, column and type names and cell values carry
OSC, CSI (7-bit and C1), DCS, BEL, newline, tab, carriage return and DEL,
draws every results view, pane focus and overlay, the completion popup
and the connection form, and fails on any cell that holds a control
character; the overlays and views are listed by an exhaustive `match`, so
a new one doesn't compile until it is numbered there, and the test fails
until it is drawn. It found nothing else today. Left out: a wide
character (CJK) in a diagram is still given one column of the drawing,
so its box's right border is pushed out of line.
### 2026-11-22 — First day: unixODBC for the tests, the adapter example, workflow permissions, a Unix-only test (25.28)

Five things a new contributor or the first public CI run would trip on.
`cargo test --workspace` builds the ODBC adapter, which links unixODBC,
and neither `CONTRIBUTING.md` nor the commands in `CLAUDE.md` said so: a
first run on a machine without it ended in a link error. Both now give
the packages CI installs (`unixodbc` from Homebrew on macOS,
`unixodbc-dev` on Debian and Ubuntu) and the way to leave the crate out,
`cargo test --workspace --exclude tablecli-odbc` (checked with `cargo
tree`: nothing else in the workspace then pulls in ODBC), and `CLAUDE.md`
names the variables that turn on the ODBC database tests. The
`Capabilities` example in `docs/adapters.md` lacked the `transactions`
field and didn't compile; it has it now, with a line on when to set it.
`docs/architecture.md` said DuckDB and ODBC "ship" as plugins; the ODBC
plugin is in no download and is built by whoever wants it, which it now
says. `ci.yml` and `nix.yml` had no `permissions:` block, so their token
had the repository's default rights; both now set `contents: read` at
the top, which every job needs and no job exceeds (checkout, toolchain,
cache and artifact upload; the cache and artifact actions use the
runner's own token). And `password_command_output_and_errors` runs shell
commands (`printf`, `>&2`, `true`) that `cmd` reads differently, so it is
now `cfg(unix)`, its import moved inside it so Windows builds don't warn
about an unused one. The workflows are skipped on every push while the
repository is private, so the YAML was checked by parsing it, not by a
run, and the Windows test change was not compiled for Windows here.

### 2026-11-22 — `state.db`: processes opening it at the same moment all succeed (25.27)

Two tablecli processes starting together could fail to open `state.db`,
and the one that failed ran without history, saved tabs or trusted
projects (a headless run then took a trusted project for untrusted). A
reader's loop saw 47 of 100 concurrent opens of a new state folder fail
with "database is locked", and 11 of 60 opens of a database one
migration behind with "table … already exists"; the new tests, sixteen
threads released together by a barrier, ten rounds, failed in every run
before the fix. Three causes. The journal mode was set before the busy
timeout, so the switch to WAL didn't wait at all. Even after it, SQLite
answers "busy" at once, without calling the busy handler, when two
connections both raise a read lock to switch a new file to WAL (waiting
could deadlock), so that pragma is now retried for as long as the busy
timeout (1 s, as ADR 0008 says). And `migrate` read `user_version`
outside any transaction, then ran each migration in a deferred one, so
two openers both saw the old version and both ran the same `CREATE
TABLE`: the version is now read inside one `BEGIN IMMEDIATE` transaction
that holds the write lock from its start and applies every missing
migration, so of several openers one migrates and the others find
nothing to do. Also, found on the way: the empty `state.db` was created
with truncation when it didn't exist at the check, which could empty a
file another process had created and filled meanwhile; it is now created
only if absent. That window is too narrow for the test to hit, so this
one is traced in the code rather than shown by a test. The tests passed
40 runs in a row, and 40 more with four test processes at once.

### 2026-11-22 — Import: a text column takes its cells as written; `:import file schema.table` (25.26)

A CSV cell was typed by itself, and the typed value was inserted whatever
type the column got: `+41791234567` became the number 41791234567 (Rust's
integer parser accepts a leading plus), `1.10` in a column that also held
words went in as the number 1.1, `TRUE` as 1; into an existing `TEXT`
column, SQLite then stored the number's text, `41791234567` and `1.1`.
Confirmed through `plan()` and the import run on a SQLite file before the
fix: a column of phone numbers was created `INTEGER`. Now the type is
decided per column, as before (a column is numeric or boolean when every
cell is), and the cells follow it: a text column gets every cell as
written, a numeric one typed values. Into an existing table, a column
whose declared type is text (`char`, `text`, `clob`, `string` in its
name, which covers every dialect's names) takes cells as written, any
other typed ones, so the database converts or refuses as it would by
hand. A leading plus is no longer a number, and neither is `-007` (a
leading zero after a minus). JSON values keep the types the file gave
them; in a text column a number or boolean goes in as JSON writes it
(`true`, not `1`). And `:import data.csv sales.orders`, as the usage page
wrote it, took `sales.orders` for part of the file name, because a last
word holding a dot was never a table: the last word is now the table
unless it ends in a data file's extension, so `:import my data.csv` still
reads a file whose name has a space. Left as it was: a numeric column
reads `1.10` and `1.1` as the same number, which is right for a number.

### 2026-11-22 — Export: distinct keys and valid JSON in JSON; lists in CSV as JSON arrays (25.25)

Three ways an export said something other than what the result held.
`select 1 as id, 'a' as name, 2 as id` in JSON or JSON Lines wrote
`{"id":1,"name":"a","id":2}`, and a JSON reader keeps one of the two;
the Parquet export, which goes through JSON Lines, failed outright
(DuckDB refuses a duplicate key). A `json` column was embedded as it
stood whenever its brackets balanced, so a SQLite `json` column holding
`{a: 1}` or `"a"b"` made the line unreadable, and a valid document
written over several lines broke a JSON Lines record across lines. In
CSV and TSV a list went through the grid's display form: `['a, b','c']`
and `['a','b','c']` both came out as `[a, b, c]`, a NULL element as the
text `NULL`, and bytes inside a list were cut at 64. Now the keys of a
JSON object are made distinct: the first column of a name keeps it, the
next get `_2`, `_3`…, skipping a name another column already has (`id,
id, id_2` gives `id, id_3, id_2`), so the names depend only on the
columns and never collide. A JSON document is embedded only when
`serde_json` (already a dependency) parses it whole, with its line
breaks turned into spaces; anything else is written as a JSON string.
A list in CSV and TSV is written as a JSON array, in full, its elements
typed and NULL as `null`; copying a list cell to the clipboard, which
shares that code, gives the same array. CSV and TSV headers keep the names as the
database gave them, repeated or not: a header has no keys to collide,
and renaming would make the file differ from the query. The tests read
every format back with a parser (serde_json, and the importer's
RFC 4180 reader for CSV) instead of comparing strings only.

### 2026-11-22 — Plan: milestone 25, what the review before publishing found

A second full review before the repository is made public: six readers,
one per area (core and store, the binary outside the UI, editing and
application state, the screen, the SQL adapters, the other adapters with
the documents and workflows), and every serious finding reproduced on the
real program or a real server before it went into the plan. Twenty-eight
tasks, each to be one commit with a test that fails without the fix;
what was traced but not reproduced, or is small, is listed at the end of
the plan for the backlog. Plan: [milestone 25](docs/plans/milestone-25.md).

### 2026-11-22 — Dependencies: `url` 2.5.9

`cargo deny check` began to fail on an advisory published for `url` 2.5.8
(RUSTSEC-2026-0592: `Url::origin()` overflows the stack on a URL of
nested `blob:` prefixes). tablecli doesn't call it; the AWS SDK and
mysql_async bring the crate in. Updated in `Cargo.lock` to 2.5.9, which
has the fix, with `form_urlencoded` 1.2.3 that it asks for.

### 2026-11-22 — Postgres and MySQL: opening a connection gives up after 30 seconds (24.2)

A connection to a local port nothing listens on is now and then given
that port as its own, and TCP connects it to itself (measured: once in
16,384 on macOS, on `::1` only, which is where `localhost` goes first;
far more rarely on Linux). The Postgres driver then reads its own
greeting as the start of a long answer, the MySQL driver waits for a
greeting nobody sends, and neither has a limit that covers it:
tokio-postgres' `connect_timeout` ends with the TCP connection,
mysql_async has none. Both adapters now give up 30 seconds after they
began, on every connection they open, with `host:port: no answer within
30 seconds`. The same limit ends the more ordinary cases: a port that is
open but not the database's, a forwarder with nothing behind it. Thirty
seconds for name lookup, TCP, TLS and login together is generous, so a
slow server isn't cut off. Telling such a connection apart at once would
need the socket, which the drivers open themselves; holding the port so
it can't be handed out was tried and makes things worse on macOS. Both
in the plan: [milestone 24](docs/plans/milestone-24.md).

### 2026-11-22 — The wait for a port doesn't take a connection to itself for an open port (24.1)

The wait for an SSH tunnel's local port and for the address a
`run_before` command opens asked "can I connect". A connection to
itself (see the entry above) said yes with nobody there. A connection
counts now only when its two ends differ. For the tunnel's own port
this is a precaution, as measured: it is asked on `127.0.0.1`, where
macOS refuses such a connection, and on a port of a kind Linux did not
hand out in 200,000 tries. Plan: [milestone 24](docs/plans/milestone-24.md).

### 2026-11-22 — Benchmarks measured again, on a quiet machine

The figures in [benchmarks.md](docs/benchmarks.md) and
[comparison.md](docs/comparison.md) were taken on 2026-11-20 while the
machine was busy with something else. Both scripts were run again with
nothing but a browser open, on the code as of milestone 23, and the
pages now carry those figures. Nothing moved by more than the rounds
differ among themselves: tablecli is on screen in 21 ms (19 before; 19
to 27 over the five rounds), a million rows from SQLite take 0.56 s
(0.55), from Postgres 1.31 s (1.35), the first 10,000 rows of a
100-million-row join 84 ms (92). The other tools' start times came out
a little lower than before (432 ms for 491, 449 for 530), the order and
the ratios are the same. So the earlier numbers were fair, and the
changes since milestone 21 cost nothing that shows here.

### 2026-11-22 — Tests: containers are reached on 127.0.0.1, not `localhost`

A full test run stood still for hours: three Postgres tests, each waiting
on a socket connected to itself (`[::1]:55066 -> [::1]:55066`). The test
URLs said `localhost`, which is `::1` first; the containers' ports are
published on IPv4 only, and are in the range macOS hands out, in order,
to outgoing connections. A connection to such a port on `::1` is refused,
except when the port it is given as its own is that very port: TCP then
connects it to itself, the driver sends its greeting and waits for an
answer to it. Measured here: once in 16,384 connections, and with the
ports of three containers side by side, three at once. The test URLs now
name `127.0.0.1`, where the port is taken and something listens. The
same can happen in the program (a `localhost` URL with a port published
on IPv4 only, and the wait for an SSH tunnel's port): in the
[backlog](docs/plans/README.md), not fixed here.

### 2026-11-21 — Test: MySQL function names that don't come (23.3)

The three-second limit on reading the stored functions' names had no
test: it takes a side connection that stops answering. The test now puts
a small forwarder between the adapter and the server, which holds back
what the server says on every connection but the one that runs
statements. It holds the three things the limit is made of: the
statement runs uncapped after three seconds, the next one doesn't wait
again, and once the side connection answers the names are read again on
a new connection. Taking each out makes it fail, the last in a way worth
knowing: a side connection kept after a read given up half-way gives the
next query the old query's answer. Test only, no change to the adapter.

### 2026-11-20 — MySQL: the stored functions' names are read less often, and not for ever (23.3, found in review)

Two things a reviewer found in 23.3. Any statement that wasn't a plain
read or edit forgot the names of the stored functions, so a `SHOW` or an
`EXPLAIN` between two reads cost a query on the next one; only what may
change them forgets them now (`CREATE`, `ALTER`, `DROP`, `CALL`,
`EXECUTE`, `GRANT`, `REVOKE`, an executable comment, anything that can't
be told). And the names were read with no limit on the time, while the
statement held its session: behind a catalog load on the side
connection, or a slow connect, the statement waited, and a cancel then
had nothing running to stop. The read gives up after three seconds and
the statement runs uncapped (slower, never wrong); a failed read is
tried again after ten seconds, where it was kept for a minute. For that
the side connection is now taken out while in use and put back only
after success, so giving up half-way through a query can't leave a
connection in an unknown state for the catalog to use next. Three
seconds, not less: on a slow link an uncapped read is the expensive
outcome, so the names are worth a wait. The give-up path itself has no
test. Plan: [milestone 23](docs/plans/milestone-23.md).

### 2026-11-20 — A killed external editor doesn't leave the terminal in its mode (23.1, found in review)

On a signal the external editor gets `SIGTERM` and two seconds; one that
is still there is killed. A killed editor can't put the terminal back,
and tablecli gave the terminal away when it started the editor, so its
own restore writes nothing: the shell was left raw, without echo, on the
alternate screen. A reviewer pointed this out. After a kill by force
tablecli now resets the terminal itself: `stty sane` for the settings
(what the editor changed isn't known, so the usual ones), then leave
the alternate screen, turn mouse reporting and bracketed paste off, show
the cursor. Not done when the editor ended by itself, which is every
editor that handles `SIGTERM`. Also, an editor that can't be waited for
is killed, where it was let go. Test: an editor that ignores `SIGTERM`
after `stty raw -echo`; the terminal is in line mode afterwards, and raw
without the change. Plan: [milestone 23](docs/plans/milestone-23.md).

### 2026-11-20 — After `Ctrl+Z` the terminal is taken back in the foreground only (23.1, found in review)

23.1 waited 50 ms for a signal after being continued, then took the
terminal back. A reviewer pointed out that this bets on the signal
showing up in time; when it doesn't, tablecli changes the terminal's
settings from the background, is stopped by the kernel, and no later
`kill` gets through, which is the fault 23.1 was for. Trying `bg` after
`Ctrl+Z` showed the same end without any timing: continued in the
background with no signal, it took the terminal and stopped for good.
tablecli now asks whether it is the terminal's foreground job before
taking it back, and until it is, waits for a signal and asks again every
50 ms. So `fg` resumes at once, `bg` leaves it idle in the background,
and a `kill` ends it however late the signal arrives. The question is
`tcgetpgrp`, asked through `rustix` (already in the tree with crossterm,
so nothing new is built; `unsafe` stays denied). When the terminal can't
say, it goes on as before. Tests under `bash` with job control: `bg`
then `kill %1` (fails with the check removed), and `fg` (fails if the
check never says foreground). Plan:
[milestone 23](docs/plans/milestone-23.md).

### 2026-11-20 — MySQL: a read that changes something for each row is not capped (23.3)

22.1 left one thing changed for statements written before it: under a
row limit, `SELECT f(id) FROM t` with `f` a function that writes ran `f`
for the rows up to the limit and no further, where it used to run for
every row. A write cut short without a word. A read now runs with the
cap lifted when the statement shows that it changes something per row:
it assigns a user variable (`:=`), takes a sequence's next value, calls
`GET_LOCK`, `RELEASE_LOCK`, `RELEASE_ALL_LOCKS` or `LAST_INSERT_ID` with
an argument, or calls a stored function not declared `NO SQL` or `READS
SQL DATA`. Which names are stored functions is read from
`information_schema.ROUTINES` on the side connection and kept for a
minute; DDL, `CALL` and anything unknown forget the names, so a function
created in the session is seen by the next read. If they can't be read,
a read that calls anything runs uncapped.

Why not leave it, as the other adapters do: Postgres, SQLite and DuckDB
never computed the rows past the limit, MySQL did until 22.1, so only
here would an existing statement do less than before. Why trust the
declaration: without it every stored function lifts the cap, and a
schema with pure helpers loses the fast reads 22.1 gave it. The price is
that such a read over a large table is as slow as before 22.1. Not seen:
a function inside a view, a loadable function, one created in another
session within the minute. Tested on MySQL 8.4 and MariaDB 11 (a
function that inserts per call, a counter in a variable, locks: 100
each for 100 rows under a limit of 5, 6 without the change), and by
taking each part out in turn. Decision:
[ADR 0019](docs/decisions/0019-row-limit-on-the-server.md), amended;
plan: [milestone 23](docs/plans/milestone-23.md).

### 2026-11-20 — Tests: a signal in the TUI stops the SSH tunnel (23.2)

22.3 tested that a signal closes the tunnel in headless mode only; the
TUI leaves by another path. Two tests now run the real TUI in a
pseudo-terminal with a stand-in for `ssh`. One has a statement asleep
on Postgres through the tunnel when `SIGTERM` comes: exit status 143,
the stand-in gone. It passes even with the clean-up at exit removed,
because the runtime drops the task holding the connection and the drop
stops `ssh`; nothing promises that happens before the process ends, so
the clean-up stays, and this test holds the behaviour. The other is the
case only the clean-up covers: `ssh` still opening the forward, held by
a thread that isn't waited for. It needs no server and fails without the
clean-up ("ssh is still running"). The stand-in ignores `SIGHUP`,
since in the tests' pseudo-terminal tablecli leads the session and its
end would hang up the stand-in by itself, which doesn't happen from a
shell. No change to tablecli itself. Plan:
[milestone 23](docs/plans/milestone-23.md).

### 2026-11-20 — A signal is acted on while the editor or the shell has the terminal (23.1)

The TUI sees a signal in its event loop, which doesn't run while tablecli
waits for the external editor or is stopped after `Ctrl+Z`. Trying both
after 22.3 showed one known gap and one fault it had brought in. With the
editor open, a `kill` waited until the editor was closed. After `Ctrl+Z`,
`kill %1` no longer ended tablecli at all: the shell sends the signal and
continues the job in the background, tablecli took the terminal back
before looking for a signal, and a background job that changes the
terminal's settings is stopped again by the kernel (`SIGTTOU`), so it
stayed as "suspended (tty output)". Before 22.3 the signal simply killed
it.

Now, once continued, tablecli waits 50 ms for a signal that came with the
continue before it touches the terminal, and ends on it (tabs saved,
tunnels closed, 128 plus the signal); restoring the terminal does nothing
when tablecli hasn't put it in its own mode, since it is the shell's. The
external editor is started and then looked at every 20 ms, with the
signals watched in between, in place of one blocking wait; on a signal
the editor gets `SIGTERM`, two seconds, then a kill, and its temporary
file is removed. `SIGINT` is still left to the editor. 50 ms is long
enough for a signal delivered together with the continue and too short
to notice on `fg`. Two tests in a pseudo-terminal (an editor that stays
open; `bash` with job control, `Ctrl+Z`, `kill %1`) fail without the
change, and the driver they share now ends a process that outlives its
signal, so a regression fails and doesn't hang. An editor behind a
wrapper that doesn't pass signals on is not reached. Plan:
[milestone 23](docs/plans/milestone-23.md).

### 2026-11-20 — A signal ends a headless run that waits on a full pipe (22.3, found in review)

22.3 made headless mode catch `SIGTERM`, `SIGHUP` and `SIGINT` so it can
cancel the statement first. The run only notices a signal between two
things it does, and writing a result to stdout is one of them: with a
pipe nobody reads (a stalled consumer) it waits in that write, so after
22.3 `kill` did nothing at all, where before it ended the process at
once. Found by sending each signal to a run with its output blocked,
before merging. A task on the runtime's worker threads now listens too,
and ends the process six seconds after a signal (the five that
cancelling may take, plus one) with the same message and exit status,
after stopping the tunnels. A run that gets to its signal itself has
long exited by then. The test keeps the pipe open without reading it:
143 after about six seconds; without the change the run was still there
after thirty.

The TUI has no such fallback: while the external editor or the shell
(`Ctrl+Z`) has the terminal, a signal is acted on when tablecli gets the
terminal back.

### 2026-11-20 — MySQL: the row limit caps plain reads only (22.1, found in review)

22.1 set `sql_select_limit` before every statement run with a row limit,
after checking that it doesn't change what aggregates, subqueries,
procedures and DML return. Checked again before merging, with statements
that list didn't have, it does more than cap the rows sent: `SELECT …
INTO OUTFILE` wrote a file of the limit plus one rows, `EXPLAIN` and
`EXPLAIN ANALYZE` showed a plan with a `Limit` the statement doesn't
have, and a locking read locked only the rows up to the limit. A file
cut short without a word is a wrong answer of the kind 22.1 refused for
SQL Server.

The adapter now looks at the statement first. A read that starts with
`SELECT`, `WITH`, `TABLE` or `VALUES` and has none of the words `INTO`,
`UPDATE`, `SHARE` and `DELETE` is capped. `INSERT`, `UPDATE`, `DELETE`,
`REPLACE`, the transaction statements and `USE` run with the session as
it is, since the cap has no effect on them: an edit between two reads
costs no round trip. Everything else, `EXPLAIN`, `CALL` and `EXECUTE`
included, runs with the cap lifted. A statement that merely uses one of
the words as a name is read in full, as before 22.1: slower, never
wrong. The integration test writes a file on the server with a row limit
set and loads it back (100 rows; 6 before this), checks the plan and
runs each kind of DML right after a capped read, on MySQL 8.4 and
MariaDB 11. [ADR 0019](docs/decisions/0019-row-limit-on-the-server.md)
has the table of what the cap changed, as an amendment.

### 2026-11-20 — The editor's kept tokens hold kinds, not colours (22.2, found in review)

The tokens kept between frames (22.2) carried the style the theme gave
them when they were made, so after a change of theme the editor kept the
old theme's syntax colours until the text was next edited. They now hold
the token's kind, and the colour is the current theme's at each frame: a
change of theme shows on the next frame and needs no new tokens. Found
by reading the change again before merging; a test that draws the same
text with two themes failed before. A comparison of 15,000 random frames
(texts, dialects, scroll positions, edits) between the highlighting as it
was before 22.2 and as it is now found no differing cell.

### 2026-11-20 — `SIGTERM`, `SIGHUP` and `SIGINT` end tablecli like quitting (22.3)

`kill`, a closed terminal window or a lost SSH session ended tablecli
with the signal's default action: the terminal stayed in raw mode on the
alternate screen with mouse reporting on, tabs changed in the last two
seconds were lost, and `ssh -N` tunnel children stayed behind (they are
stopped in `Drop`, which didn't run). Now, on Unix, tokio's `signal`
feature listens for `SIGTERM`, `SIGHUP` and `SIGINT` (which in raw mode
only comes from outside: the keyboard's `Ctrl+C` is a key there).

- The TUI leaves its event loop as quitting does: tabs saved (also when
  the loop ends on a terminal error), terminal restored, connections and
  tunnels dropped. When the terminal's input fails, a signal arriving
  within 200 ms decides the outcome, since a closed window fails reads
  and sends `SIGHUP` in either order. ratatui's `Terminal` is forgotten
  rather than dropped at the end: its drop shows the cursor again and,
  when that fails on a dead terminal, reports it with `eprintln!`, which
  panics there (the process aborted with `SIGABRT` after a closed
  window). The final error message is written without `eprintln!` for
  the same reason.
- Headless (`-e`, `-f`) cancels the running statement, waits (up to 5 s)
  for the statement to end with the server's answer, and only then closes
  the connection and its tunnel: a cancel request sent through a tunnel
  that is closed at once can be lost before it is passed on, which the
  test showed with Postgres.
- Tunnel processes are kept in a list as well, and every one still
  running is stopped when tablecli exits, also those whose connection a
  task still holds.
- A `SIGINT` that arrives while the external editor or the shell
  (`Ctrl+Z`) has the terminal is forgotten: a `Ctrl+C` meant for an
  editor that leaves it to the terminal reaches tablecli too.
- The exit status is 128 plus the signal's number (129, 130, 143), as a
  shell expects. Windows keeps its behaviour.

Tests run the real binary: the TUI in a pseudo-terminal from `python3`'s
`pty` (skipped without it) ended by `SIGTERM` and by closing the terminal,
a headless SQLite statement and, with a stand-in for `ssh` in `PATH`, a
Postgres statement through a tunnel (container), checked cancelled on the
server, with the tunnel's process gone.

### 2026-11-20 — The editor is tokenised when its text changes, not on every frame (22.2)

`Editor::highlight` joined the whole buffer into one string and tokenised
it on every frame, and every key, mouse move and message is a frame: with
a file of some megabytes open, moving the mouse over the window kept a
core busy. Now the coloured tokens are kept with the revision and dialect
they were made for. The revision is a counter that edits move, so knowing
nothing changed costs nothing: the widget is private to `Editor`, which
counts a change in its editing methods, in `input` when the widget says
the text changed, and in `textarea_mut` (any access that may edit);
moving the cursor, selecting, scrolling and setting the border don't. When
the tokens are made again it is only down to the last visible line (and
as far past it as tells whether a `(` follows the last word), and
scrolling past them takes twice as many lines each time. A frame finds
its first token by binary search instead of walking from the start.

Measured with a 4 MB buffer in a 120×40 editor, debug build, render and
highlight together: a frame took 338 ms at the top of the buffer and 345 ms
at its end; it now takes 2.3 ms at both (2.2 ms of it is the widget's own
rendering). The first frame after an edit takes 3.0 ms at the top and
375 ms at the end, where everything before the visible lines is
tokenised once, as is the first frame after jumping there.

### 2026-11-20 — A row limit stops the query on MySQL; SQL Server stays as it is (22.1)

On MySQL and MariaDB the grid stopped at the row limit but the adapter
read the rest of the result off the wire before the session could take
the next statement. Now a statement run with a limit gets the session's
`sql_select_limit` set to the limit plus one (the probe for "more than
the limit"), and one without a limit gets it set back to `DEFAULT`; the
adapter remembers what it set, so an unchanged limit costs nothing. The
variable caps only what a top-level `SELECT` sends: checked on MySQL 8.4
and MariaDB 11, aggregates, subqueries, functions, `SELECT`s inside
procedures, `INSERT … SELECT`, `CREATE TABLE … AS SELECT`, `UPDATE` and
`DELETE` give the same answers, and a statement's own `LIMIT` wins. A
statement that names the variable hands it to the user for the rest of
the session. `select * from big` over 1,000,000 rows with `--limit
10000`, debug build, local containers: 1.55 s and 45.2 MB sent before,
80 ms and 0.43 MB after, on both servers.

SQL Server is unchanged. `SET ROWCOUNT` around plain reads was tried on
SQL Server 2022 first, as the plan asked, and it changes answers: it
applies inside function bodies, so `COUNT(*)` over a multi-statement
table-valued function, and a scalar function that fills a table variable
or adds up rows into a variable, count to the limit instead of the
table. A wrong count is worse than a slow query. An API server cursor
counts right and stops early on a plain scan, but can run a slower plan
(a sort took 22.5 s through it against 12.1 s plain), so it wasn't taken
either. The SQL Server test now checks that a limited read of such
functions counts everything. Both experiments are in
[ADR 0019](docs/decisions/0019-row-limit-on-the-server.md), which amends
0012.

### 2026-11-20 — CI: a Windows job, and a button to start CI by hand (22.4)

Windows is a release target that no test has run on: its paths, the
credential store, plugin discovery and everything behind `cfg(windows)`
were only ever compiled, by the release build. Without a Windows machine
the way to test it is a `windows-latest` runner, so `ci.yml` gets a second
job that builds the workspace and runs the tests that need no container
(the database servers are Linux images, which GitHub's Windows runners
can't start). The DuckDB plugin is left out there: its C++ build is long,
and the Linux job and the release build cover it. `workflow_dispatch` is
added so the workflow can be started from the Actions tab for one run
while pushes still say `[skip ci]`. The job has not run yet, so expect it
to find things the first time: Windows-only warnings fail it, as on
Linux, and tests that assume Unix without saying so will show.

### 2026-11-20 — Milestone 22 planned: the rest of the review

Three faults from the review before milestone 20 were still in the
backlog and are worth fixing before strangers meet them: on MySQL and SQL
Server a row limit stops the grid but not the query, which goes on
reading the whole result; the editor tokenises its whole buffer on every
frame; and `kill` or a closed terminal window leaves the terminal in raw
mode and SSH tunnels running. The plan is in
[docs/plans/milestone-22.md](docs/plans/milestone-22.md). For SQL Server
it says to find out first whether `SET ROWCOUNT` changes the answer of
any read, and to leave things as they are if it does. Windows gets a CI
job with the same milestone: it ships as a release target and nothing has
ever run its tests.

### 2026-11-20 — The comparison measured properly, and re-run (21.4, 21.5)

The table published with milestone 20 was wrong about times, for every
tool and in both directions. Three faults of `scripts/bench-compare.py`:

- It looked at the screen every 20 ms, so times came out in 20 ms steps.
  tablecli's first rows, on screen after 3 to 4 ms, read as 21 ms, and as
  119 on a slower moment. It now reads output as it arrives.
- It ran all launches of one tool, then all of the next. The machine
  changed speed during the run (it does, with other programs open), so
  one tool was timed in the fast minutes and another in the slow ones.
  It now makes one launch of each tool per round.
- Each launch had a new, empty home directory, so every launch was a
  tool's first ever: Harlequin's 2.5 s was mostly what it sets up on a
  first run, and tablecli asked its plugins every time. Each measured
  launch is now the second one in its home.

It also answered the terminal's queries in the wrong order (the device
attributes before the background colour), which told tablecli the
terminal has no colour answer and delivered that answer later as keys.

Re-run with these and with 21.3: tablecli has the database on screen in
19 ms (Harlequin 491 ms, lazysql 55, rainfrog 105, sqlit 530) and the
first rows of a `select *` in 4 ms (1.21 s, 38 ms, 4.62 s, 269 ms). The
five rounds agree within a few milliseconds. `docs/comparison.md` has the
new table, says what was wrong with the old one, and keeps the caveats
(install size with and without DuckDB, how many rows each tool loads).
`docs/benchmarks.md` is re-run too: opening a SQLite file and printing a
row takes 4 ms, where it took 17 with the plugin asked at every start.

### 2026-11-20 — Two tests no longer fail on a busy machine (21.5)

`a_huge_message_draws_fast` asked 50 frames of a 100,000-line message to
draw in 100 ms, and `the_files_adapter_lists_a_folder_and_reads_its_files`
expected the debug build of the DuckDB plugin (over 200 MB) to start and
answer `describe` within the host's 500 ms. Both hold on an idle machine
and failed now and then on a loaded one, which a CI runner is. The first
keeps its meaning with a bound of one second (a frame that looked at
every line would take far longer). The second asks until the plugin has
answered in time once, which is what the application does too: a label
that came too late is asked for again. The 500 ms the UI waits is
unchanged.

### 2026-11-20 — A frame is one write to the terminal (21.3)

tablecli draws to stderr, which Rust doesn't buffer, and ratatui's
crossterm backend sends each run of cells as its own small writes (move
the cursor, set the colours, print). So a full frame was thousands of
`write` system calls: the first frame took 0.5 ms to render and 6 ms to
send. The backend now writes into a 64 KiB buffer that ratatui flushes at
the end of every draw; the first frame takes 2 ms in all. Anything that
repaints much of the screen gains the same way: a page of results, a
resize, opening the diagram. Nothing waits in the buffer between frames,
and the few places that write to the terminal directly (entering and
leaving TUI mode, clearing) do so between draws, when it is empty.

### 2026-11-20 — Plugins aren't started at every launch: their description is kept (21.3)

Every start ran each plugin once to ask which adapters it serves
(`hello`). For the DuckDB plugin that took 21 ms, two thirds of the whole
start of the TUI and 11 of the 19 ms of a headless `-e 'select 1'`. The
answer depends only on the plugin's executable, so it is now kept in
`plugins.json` in the state directory together with the file's size and
modification time; a plugin is started for its description only when it
is new, has changed, or tablecli itself has (the file names the version
that wrote it). A file that is missing or damaged is ignored and written
again, and it is written whole and renamed, so two tablecli starting
together read one version or the other. With it, `-e 'select 1'` takes
the same time with the plugin installed as without.

Alternatives: asking the plugins on a background thread still costs the
time whenever the target needs a plugin, and a start without a target
would list adapters late; not asking until an adapter is used can't work,
since which targets a plugin takes (`.parquet`, `s3://`) is in that very
answer. Plugin authors whose answer changes without the file changing
`touch` it (documented in `docs/plugins.md`).

This also narrows something the review before milestone 20 noted: every
`tablecli-*` program next to the binary ran at every start. Now it runs
once when first seen, and again only when it changes or is used.

`--log debug` now marks the phases of a start (state opened, connections
listed, first frame), which is how this was found. `PluginAdapter` gains
`hello` and `from_hello`; `discover_with` takes the kept answers. The
test runs the real binary with a plugin that counts its own starts.

### 2026-11-20 — A name an untrusted project defines is an error, also when the user has one of that name (21.2)

Milestone 20 left this open: with a project connection `prod` and a
connection `prod` of the user's own, `tablecli prod` used the project's
while the project was trusted and fell back to the user's own, without a
word, whenever it wasn't. Trust lapses each time the project's file
changes, so after a `git pull` the same command in the same folder would
reach a different database, which is the kind of surprise that ends with
a statement run against the wrong one. Now the name is an error as long
as the project that defines it is untrusted, with a second line saying
that the user's own connection of that name isn't used inside the
project. Outside the project the name is the user's, as always. ADR 0017
has an amendment for it; the command-line test covers both sides.

### 2026-11-20 — String literals follow the dialect; an unknown dialect refuses a backslash (21.1)

`quote_literal` doubled backslashes for MySQL only. ClickHouse (declared
`Dialect::Ansi`) and many databases reached through ODBC read a backslash
in a string as an escape, so a cell or CSV value like `\' OR 1=1 -- `,
written as `'\'' OR 1=1 -- '`, ended the string after the first quote
there and left the rest to run as SQL: wrong rows in a filter, every row
in an edit's `WHERE`. Found by the review before milestone 20 and left
for this one.

- **ClickHouse has its own dialect** (`Dialect::ClickHouse`): backslashes
  doubled in strings, names in backticks with backslash escapes, and the
  splitter and highlighter read both the same way. The adapter's catalog
  code already escaped correctly; what the application generates (filters,
  edits, imports, followed keys) now does too. The "contains" filter is
  `toString(col) ILIKE …` there. Plugins can name the dialect
  (`"clickhouse"`).
- **Postgres writes an escape string** (`E'…'`) for a text with a
  backslash. A plain string depends on `standard_conforming_strings`,
  which old servers and some configurations turn off; an escape string
  reads the same either way.
- **`Dialect::Ansi` refuses.** For ODBC and for plugins that name no
  dialect nobody knows how the server reads a backslash, and no way of
  writing one is right for both readings. So `quote_literal` and
  `sql_literal` now return a `Result`, and a text with a backslash is an
  error there: the filter isn't applied, the edit or import doesn't run,
  the followed key doesn't open, each with a message saying why. Making
  the functions fallible rather than adding a check next to them means a
  future caller can't forget it. Rows copied as `INSERT` statements are
  text, not something tablecli runs, so they fall back to standard
  quoting. Refusing is a loss for ODBC users with backslashes in their
  data; the way out is a dialect per connection, now in the backlog.

Tests: the hostile text for each dialect, checked with the splitter to be
one string; the literals read back from a real ClickHouse (a name with a
backtick and a backslash, five awkward texts, a `DELETE` that removes one
row) and from Postgres with `standard_conforming_strings` on and off.
Milestone 21 is planned with this entry: the review's follow-ups, and
start-up and first-row speed.

### 2026-11-20 — A measured comparison with other terminal database tools (20.11)

The README says tablecli is light and starts at once, and until now gave
only its own numbers. `scripts/bench-compare.py` runs tablecli, Harlequin,
lazysql, rainfrog and sqlit on the same one-million-row SQLite file, each
with its defaults in a pseudo-terminal, and measures install size, the
time until the database is on screen, idle memory, and the time and
memory to show a `select *`; the table and the method are in
[docs/comparison.md](docs/comparison.md), linked from the README. On the
reference machine tablecli is up in 86 ms with 10 MiB and holds 15 MiB
with a result on screen; the two Python tools take 0.5 to 2.5 s and 128
to 156 MiB before any query; lazysql starts faster than tablecli.

This reverses the decision of 19.2 to have no comparison ("those age
quickly, invite disputes, and would claim things we haven't measured").
The objections are met differently: the numbers come from a script in the
repository that anyone can rerun, the page states the versions and
defaults, says where the comparison is not like for like (install size
with and without DuckDB, how many rows each tool loads), says where
another tool is faster, and asks for corrections. It measures weight and
speed only, not features. The table stays out of the README itself, which
links to the page.

The script is Python (standard library only) rather than shell with
`expect` like `scripts/bench.sh`: it has to time when a text appears on
five different screens, strip escape sequences and add up a process tree.
One thing it taught: on macOS a killed program can't finish exiting while
its terminal still holds unread output, so the script keeps reading after
the kill.

`docs/benchmarks.md` is re-run on today's tree. The binary is 14.8 MiB
(11.2 at rc.2: SQL Server, ClickHouse and the rest since). Opening a
SQLite file and running `SELECT 1` takes 17 ms where rc.2 took 3: about
11 ms are the DuckDB plugin, which is started for a handshake at every
start (8 ms with the binary alone). That goes to the backlog entry about
plugins running at start, which was there for another reason.

### 2026-11-20 — Documents brought back in line with the code (20.8)

Three documents described an earlier tablecli. `docs/architecture.md`
listed four adapters of eight, trait signatures that have since changed
(`parse_target`, `connect` returning an `Arc`, `Box<str>` values, the
sink's events), three capability flags as five, a keychain on macOS only,
and an update loop the code doesn't have: it said components turn keys
into actions applied by `App::update`, where in fact `App` owns all state,
handles input itself, and only named commands go through `Action`. It now
says what is there, including what that costs (`App` is large, and a new
SQL dialect touches core and several modules of the binary, not one
crate). The feature checklist still marked as missing most of what
milestones 7 to 18 shipped; it is rewritten against `docs/usage.md`, with
what is really left at the end. The roadmap in `docs/plans/README.md`
listed ten finished items as the plan; it now says they are done and
points at the checklist. A contributor reads these first, so a wrong
picture there costs more than a missing one.

### 2026-11-20 — The README marks adapters stable or experimental (20.7)

The Databases table listed nine sources as equally supported. Four are
used daily and have the deepest tests: SQLite, PostgreSQL, MySQL/MariaDB
and DuckDB with data files and folders. SQL Server, ClickHouse, DynamoDB,
ODBC and S3 buckets are newer and have seen fewer real servers (S3 only
an S3-compatible store in a container so far), so the table now has an
Experimental column for them, with one sentence saying what that means.
Nothing changes in the program: an experimental adapter is built, shipped
and tested like the others. It moves to Stable once it has been used
against real servers for a while without surprises.

### 2026-11-20 — `cargo deny` checks the dependencies (20.10)

The workspace pulls in 556 crates, and the rule that every dependency's
licence must be compatible with MIT/Apache-2.0 was checked by nobody. A
`deny.toml` now lets `cargo deny check` do it: known vulnerabilities and
unmaintained crates from the RustSec database, an allow-list of permissive
licences (a copyleft or unknown one fails), and crates.io as the only
source. It looks at every feature on the five release targets. Today it
passes: no advisory, every licence on the list. Two versions of the same
crate are allowed, since they cost size, not correctness. The wildcard
check is off for now: the workspace's own crates depend on each other by
path without a version, which the tool counts as a wildcard, and which
also has to change before the crates can be published (19.5). It runs
locally for now; a CI step is in the backlog with the rest of CI.

### 2026-11-20 — MySQL over TLS no longer crashes: the adapter chooses its TLS provider (20.9)

Connecting to a MySQL server that offers TLS, which MySQL 8 does out of
the box, with the default `prefer` (or `require`) ended the app with a
panic: "Could not automatically determine the process-level
CryptoProvider". mysql_async builds its TLS setup from rustls's
process-wide provider, and rustls only picks one by itself when exactly
one is compiled in. The full binary has two: ring, used everywhere, and
aws-lc-rs, which the SQL Server driver links (the backlog already wants
it gone). The MySQL adapter now installs ring before it connects, the
same line the SQL Server adapter has had since it was added. Checked
against MySQL 8.4 in a container: `prefer` and `require` connect with
`TLS_AES_256_GCM_SHA384`, `disable` in plain text, and a wrong password
is still refused once. It went unseen because the MySQL tests connected
with `tls=disable`, and a test run of the MySQL crate alone has only ring
compiled in; the `prefer` test added with 20.3 runs in the whole-workspace
build, where the fault shows.

### 2026-11-20 — Transport security: warn about remote connections that aren't encrypted or verified (20.3)

Postgres and MySQL default to `prefer` (TLS if offered, certificate not
checked, plain text otherwise) and ClickHouse to plain HTTP, and nothing
said which a connection ended up with. The defaults stay, since local and
container databases rarely have TLS, but connections now report their
transport through a defaulted `Connection::transport()`: Postgres asks
`pg_stat_ssl` once after connecting to learn what `prefer` got, MySQL
knows which branch of its `prefer` succeeded, ClickHouse and SQL Server
report from their settings, plugins report nothing. After connecting to a
host that isn't this machine (not loopback, a socket, or behind an SSH
tunnel or a command run before connecting), the status line says once
that the connection is not encrypted, or encrypted without a certificate
check, and names the setting that fixes it. MySQL `prefer` no longer
retries in plain text after any error: only when the server has no TLS or
the handshake fails, so a refused password isn't sent again unencrypted;
an integration test counts the server's `Aborted_connects` to prove it.
The README's "secure by default" bullet becomes what is true, and
SECURITY.md says how connections are protected. Decision record:
[ADR 0018](docs/decisions/0018-transport-security-defaults.md).

### 2026-11-20 — Project trust: a project file runs nothing until trusted (20.1)

A `.tablecli/connections.toml` found above the working directory was
loaded without asking, and its connections can run shell commands
(`password_command`, `before_connect`) and read any environment variable
through `${env:NAME}`: in a cloned repository, `tablecli prod -e "select
1"` ran the project's password command at once. Now a project's
connections are used only once the user trusted that folder with that
exact file, recorded in `state.db` (the canonical folder path and the
file's text); a changed file is untrusted again. Untrusted, they are
listed as such but never resolved by name, connected to, edited or
duplicated, so none of their commands run and nothing is expanded.
Choosing one in the TUI (or expanding it in the catalog, or editing it)
shows the project's path, every command its file would run and every
environment variable it reads, and asks. `tablecli name`, `-e` and `-f`
exit with an error naming the project; `--trust-project` trusts the
project found from the current directory, for scripts and CI. When
tablecli saves a connection into a trusted project's file, it stays
trusted; an untrusted one stays untrusted, unlike the plan's wording,
because writing one connection into a file doesn't vouch for the rest. The
walk up now stops at the home directory on Windows too (`USERPROFILE`),
compared canonically. The text is stored rather than a hash so no new
direct dependency is needed. Decision record:
[ADR 0017](docs/decisions/0017-project-trust.md).

### 2026-11-20 — Read-only guard: the first word counts whatever follows it (20.2)

`read_only_violation` dropped every word followed by `(` before looking at
the first one, so `EXEC('DROP TABLE t')` had no words left and passed, and
`COPY (SELECT 1) TO PROGRAM 'id'` was judged as a `SELECT`; `SELECT
set_config('default_transaction_read_only','off',false)` lifted the
server's mode from inside a read. Now the first word of a statement is its
first keyword or name, whatever follows it, and must be a known read; a
statement that starts with anything else but a parenthesis (a quoted
procedure name on SQL Server) is refused, an empty one allowed. Only the
later scan for writing words still skips function calls (`replace(…)`).
Functions that lift the mode or act outside the database are refused by
name, also quoted or schema-qualified: `set_config`,
`pg_terminate_backend`, `pg_cancel_backend`, the large-object writers,
`dblink` and `dblink_exec`, `nextval`, `setval`, `load_extension` and a few
server-administration functions. MySQL executable comments (`/*! … */`,
`/*M! … */`) are code, so a statement containing one is refused, in every
dialect, since an ODBC or plugin connection may reach MySQL under another
dialect. `tx_read_only`, `super_read_only` and `read_only` join the
mode-change words, also as `@@` variables. `destructive` no longer takes
the update of an upsert (`ON DUPLICATE KEY UPDATE`, `ON CONFLICT … DO
UPDATE`) for an `UPDATE` without `WHERE`, and asks before `MERGE`,
`REPLACE INTO`, SQLite's `INSERT OR REPLACE` and `CREATE OR REPLACE TABLE`.
The usage guide now says which connections also enforce read-only on the
server and which rely on this check alone (standalone SQL Server, folders
and S3, ODBC, DynamoDB, plugins), where a function defined in the database
can still write.

### 2026-11-20 — Trigger and procedure bodies stay whole (20.5)

The statement splitter cut at every top-level `;`, so `CREATE TRIGGER …
BEGIN …; …; END` reached the database in pieces ("incomplete input" on
SQLite), in the editor and with `-f`. In a statement that starts with
`CREATE` (through `OR REPLACE`, `TEMP`, `CONSTRAINT` and `DEFINER = …`)
followed by `TRIGGER`, `PROCEDURE`, `FUNCTION` or `EVENT`, a `;` inside the
`BEGIN … END` body no longer ends it. Depth counts `BEGIN` and `CASE` up
and `END` down; `END IF`, `END LOOP`, `END WHILE` and `END REPEAT` close
blocks that never opened a level, `END CASE` closes the `CASE`, and `BEGIN
TRANSACTION` inside a body opens none. Postgres `BEGIN ATOMIC` bodies work
the same way; `$$` bodies already did. A plain `BEGIN;` is untouched: the
rule only applies once the statement is known to create a routine. Two
places where the splitter disagreed with the highlighter are fixed too:
MySQL double-quoted strings honour backslash escapes, and a name is read
whole, so a `$` inside or after it (`a$b$`) no longer opens a dollar
quote. A test runs a list of awkward statements through both and checks
they agree on where strings, comments and statements end. MySQL
`DELIMITER` stays unsupported (backlog).

### 2026-11-20 — A failed edit apply rolls back and keeps the edits (20.4)

Applying grid edits ran `BEGIN`, the edits, `COMMIT` and the re-read as an
ordinary run, which cleared the tab's results (and the pending edits)
before starting and stopped at the first error without rolling back: one
bad value lost every edit and left the session inside a transaction
(aborted, on Postgres). Now the grid and its pending edits stay until the
re-read starts, so a failure leaves them in place with the error in the
status line, ready to be corrected and applied again. When the failing
statement is inside the transaction the apply opened, the run sends
`ROLLBACK` before anything else and the transaction indicator shows none
open. A transaction the user opened (or manual commit) is left to them, as
before. Import already rolled back its own transaction; the apply now does
the same from inside the run, so nothing else can reach the connection in
between.

### 2026-11-20 — Private state files (20.6)

`state.db` holds every query run and the text of every tab, yet it, the
debug log and crash reports were created with the default mode, often
readable by other users of the machine; only `connections.toml` was
`0600`. On Unix the state directory is now `0700` and `state.db` (with its
`-wal` and `-shm`), `tablecli.log` and `crash-*.txt` are `0600`, set when
created and corrected when an existing file is opened, so upgrading fixes
files an older version wrote. `state.db` is created by tablecli before
SQLite opens it, because SQLite gives the `-wal` and `-shm` files the
database file's mode. The `$EDITOR` temporary file is created with
`create_new` and `0600`, so it never writes through a file or link planted
at that path. The helpers live in `tablecli_store::private`; Windows keeps
the user profile's own access rules.

### 2026-11-20 — Milestone 20 planned: hardening before going public

A review of the whole tree before the repository goes public found six
faults worth fixing first, so milestone 20 goes ahead of 19.4 and 19.5. A
project's `.tablecli/connections.toml` could run shell commands
(`password_command`, `before_connect`) without the user agreeing to it;
read-only mode let through statements whose first word is followed by
`(`; connections that aren't encrypted or verified said nothing; a failed
edit apply lost the edits and left a transaction open; the statement
splitter cut trigger and procedure bodies in pieces; and `state.db`, the
log and crash reports were created readable by other users. The plan is
in [docs/plans/milestone-20.md](docs/plans/milestone-20.md), with a test
per fix. What the review found and this milestone leaves out is in the
backlog. The README will also mark each adapter stable or experimental:
four are used daily, the others are newer and less exercised.

### 2026-11-17 — Contributor and security files (19.3)

CONTRIBUTING (build, tests, the house rules in short, pull requests),
SECURITY (report privately through GitHub's vulnerability reporting, and
what tablecli does with secrets), a short code of conduct adopting the
Contributor Covenant 2.1, issue forms for bugs and features, and a pull
request checklist. Blank issues are off and the issue page points
questions to Discussions, now enabled, and vulnerabilities to private
reports. Every contact goes through GitHub rather than an e-mail address,
consistent with the commits' no-reply address. The bug form asks for the
version, platform, database and the debug log or crash report, which hold
no passwords or cell values.

### 2026-11-17 — The README names the tool that inspired tablecli (19.2)

A "Why tablecli?" section now names Harlequin, credits it, and gives the
real reason tablecli exists: nothing to install first, one binary with no
Python or other runtime. Earlier the README named no other tool. Once
public, the first question people ask is "why not Harlequin?", and
answering it plainly is more honest than leaving them to guess. There is
no comparison table: those age quickly, invite disputes, and would claim
things about other tools we haven't measured, so the README says what
tablecli is and nothing about the rest. Install now lists the installers,
Homebrew and the release archives instead of "binaries come with the first
release". The quick start shows folders and S3. The demo GIF is
re-recorded with the current UI. `nix run` stays out until the flake
passes CI again (19.4).

### 2026-11-17 — History audit before going public (19.1)

Every commit becomes public, so all 257 were checked. gitleaks found no
secrets. Searches over every change and commit message found no personal
paths, private hostnames or addresses (only documentation examples such as
`10.0.3.7` and `127.0.0.1`), and no e-mail address in the files. Two things
were still in the tree and are fixed here: a test's sample error message
used a real connection name from another project, and a decision note
mentioned private plans. The owner then chose to rewrite history once (`git filter-repo`) for
what remained in old commits: the author address is now the GitHub no-reply
address, which links commits to the account without exposing a mailbox.
Session links were dropped from commit messages, an older wording naming
another tool was reworded, and the test string matches today's. The files
at the tip are byte-for-byte unchanged. The rc.3 tag and pre-release were
re-created on the new history with the same archives, without a rebuild.

### 2026-11-17 — Milestone 19 planned: going public

The code was ready before the project was: everything since rc.2 is in
rc.3, and the next large feature (queries across connections) makes a
better second announcement than a reason to wait. Public repositories run
GitHub Actions for free, which ends the habit of skipping CI to save
minutes. Before the switch: an audit of the whole history (every commit
becomes public), a README for strangers, contributor and security files,
CI back on, and 0.1.0 with its Homebrew formula.

### 2026-11-17 — Apple silicon release builds run on an Intel macOS runner

GitHub couldn't start the Apple silicon build of rc.3, twice ("not
acquired by Runner … capacity constraints" on its arm64 macOS runners),
while the Intel build ran at once. An Intel Mac compiles for Apple silicon
as readily as for itself (Xcode's clang and Rust both target both), so dist
now builds `aarch64-apple-darwin` on `macos-15-intel` too. One config line,
no workflow change (`dist generate --check` passes). Revert it when the
arm64 runners are reliable again: native builds avoid any cross-compiling
surprises.

### 2026-11-17 — Release archives list their binaries: tablecli and the DuckDB plugin

The first rc.3 build failed on every platform while packaging: dist ships
every binary a crate declares, and since rc.2 the crate also declares the
ODBC plugin. That plugin only builds with an opt-in feature, because it
needs unixODBC at build and run time, so it was never built and dist
couldn't find it. `[package.metadata.dist] binaries` now names what
releases ship: `tablecli` and `tablecli-duckdb`. The ODBC plugin stays a
build-from-source option, as the docs already said. Checked with a local
`dist build` before tagging again.

### 2026-11-17 — Version 0.1.0-rc.3

A third test pre-release: everything since rc.2 (milestones 6 to 18) in
users' hands before going public, S3 with real AWS accounts most of all,
which the tests can only reach through a local S3-compatible server.

### 2026-11-17 — Milestone 18 done: docs and timings (18.6)

The README lists folders and S3 buckets as sources, and the docs say how
to open them and what is read when. Timing tests, each failing if it slows
down; debug build, local S3 server:

| Check | Time |
|---|---|
| A local folder of 10,000 files lists its first 1,000 (of 10,000) | 42 ms |
| An S3 folder of 1,100 sub-folders lists in two requests | 14 ms |
| The first page of a 2-million-row Parquet file on S3 | 89 ms |

The Parquet file's row count comes from its metadata. Release sizes: the
DuckDB plugin is 47.0 MB (42.9 before; the AWS SDK, as ADR 0016 measured)
and the main binary 15.4 MB, unchanged.

### 2026-11-17 — Files come back, and are found by name (18.5)

The pieces were already generic, so this is mostly tests. A browsed file is
saved with its tab like a table: the path names the file by its location,
so the tab reloads it with its filter and sort after a restart (Enter, as
for tables). Catalog search finds listed files by their name, not their
location. Folders and buckets join the recent connections like any other
target. Background prefetching only opens databases and schemas, so a Files
connection is never crawled: nothing is listed until it's expanded, which
matters on a bucket with millions of keys. Files stay out of autocomplete,
since a location isn't an identifier.

### 2026-11-17 — Files show their columns, structure and row counts (18.4)

A file in the catalog expands to its columns and types, from DuckDB's
`DESCRIBE`: a CSV is sniffed, a Parquet file read from its footer. The
structure view (`I`) shows the same columns plus a File section with the
format and the location, and for Parquet the number of files (for a glob),
rows, row groups, compression and the writer. All of it comes from the
metadata, so a file of any size costs the same. A browsed Parquet file or
glob gets its exact row count the same way as soon as it opens, where
other tables have an estimate or nothing until `#`. `TableInfo` gained
`properties` (label, value) for such facts: a generic place rather than
Parquet fields in core.

### 2026-11-17 — S3 buckets as sources (18.3)

`tablecli s3://bucket/prefix`, or the Files form with an S3 URL, lists the
bucket like a folder. The plugin lists one level per request with the AWS
SDK, through rustls and `ring` like the other adapters, so there is no
second TLS stack. Its credential chain covers environment, profiles, SSO
and roles, plus Region, AWS profile and Endpoint URL options, and an access
key whose secret stays in the keychain. The credentials it resolves become
a DuckDB secret scoped to the bucket, renewed five minutes before temporary
credentials expire, so listing and reading always use one identity. The
connection checks the bucket can be listed before it opens, and says why
when it can't: no such bucket, access denied, refused credentials, another
region, or the store can't be reached. DuckDB's errors on S3 data get a
hint too: the extension can't be downloaded, 403, 404. DuckDB's `httpfs`
extension is installed on connect, so later use works offline. A listing
stops after 1,000 entries and says there are more without counting them,
since counting would mean listing everything. Tests run against SeaweedFS's
S3 gateway in a container.

### 2026-11-17 — Folders as sources: the Files adapter (18.2)

`tablecli ~/data`, or a Files connection in the form, lists the folder in
the catalog: sub-folders, then CSV, TSV, Parquet and JSON files with their
format and size. Hidden files and other kinds of files are left out, and a
folder shows at most 1,000 entries plus a count of the rest. A file opens
like a table, and browsing (filter, sort, count, export) works because the
SQL names the file by its location. Two entries read several files as one
table: `*.csv` when a folder holds two or more files of a format, and
`**/*.parquet` when it holds `key=value` partition folders. The format of
partitioned files is found by looking down one branch, never by listing
the whole tree. The adapter lives in the DuckDB plugin as its second
adapter and runs an in-memory DuckDB, so the editor is DuckDB SQL over the
files. Paths can't leave the folder: catalog paths are checked segment by
segment.

### 2026-11-17 — Data files in the catalog: a `File` kind and display labels (18.2)

A file in a folder or bucket needs a name SQL can use and one people can
read. The catalog's `File` kind is named by the file's full location
(`s3://bucket/sales/part-0.parquet`, or an absolute path), which becomes a
string literal in SQL, and DuckDB reads a literal location directly. A
catalog entry may now carry a label, shown instead of its name, so the tree
shows `part-0.parquet`. Preview, browse (filter and sort in SQL), insert
name and copy name then work on files with no file-specific code. Relative
paths resolved through DuckDB's `file_search_path` were tried first: they
work for local folders but not on S3. Files are left out of autocomplete,
since their names aren't identifiers.

### 2026-11-17 — A plugin can serve several adapters (18.2)

The folder and S3 sources of milestone 18 are a second adapter, "Files",
in the DuckDB plugin: it needs DuckDB's readers, and a second plugin
binary would carry another 43 MB copy of DuckDB. Extending the DuckDB
adapter instead would have put folder and S3 options (region, endpoint,
keys) in every DuckDB connection form. So the protocol gained an optional
part: `hello`'s result may list `adapters`, tablecli registers each, and
each session names its adapter in `hello`. Plugins with one adapter and
older plugins are unaffected; an older tablecli sees the first adapter.

### 2026-11-17 — Files and S3: listed in the plugin, read by DuckDB (18.1, ADR 0016)

A spike against an S3-compatible server settled how milestone 18 works.
DuckDB reads everything we need (partitions, Parquet metadata, writes too),
but its `glob` can't list one level of a bucket: `*` leaves out the
sub-folders and `**` lists every key, which doesn't scale to big buckets.
So the plugin lists folders itself, with the AWS SDK for S3 (one level per
request, in pages), and hands the credentials it resolved to DuckDB, so
listing and reading use one credential chain: environment, profiles, SSO,
roles, or a key kept in the keychain. DuckDB's S3 extension is installed
when an S3 source connects (about 1.4 s, once) so later use works offline,
and S3 errors are reworded to say what to do. Cost: about 4.5 MB on the
plugin, none on the main binary. `object_store` would cost 2.4 MB but
can't read AWS profiles or SSO. Tests use SeaweedFS's S3 gateway, since
MinIO's images now need an account.

### 2026-11-17 — Backlog: a smaller main binary; S3 needs no bigger plugin

Measured by removing each adapter in turn: of the main binary's 15.3 MB,
DynamoDB's AWS SDK is 3.6 MB, SQL Server 2.5 MB (1.7 MB of it a second TLS
stack), MySQL 1.4 MB, Postgres 0.8 MB. DynamoDB as a plugin, with the TLS
stack dropped, goes to the backlog: real work for a gain that matters
mostly once the project is public. Milestone 18 notes that DuckDB fetches
its S3 extension on first use (signed, cached, about a second), so S3
adds nothing to the plugin binary.

### 2026-11-17 — The README says why DuckDB is a separate program

Its size surprised people: 43 MB for the plugin, against 15 MB for
tablecli. The README now says it's the whole DuckDB engine, why it runs as
its own process (only when used, and its crashes stay out of the app), and
that deleting it is the light install. Building from source states the
current sizes.

### 2026-11-17 — The DuckDB plugin's engine is compiled at -O2

The `tablecli-duckdb` plugin was 49.3 MB, about 98% of it the DuckDB
engine compiled from C++ at `-O3` (the Rust code is about 1 MB). A size
study measured the options. At `-O2` the plugin is 42.9 MB (9.0 MB as
`.tar.xz`) and queries run at most 15% slower. Optimising for size (`-Os`)
gives 38.5 MB but up to 40% slower aggregates and joins, which matter once
files and S3 go through DuckDB (milestone 18). Dropping the bundled Parquet
and JSON extensions saves 3 MB but downloads about 67 MB of extensions on
first use. Linking to a shared libduckdb is larger in total, or follows
another engine version. A packer (UPX) breaks code signing on macOS. One
profile override in the workspace `Cargo.toml`. The main binary is
unchanged: DuckDB was never in it.

### 2026-11-17 — Milestone 18 planned: files and S3 as catalog sources

Data files become a source like a database: a folder or an S3 bucket is a
root in the catalog, expanding into folders and CSV, TSV, Parquet and JSON
files that open like tables. Roots in the one tree rather than tabs in the
catalog, so search, completion, the finder and saved tabs work for files
without new code. Reading goes through the DuckDB plugin, which reads these
formats locally and over S3, keeping the main binary small; each opened file
becomes a view, as `tablecli sales.csv` already does. Cloud documents and
spreadsheets are left to plugins: their logins and APIs don't fit a terminal
tool's core. How the S3 support in DuckDB ships (bundled or fetched) waits
for the binary size study.

### 2026-11-17 — Catalog arrows: bigger, brighter, and a click toggles

The tree's arrows were `▸`/`▾` in the dim colour: small in most fonts and
hard to tell apart from the indent. They are now `▶`/`▼` in the text
colour, in the catalog and in the cell viewer's JSON tree. A single click
on a row's arrow expands or collapses it, for every kind of row. Tables
needed this most: since a double-click on a table opens its rows, nothing
on the mouse showed its columns any more, while a double-click still
expanded a schema. A click elsewhere on a row still only selects it, so
picking a table to act on never changes the tree.

### 2026-11-17 — Milestone 17 done: docs and timing checks (17.12)

The architecture notes describe the results views, the pages, the shared
tab strip and the saved view state; the README mentions Mermaid files and
pages. Each new path has a timing test that fails if a frame gets slow,
measured in a debug build (a release build is several times faster):
reading 300 tables of Mermaid takes 8 ms; drawing them from text, read
and laid out, 56 ms, once per run; 100 frames of a 300-table diagram 78 ms;
100 frames of a 1,000-tab strip 16 ms; a 100,000-line message wraps once
per width in 0.35 s, then draws in under a millisecond a frame.

### 2026-11-17 — Browsed tables come back with their filter and sort (17.11)

A table opened from the catalog is now saved with its tab as what it
browses: the table's catalog path, the filter and the sort, plus the
columns' names and types when there is a filter, since `col = 5` or text
matched in every column needs them to become a `WHERE`. Saving them makes
reloading one query instead of one to learn the columns and another to
filter. At the next start the tab says what it will load ("Rows of
orders, filtered by …: Enter loads them") and `Enter` in the pane runs it
in place. It does not run on its own: unlike a diagram, which reads only
the catalog, a table can be large or slow, and a start that fires a query
per saved tab would surprise. The editor still holds the SQL, which runs
as a plain query if you run it yourself.

### 2026-11-17 — Object kinds have one text name, in core

`ObjectKind::name` and `ObjectKind::from_name` give each kind a stable
name (`table`, `materialized_view`, …), moved from the plugin protocol so
saved tab state can name catalog paths the same way (17.11). The protocol
is unchanged: it still sends `folder` for kinds it has no name for.

### 2026-11-17 — Pages: a failed statement is the last page of its run (17.10)

A run with several result sets already showed a label per set above the
grid. Those labels are now drawn by the shared tab strip (ADR 0015), so
they look and behave like the main tab bar: the shown page highlighted
and kept in view, `‹ N` / `N ›` counting hidden pages (a click shows the
nearest), and the wheel over them switching pages. When a statement fails
after earlier ones returned rows, its error is now the run's last page,
shown, its label in the error colour (as the background while shown, so
the text stays readable), with the rows still a key away (`J`). Before, the
error went only to the status bar, which the next action overwrote.
Statements that only change rows still get no page, and an error with no
rows before it is still the pane's only message.

The result sets stay on the tab instead of moving into `View::Grid` as the
plan said: pages index over them and the error page, the grid is reached
from 129 places, and moving the sets would change them all for no
difference in behaviour (ADR 0015, amended).

### 2026-11-17 — Long messages draw only their visible lines

A message in the results pane (a long error, a big notice) used to be
wrapped from its first line on every frame, so a 100,000-line message
cost about 35 ms a frame in a debug build however it was scrolled. Each
line's wrapped height and where it starts are now worked out once per
pane width (about 0.35 s for that message in a debug build, once), and a
frame draws only the lines it shows: under a millisecond, scrolled
anywhere. A test checks the partial draw against drawing the whole text at
every scroll position, wrapped lines included.

### 2026-11-17 — Mermaid ER text draws without a database (17.9)

A tab whose text is a Mermaid `erDiagram` draws it in the results pane
when the tab opens (`:e diagram.mmd`, restored at start) and when it is
run (`r`/`R`), which for this text means "draw" rather than "send to the
database", so no connection is needed. Not as you type: a half-written
line would flash errors, and drawing 300 tables on every key costs more
than it gives. Text that can't be read shows the error and its line in
the pane. A drawing made by `:erd` whose text is unchanged is kept, with
what it needs to be rebuilt from the database; edited text is redrawn
from the text. `Enter` on a table drawn from text opens the table of that
name in a connected catalog, the tab's connection first, or says there is
none.

### 2026-11-17 — Mermaid ER text is read back in core (17.9)

`tablecli_core::erd::parse` reads `erDiagram` text into the same
`Diagram` that `:erd` builds from a database, so text written by hand or
saved earlier can be drawn without connecting. It reads what the writer
produces (a round-trip test holds them together) and the common Mermaid
forms around it: entity blocks, aliases, `PK`/`FK`/`UK`, comments,
relationships in any direction and cardinality, front matter and styling
lines, which are skipped. A relationship becomes a foreign key on its
"many" side, named by its label, which for text tablecli wrote is the key's
columns. Cardinalities written as words (`1 to many`) are not read yet;
they get an error naming the line, as does anything else not understood.
Hand-written in core rather than through a parser crate: the grammar is a
few line shapes and the error messages matter more than coverage.

### 2026-11-17 — Tab state lives on the tab, not in the diagram text (17.8)

Saved tabs gained a `view` column (state migration 10) holding what the
results pane showed, as JSON tagged by kind. For a diagram it is the
schema or database and the tables picked, so a restored diagram tab is
rebuilt from that rather than from a `%% tablecli :erd` comment line in
the Mermaid text. The editor now holds only plain Mermaid that any other
tool reads unchanged. Tabs saved with the old comment line are upgraded
on first restore: the line is read once, turned into the view state and
removed from the text. A view kind this version does not know is kept as
it is and written back, so a newer state file survives an older binary.

The migration is one-way: an older binary opening the upgraded state file
sees a schema it does not know, shows "History disabled" and runs without
history and saved tabs until it is upgraded. Nothing is lost.

### 2026-11-17 — A diagram tab that can't be redrawn says why in its pane (17.7)

When a restored diagram tab is redrawn and that fails (a table is gone,
the database errors) or finds no tables, the reason now shows in that
tab's results pane, as a message you can scroll and copy, as well as in
the status bar, which the next action overwrites. A new diagram from
`:erd` has no tab yet when it fails, so its error stays in the status bar.

### 2026-11-17 — The diagram is a results view (17.6)

The diagram became `View::Diagram`, implementing the same interface as
messages: it draws, scrolls (through the shared `Scroll`), takes keys and
clicks, and names its scope. Its keys ask the app for the existing
actions (`/` find, `y` copy, Enter open; a double-click opens too)
instead of calling into it. Gone: the tab's separate `diagram` field and
the intercepts for it in key, wheel, click, scrollbar and scope handling,
and its two scrollbar targets. Behaviour is unchanged. New tests drive the
view directly (drawing, both scroll directions, resize, keys, clicks, the
outline, the title, 100 frames of a 300-table diagram) and through the
app (Shift+wheel across, scrollbar, `?`, a run replacing it).

### 2026-11-17 — A message has its own keys: `y` copies it (17.5)

With a message (an outcome or an error) in the results pane, `?` and the
hint bar now list the message's keys (`y` copies it, the scrolling keys)
first, and leave out the grid's, which don't apply. A long database error
is often wanted elsewhere (a ticket, a search); copying it took selecting
in the terminal. `Scope::replaces_grid` names the scopes that stand in
for the grid (the diagram, the message), replacing a one-off check. The
action is `message_copy` for `[keys]`.

### 2026-11-17 — Messages in the results pane are a view (17.4)

A statement's outcome (`OK`, `3 rows affected`) and an error are now a
`View::Text` in the tab, set at the moments they happen, instead of a
separate `outcome` field the pane worked out what to show from. The view
wraps and scrolls through the shared code (keys, wheel, scrollbar, also
a click on the track), and wraps only when the pane's width changes, so
a 100,000-line error stays cheap to draw. The stopgap that made long
errors scroll is gone. The hints before any result ("Running…", "Run a
query…") stay worked out from the tab's state, so they can't go stale.
Key, wheel, click and scrollbar handling ask the tab's view first, which
is where the diagram and later views plug in. Tests follow each run
transition on a real database (outcome, numbered outcomes, rows, error,
error after rows, a new run).

### 2026-11-17 — `view.rs`: the interface every results view implements (17.3)

`PaneView` (title, scope, render, scrollbars, scroll, jump, key, click),
`Handled` (what a view did with a key or click: nothing, done, or an
action for the app to perform) and `Scroll`, the shared offset and
viewport with the scrolling keys every view larger than the pane gets
(`j k h l`, `H L`, page keys, `g G`, `0 ^ $`). Unit tests cover each
operation, each key, the edges and a pane not drawn yet. Nothing uses
them yet; the views move in from 17.4.

### 2026-11-17 — One tab strip component (17.2)

The main tab bar's drawing moved into `ui/tabstrip.rs` as `TabStrip`: a
row of labels with the active one highlighted and kept in view, an
optional `×` per tab and `+` at the end, `‹ N` / `N ›` markers for hidden
tabs, and custom styles per label (an error page). It returns hit areas
and never touches the app, so each caller maps clicks to its own actions;
the result pages of a multi-statement run (17.10) will use the same
component instead of a second, different strip. Finding the first tab to
show is now linear in the number of tabs. No visible change.

### 2026-11-17 — Milestone 17 planned: one container for the results pane

The results pane's displays (grid, message, diagram) were each
special-cased across drawing, keys, mouse, scrollbars and the `?` menu,
and more are coming with non-SQL databases. They become views behind one
small interface ([ADR 0015](docs/decisions/0015-results-pane-views.md)),
with uniform scrolling, keys and saving. A multi-statement run shows one
page per result, errors included, in a tab strip that is the same
component as the main tab bar. A diagram tab is saved as tab state rather
than a comment in its Mermaid text, and Mermaid text draws by itself.
Browse tabs are saved too and reload on Enter. No new selection mode is
needed: what runs is already chosen by `R`, Ctrl/Alt+Enter, vim visual
and mouse selection.

### 2026-11-17 — A long error in the results pane scrolls

An error (or notice) longer than the results pane was cut off with no way
to see the rest. It now scrolls like the grid and the diagram: `j`/`k`,
page keys, `g`/`G`, the wheel, and a scrollbar to click or drag; a new run
starts back at the top. This is a stopgap inside the current code: how the
results pane picks and drives what it shows (grid, message, diagram,
future views) is being redesigned as one container.

### 2026-11-17 — A click in the editor moves the cursor; a drag selects

Clicking in the editor only focused it; the cursor stayed put and moved
only with the keys, unlike any other editor (vim included, with the mouse
on). A left click now puts the cursor on the clicked character (past a
line's end: its end; below the text: the last line), and dragging from
there selects, in either mode. Wide characters count by their width.

### 2026-11-17 — Restored diagram tabs are redrawn from the database (16.7)

Tabs are saved as their name and text, so a diagram tab came back after a
restart as Mermaid text with an empty results pane. The Mermaid now
carries a comment line after `erDiagram`, `%% tablecli :erd @schema:public
orders+`, saying what was drawn (the database or schema, and the tables
named). When a tab whose text starts that way is shown without a drawing,
and its connection is up, the diagram is read again from the database and
drawn in place, and the text is refreshed to match. Reading it again
rather than saving the drawing means it can't show a schema that has
since changed. It's tried once per tab per run: a table that's gone, or
any error, shows in the status bar and leaves the text as it is. Keeping
the request in the text instead of a new `state.db` column needs no
migration (an older tablecli could no longer open a migrated `state.db`),
and also works for a `.mmd` file saved with `:w` and opened later; Mermaid
ignores `%%` lines.

### 2026-11-16 — ER diagrams get their own line in the README's features

The diagram was a clause at the end of the Catalog line, easy to miss; it
now has its own entry, as it's one of the things that sets tablecli apart.

### 2026-11-16 — Date formatting stays hand-written, not `jiff`

With `jiff` already in the Postgres adapter, replacing `temporal.rs` with
it was weighed. It would save about a dozen lines (days to a calendar
date) and nothing else: psql's formats (`BC` years, `mons` in intervals)
stay custom, `jiff` dates end at 9999 while Postgres and DuckDB store
dates far past it (a fallback would stay), and core, used by every build,
would gain the dependency. Recorded under ADR 0004.

### 2026-11-16 — Milestone 16 done (16.6)

The keys and commands are in `docs/usage.md` as each landed; the README's
catalog line now says the diagram can be limited to a few tables.

### 2026-11-16 — `:erd name …` draws only some tables (16.5)

`:erd orders customers` draws just those tables (matched by name or
`schema.table`, ignoring case, separated by spaces or commas); `orders+`
adds the tables `orders` references and those referencing it, one step
out. A name nothing matches is an error naming it, rather than a diagram
quietly missing a table. On a schema of hundreds of tables the whole
drawing is hard to read; the tables around one are usually what's wanted.
Finding the tables that point at `orders` needs every table's keys, so a
`+` reads all the tables' structure (slower on a big schema); plain names
read only the named ones. The 300-table cap still bounds what's drawn.

### 2026-11-16 — Open a table from the diagram (16.4)

`Enter` on the outlined table (found with `/` or clicked), or a
double-click on its box, opens its rows in a new tab, as Enter does in the
catalog. A diagram is often where you spot the table you want; going back
to the catalog to find it again was a detour. Each diagram table now keeps
its catalog path (`DiagramTable::path`) for this.

### 2026-11-16 — Tab list: `'` or `:tabs` (16.3)

A popup lists every tab as `number:name` (the current one marked, running
ones with ⏳); typing filters it (fuzzy), Enter or a click goes to the tab.
With many tabs, or long names, the tab bar only shows a few and stepping
with `[` `]` gets slow. `'` was picked because no pane uses it in NORMAL
mode and Ctrl keys stay with the shell; it's also in the palette as
`:tabs` and rebindable as `tab_list`.

### 2026-11-16 — A click on the zoom label leaves the zoom (16.2)

The top bar's `zoomed (Esc)` label is now its own button: a click on it
unzooms. Before, the whole right side of the bar opened the connections
list, so clicking the label to get out did something unexpected.

### 2026-11-16 — Milestone 16 planned: tab list, zoom click, diagram tables

Four small things from using the diagram and many tabs, planned together:
a list of every tab to pick from, a click on the zoom label to leave it,
opening a table from the diagram, and `:erd` limited to named tables (and
their neighbours). The last two came from the backlog; the tab list was
added to it a moment ago and is promoted because tabs pile up fast.

### 2026-11-16 — Hidden tabs are reachable with the mouse

When tabs don't fit, the bar showed a bare `…` that did nothing, so the
tabs past it were only reachable with `[` `]`. Now `‹ N` and `N ›` say how
many tabs are hidden on each side and a click selects the nearest one, and
the wheel over the bar moves to the previous or next tab. The bar still
scrolls to keep the active tab in view. A list of all tabs to pick from
(for many tabs with long names) is left for later, in the backlog.

### 2026-11-16 — Esc leaves the zoom

`Esc` now unzooms when it has nothing else to do: it still closes a popup,
leaves INSERT mode, clears a selection or a search, cancels a running query
or drops a diagram's outline first. Esc is where people reach to get out of
a mode, and `z` alone was easy to forget; the top bar now says
`zoomed (Esc)`.

### 2026-11-16 — Diagram documented; the README demo shows it (15.6)

The usage guide has a Diagram row (keys, limits, the Mermaid text in the
editor) and the catalog and palette entries point to it; the README lists
the diagram under Catalog. The demo now runs `:erd`, finds `order_items`
with `/` and zooms the pane with `z`; the GIF grew to about 3 MB, worth
it for the feature people are least likely to expect in a terminal.

### 2026-11-16 — `:erd` draws the diagram in the results pane (15.3–15.5)

`:erd` opens a tab whose results pane shows the tables as boxes (name,
then each column with its type and `PK`/`FK`) and each foreign key as a
line from the referenced table down to the one holding the key; the
Mermaid text is in the tab's editor, to save (`:w`) or copy (`y`).

- **Scrolling:** arrows or `hjkl`, `H`/`L` half a screen across, PgUp/PgDn,
  `g`/`G`, `0`/`$`, the wheel (Shift or a sideways wheel goes across), and
  scrollbars both ways that can be clicked.
- **Finding a table:** `/` lists the tables, typing filters them (fuzzy),
  Enter scrolls to one and outlines it; a click on a box outlines it too.
- **Keys:** a "Diagram" scope in the keys menu (`?`) and the hint bar,
  instead of the grid's keys, which don't apply.
- **Wide tables:** at most 24 columns per box, keys first, then `… N
  more`; long names and types are cut with `…`.
- **Two keys between the same tables** share one line.
- **Running a query** in the tab replaces the drawing with its results,
  like any tab.
- The layout is computed with the catalog read, off the UI thread, once.
- The Mermaid text is no longer copied by itself when the diagram opens:
  the clipboard isn't overwritten unasked, and `y` copies it.

*Why:* a diagram you can read where you work beats text to paste
somewhere else; see [ADR 0014](docs/decisions/0014-erd-layout-engine.md).

### 2026-11-16 — The diagram is data in core (15.2)

`erd::diagram` returns the tables (`Diagram`) instead of Mermaid text, with
the links between drawn tables and each column's key mark worked out in
one place. Mermaid is built from it, unchanged, and the drawing (15.3)
uses the same names and links, so the two never disagree.

### 2026-11-16 — ER diagram layout by ascii-dag; Rust 1.92 or newer (15.1)

Drawing the diagram needs a graph layout (levels, crossing reduction,
routing lines between boxes). The `ascii-dag` crate does that, with nodes
of any size whose contents we paint, and has no dependencies of its own.
A Mermaid-to-text renderer was tried first: fine on a few tables, but its
grid placement broke the lines on a twelve-table schema. The crate needs
Rust 1.92, so the minimum supported version goes from 1.88 to 1.92.
See [ADR 0014](docs/decisions/0014-erd-layout-engine.md).

### 2026-11-16 — Milestone 15 planned: the ER diagram drawn in the terminal

`:erd` only produced Mermaid text, to be drawn somewhere else. Milestone
15 draws it in the results pane: tables as boxes with their columns, one
line per foreign key, scrollable, with `/` to find a table. The 300-table
limit stays: that many lay out in about 10 ms, into a large drawing the
pane scrolls through. Choosing a subset of tables goes to the backlog.
See [milestone 15](docs/plans/milestone-15.md).

### 2026-11-16 — README lists themes again

Themes (dark, light, nord, gruvbox, dracula, solarized-light, with a live
preview in `:theme`) had dropped out of the shortened feature list; they
are one of the first things people look for in a terminal tool.

### 2026-11-16 — README shorter; databases listed as supported and planned

The Why and feature lists went into more detail than someone browsing
the repo needs. Why is now three one-line reasons (the benchmark numbers
stay in docs/benchmarks.md); "What it does" is "Features", with short
names (Catalog, Editor, Results, Export, Connections, Safe by default,
Scriptable) and one line each. Databases are a two-column table,
supported (✅) and planned (⏳, from the backlog), so the state is clear
at a glance; built in versus plugin is left out, since only DuckDB and
ODBC are plugins and that matters only when building from source.
Each reason and feature has an emoji so the lists scan quickly; the OS
keychain moved from Connections to "Secure by default", next to
read-only mode and write confirmation.

### 2026-11-16 — Demo recorded on a larger screen

At 1200×720 and an 18 px font the demo showed about 105×30 cells: panes
were cramped, result columns cut off and the palette barely fit. 1600×960
was roomy but, scaled down to the README's width, hard to read; it is
now 1440×864 at 16 px (about 145×43 cells).

### 2026-11-16 — README rewritten; demo re-recorded

The README had fallen behind: a "10 MB binary", "clickable buttons",
install commands for a Homebrew tap and Nix that don't exist yet, and
none of what came since (command palette, compare, Parquet, the JSON
tree, write protection, Docker, project files). It now says why (one
binary, memory, keyboard and mouse, with the benchmark numbers), which
databases are built in or plugins, what it does in six lines, how to
build it until the first release, a quick start with the six keys that
matter, and where to ask. The demo GIF is re-recorded on the current UI,
ending with the keys menu and the command palette.

### 2026-11-16 — The palette lists each thing once

Actions whose only key is a `:` command (Commit `:commit`, Rollback
`:rollback`) appeared twice in the command palette, as the command and
as the action. They're now listed as commands only.

### 2026-11-16 — One popup component; actions as hints in the border

Popups had grown three ways of showing their actions: filled buttons on
their own line (Connections, Confirm, Export…), hints in the bottom
border (History, Saved…), and hints in the title (keys menu, palette);
Connections even had two. Every popup now goes through one component
(`ui/modal.rs`): a rounded frame with the title on top, sized to fit or
tall, recorded for click-outside and the wheel, and its actions as hints
in the bottom border, `<enter> connect · e edit · <esc> close`: the key
in the key colour, then what it does, each one clickable; the main action
bold, a destructive one red (with a red frame for confirmations). When a
window is too narrow, hints are dropped from the end, the last one
(close) kept. The connection form, which draws itself, uses the same hint
row. Chosen over filled buttons, which read as dated in a terminal and
cost a line, and close to how keyboard-first terminal tools show keys,
while staying clickable.

### 2026-11-16 — Export: pick the format, the extension follows; alerts

The export prompt was a one-line box where only the file's extension
chose the format. It is now a dialog with a Format row showing every
choice (CSV, TSV, JSON, JSON Lines, Parquet; `←→`, Tab or a click) above
the file name. Changing the format rewrites a known extension or adds one
(`file.csv` → `file.json`, `file` → `file.json`), typing a known extension
picks its format, and the name is otherwise free. The last format used is
the next default. A row of choices rather than a dropdown: five options
fit on one line and stay one key away.

Things that can't be done are now said in an alert (a small dialog with
`OK`, closed with Enter, Esc or a click outside) instead of the status
line: an empty result can't go to Parquet (it needs a row to know the
columns' types), and Parquet without the DuckDB plugin installed.

### 2026-11-16 — Definitions coloured and laid out; the formatter knows CREATE TABLE

The definition viewer (`s`) showed the database's text as plain,
uncoloured lines, in whatever layout the database prints (some on one
line), unlike the editor after `F`. Definitions of tables, views and
indexes now go through the same formatter, and every definition is
coloured like the editor; routines and triggers keep the layout they
were written in. The formatter itself squashed a `CREATE TABLE` onto one
line: its column and constraint list now gets one item per line, which
also improves `F` in the editor (`CREATE TABLE … AS SELECT` keeps its
query layout).

### 2026-11-16 — One scrollbar, the wheel everywhere, lists that scroll

Scrollbars differed: a thin line on the panes, a full block in the keys
menu and palette. There is now one style, defined once and used by every
scrollbar: a half-block thumb (`▐`, `▄` across) on a thin track. The mouse
wheel now works in every popup (it moves through the list as the arrows
do, or scrolls the cell viewer) and in the editor, three lines per notch
like the panes. The connections list grew taller and scrolls with the
selection (rows past the bottom used to be cut off), with a scrollbar;
History takes the screen's height, with a scrollbar beside its list.

### 2026-11-16 — Export to Parquet through the DuckDB plugin (14.6)

A `.parquet` file name in the export prompt (`E`) now writes Parquet. A
Parquet writer (Arrow and friends) would add megabytes to a binary that
is 14 MB for every database; the DuckDB plugin already has one. So the
rows go to a temporary JSON Lines file the usual way (from the grid, or
streamed by re-running a read-only query for every row), and an
in-memory database of the plugin converts it with `COPY … TO … (FORMAT
parquet)`, detecting numbers, booleans and timestamps; the temporary file
is removed. Without the plugin installed, the prompt says what's needed.
An empty result can't be written (Parquet needs a row to know the
columns' types from JSON).

### 2026-11-16 — A command palette, and a keybindings menu that reads at a glance

`:` only opened a one-line prompt in the editor, and commands such as
`:erd` or `:compare` had to be known. `:` now opens a tall command
palette from any pane (not while typing): every `:` command and every
action, with their keys or syntax, filtered as you type (fuzzy, by name or
description, a description's start ranking first). Enter runs the
selection, a command that needs an argument is filled in to complete,
Tab completes, and a full line (`save monthly`, `compare 2 by id`, `12`)
runs as typed. The commands are listed in one table that a test checks
against the parser.

The keys menu (`?`) is redrawn the same way: tall, two columns (keys
right-aligned in the key colour as `<ctrl+s>`, `<enter>`; the description
beside them), a green `─── Section` heading per group (this pane first,
then Global, then the other panes; no headings while filtering), and a
scrollbar. Before, a long list ran off the bottom of the screen.

### 2026-11-16 — Author and "Ask a question"

The keys menu's footer shows the version and the author; About gains
an Author line and an "Ask a question" link (key `a`) to the project's
GitHub Discussions, also shown with the version at the bottom right of
the status bar when the window is wide enough (110 columns). No donation
link for now.

### 2026-11-16 — SQL Server: aws-lc-rs stays until tiberius changes

The SQL Server adapter still compiles aws-lc-rs although ring does the
cryptography. tiberius 0.13 asks for `tokio-rustls` with its default
features (which include aws-lc-rs) and names aws-lc-rs in its own code
as the fallback provider, so no feature setting here removes it, and the
project doesn't patch or fork dependencies. Measured with a throwaway,
uncommitted copy of tiberius on ring: 1.8 MB of the 14.35 MB release
binary. Recorded in [ADR 0012](docs/decisions/0012-sqlserver-driver.md);
the fix belongs upstream.

### 2026-11-16 — SQL Server: EXPLAIN from showplan XML

`X` / `:explain` on SQL Server shows the estimated plan, `:explain
analyze` the actual one, as the same tree as Postgres and SQLite (operator,
object and index, estimated cost and rows, the filter; actual rows and
milliseconds when analyzed; the step with the highest cost of its own
marked). SQL Server has no `EXPLAIN` statement: `SET SHOWPLAN_XML ON` (or
`SET STATISTICS XML ON`) must be a batch of its own before the statement,
on the same session, and must be switched off after, or the next
statement returns a plan instead of rows. A single `execute` can't do
that, and three separate ones could interleave with a query the user
starts meanwhile, so `Connection` gains an optional `plan(sql, analyze)`
(default: none) that the adapter implements while holding its session;
it always switches the setting off, and drops the session if that fails.
The XML is read by a small element reader in the binary rather than a
new dependency: showplan documents are machine-written, need no DTD, CDATA
or text content. Analyze keeps the read-only rule of the other databases
(only reads run). The marked step uses estimated cost in both modes:
SQL Server's elapsed times include child operators in row mode but not in
batch mode, so "own time" can't be derived reliably.

### 2026-11-16 — SQL Server: `GO` cuts a script into batches

For SQL Server only, a line holding just `GO` (any case, optionally a
repeat count up to 9999 and a `--` comment) separates batches, as in
SQL Server's own tools. Once such a line appears anywhere in the text,
batches are delimited by `GO` alone and `;` stops splitting: that is what
lets `CREATE PROCEDURE … BEGIN …; …; END` run whole, which splitting on
`;` made impossible. Text without a `GO` line still splits on `;`, so
ordinary scripts, and scripts written for other databases, behave as
before. `GO n` repeats its batch `n` times when the whole script runs;
the batch under the cursor runs once. `GO` inside strings, quoted names
and comments, or after other text on its line, is ordinary code.
### 2026-11-16 — The catalog opens from a cache (14.9)

On a big or distant database the tree, and the table names that
autocomplete uses, waited for every listing on each start. Each listing
is now cached per connection in `state.db` (migration 9, in the plugin
protocol's JSON form). The first time a node opens in a run, its cached
children show at once (even before the connection is up), and the
database is listed in the background; the tree only changes if the
listing did, and the cached nodes below are listed in turn. `r` always
asks the database. Deleting a saved connection forgets its cache. The
cache holds names only (tables, columns, types), like the rest of
`state.db`.

### 2026-11-16 — Compare two result sets (14.5)

Checking a migration, a fix or a replica meant eyeballing two grids.
`:compare` diffs the first two result sets of a tab (two queries run
together), and `:compare 2` diffs tab 2's result (before) with this tab's
(after). Rows are matched by `by col, …`, else by the table's primary key
when both sides have it, else compared whole (as multisets, so duplicates
count). The differences open in a new tab with a `change` column —
`added`, `removed`, or a `changed: before` / `changed: after` pair — and
the columns of both sides matched by name; identical rows are left out
and counted in the status line. Values compare as shown, so an integer
and a decimal that print the same are equal across databases. A side cut
at the row limit is flagged, since only its first rows were compared.

### 2026-11-16 — A Mermaid diagram of the foreign keys (14.8)

An ER diagram screen is too much for a terminal, but people want one in
their docs. `:erd` (or `e` in the catalog's actions menu on a connection,
database or schema) builds a Mermaid `erDiagram` of the tables below it:
columns with their types, `PK`/`FK` marks, and one relationship per
foreign key (optional when a key column may be NULL). It opens in a new
tab (`:w` saves it) and is copied, ready to paste into Markdown, which
code hosts and wikis draw. Built in core from the existing structure
queries; system schemas and the server's other databases are left out,
and one diagram holds at most 300 tables.

### 2026-11-16 — Reorder columns, remembered per table (14.7)

Hiding columns (12.5) left wide tables with their key columns far apart.
The column picker (`X`) now lists columns in display order and moves the
selected one with `K`/`J` (or Shift+↑/↓); `R` restores the table's order.
The grid keeps a display order over the result's columns, so sorting,
edits, filters and keys still refer to the real columns; moving the
cursor, the selection and copying follow what's on screen (exports keep
the query's columns, as before). For a table's rows the order is
remembered per connection and table in `state.db` (migration 8), like
hidden columns.

### 2026-11-16 — Postgres `timestamptz` in the session time zone (14.3)

`timestamptz` values were always shown in UTC (`+00`), while `psql` shows
them in the session's `TimeZone`. tablecli now reads the session time
zone on connect (and again after `SET TIME ZONE`, `SET timezone`, `RESET`,
a reconnect, or the end of a transaction) and shows each value in it,
with the offset in force at that instant (`+01` in winter, `+02` in
summer, `+05:30`), also inside arrays. A zone the system doesn't know, or
UTC, keeps the `+00` form. Converting needs the time zone database, so
the Postgres adapter now uses `jiff` (MIT/Unlicense), reading the system's
zone files rather than bundling them: about 260 KB more binary.

### 2026-11-16 — A plugin's slow first start gets a second chance (14.2)

The first start of a new or rebuilt plugin executable can take more than
the 5-second probe limit on macOS, while the system scans the binary; the
plugin (DuckDB, ODBC) then went missing until the next launch. A probe
that gets no answer in time is now tried once more with 20 seconds; the
second start is fast. A plugin that can't start at all still fails at
once, and the normal case is unchanged.

### 2026-11-16 — Milestone 14 planned

Loose ends first (SQL Server's `GO` and EXPLAIN and binary size, plugins
that start slowly the first time, Postgres `timestamptz` in the session
time zone), a release candidate when the maintainer says so, then the
features asked for most: comparing result sets, Parquet export, column
order, a Mermaid diagram of foreign keys, and an on-disk catalog cache.
See `docs/plans/milestone-14.md`.

### 2026-11-16 — The debug log records which keys the terminal sends

Shortcuts depend on what the terminal (and any multiplexer in between)
actually sends, which differs widely on macOS. With `--log debug`, the log
now has a line per special key or key with a modifier (code, modifiers,
whether the editor was typing) and, at start, whether the kitty keyboard
protocol is on and which terminal reported itself. Plain characters are
never logged: they may be passwords or data.

### 2026-11-16 — SQL Server adapter (milestone 13.3)

- **`tablecli-sqlserver`, on by default:** `tablecli
  sqlserver://sa@host:1433/shop` (or `mssql://`), the connection form, and
  SQL Server containers in the Docker list. *Why:* the most requested
  database we didn't speak. **tiberius 0.13** (pure-Rust TDS, MIT/Apache)
  with rustls and the ring provider: one binary, no OpenSSL or platform
  TLS. See [ADR 0012](docs/decisions/0012-sqlserver-driver.md).
  *Cost:* the release binary grows from 11.8 to 14.3 MB (macOS arm64),
  partly because tiberius' rustls feature also compiles aws-lc-rs.
- **Encrypted and verified by default.** *Trust server certificate* for
  self-signed servers (the official images), *Strict* for TDS 8.0,
  *Disable* for local servers; URL parameters use the connection-string
  names (`encrypt`, `trustServerCertificate`). *Why:* safe by default, and
  every common setup is one option away.
- **A `SqlServer` dialect in core:** `[name]` quoting, nested comments,
  `N'…'` literals, and `Dialect::limited_select` writing `SELECT TOP n`
  where the others write `LIMIT n`, used by previews and table browsing.
  The browse filter, row estimate, CSV import types and `EXPLAIN` (not
  available yet) know it too. *Why:* T-SQL has no `LIMIT`, so browsing
  needed dialect knowledge; it belongs next to the other dialects, and core
  stays driver- and UI-free.
- **Catalog:** databases › schemas › tables, views, routines › columns,
  indexes, from each database's `sys` views, on a second session (READ
  UNCOMMITTED, 5 s lock timeout) so browsing never waits behind a running
  statement or an open transaction. DDL: a reconstructed `CREATE TABLE`
  with constraints and indexes; views, procedures and functions from
  `sys.sql_modules`. Table structure (`I`) and foreign-key following work
  through the core's dialect queries.
- **Values:** decimal/numeric/money as exact text, `time`/`datetime2` with
  their full 7-digit fraction, `datetimeoffset` with its offset, GUIDs,
  bytes, xml as text. Statements without rows report `@@ROWCOUNT`; `BEGIN`
  becomes `BEGIN TRANSACTION`, so manual-commit mode works.
- **Read-only:** SQL Server has no read-only session; the adapter asks for
  `ApplicationIntent=ReadOnly` (routes to a readable secondary in an
  availability group) and the app's guard checks every statement. *Why:*
  the honest equivalent; the docs say the guard is what protects a
  standalone server.
- **Cancel reopens the session.** The attention signal stops the batch,
  but tiberius 0.13 reads only the first of the server's two replies, which
  would leave the session out of step for good; so the session is closed
  and the error says temporary tables and an open transaction are gone.
  Rows past the row limit are read and dropped (like MySQL) for the same
  reason. *Trade-off:* stopping a runaway statement over keeping session
  state.
- **Tests** start `mcr.microsoft.com/mssql/server:2022-latest` (amd64,
  emulated on Apple silicon) through `tablecli-testdb`, or use
  `TABLECLI_TEST_SQLSERVER_URL`.
### 2026-11-16 — Shell editing keys stay shell keys

The previous entry made `Ctrl+J` run and `Ctrl+B`, `Ctrl+F`, `Ctrl+T`
toggle the catalog, find and open a tab, in every mode. That broke the
rule that shell editing keys are never taken over: people who edit with
`Ctrl+B`/`F` (back/forward), `Ctrl+T` (transpose) and `Ctrl+J` (newline)
lost them while typing. They are back to editing. App shortcuts are the
NORMAL-mode keys, ⌘ where the terminal passes it through, and only
`Ctrl+S` / `Ctrl+O`, which a line editor doesn't use, in every mode (the
connection form keeps `Ctrl+T` for Test: its fields aren't shell lines).
To run while typing on macOS: Option+Enter with Option as Meta (the docs
say where to turn it on per terminal), `Ctrl+Enter` in kitty-protocol
terminals, or `F5`; the hint bar shows `⌥⏎` or `^⏎` accordingly.

### 2026-11-16 — Start in terminals that don't report the cursor

Found while benchmarking: under a pseudo-terminal with no emulator behind
it (`script`, some serial consoles and remote shells) tablecli exited at
start with "The cursor position could not be read". ratatui's
`Terminal::clear` asks the terminal for the cursor position so it can put
it back; in the alternate screen there is nothing to put back, so the
screen is now cleared directly and both of ratatui's buffers reset (the
same full repaint, without the query). Also used when coming back from
`$EDITOR` and from `Ctrl+Z`.

### 2026-11-16 — Benchmarks, with a script anyone can rerun (13.2)

"Fast and light" needed numbers. `scripts/bench.sh` builds the release
binary, generates a million-row table, and measures binary size, startup,
time and peak memory for small and large results on SQLite and (with
`--postgres`, in a throwaway container) Postgres, plus the TUI's memory
with a result on screen; results and method are in `docs/benchmarks.md`.
It needs only tools macOS ships (Perl, `expect`, `/usr/bin/time`) and runs
with an empty home directory so personal settings and saved tabs don't
skew it. Headline: 11 MiB binary, 5 ms start, a million rows streamed in
about 11 MiB, 15 MiB for the TUI with 10,000 rows, and 72 ms for the first
10,000 rows of a 100-million-row Postgres join. Comparisons with other
tools wait until the project is public.

### 2026-11-16 — JSON opens as a tree in the cell viewer (13.5)

Indented JSON is readable but a large document is a long scroll. A JSON
cell now opens as a tree: objects and arrays fold and unfold (arrows,
Enter, double-click, `+`/`-` for all), folded nodes show how many keys or
items they hold, and `y` copies the selected value while `p` copies its
jq-style path (`.items[2].name`); `t` switches to the indented text. Small
documents open fully expanded, bigger ones (300 nodes or more) two levels
deep. The tree has its own small parser instead of `serde_json`, which
would sort the keys and rewrite numbers (`1.10` → `1.1`): the viewer shows
the document as stored.

### 2026-11-16 — Postgres stops at the row limit on the server (13.4)

A query returning more rows than the grid keeps used to make the driver
read and discard the rest of the result: on a huge table the session
stayed busy (and the server kept working) long after the grid was full.
Row-returning statements run with a row limit now read through a
server-side cursor, `FETCH`ing 1000 rows at a time and closing it at the
limit. Outside a transaction the cursor has its own `BEGIN … COMMIT`;
inside the user's, a savepoint keeps a statement that can't be a cursor
from aborting it, and such statements run as before. A million-row
`SELECT` with a per-row delay now returns its first rows in about a
second. See [ADR 0013](docs/decisions/0013-postgres-server-side-cursors.md).

### 2026-11-16 — Milestone 13 planned

Next: the macOS shortcut and dialog fixes, benchmarks to back the
performance claims with numbers, SQL Server (the most requested database
not supported yet), Postgres server-side cursors so a row limit also stops
the server, and a JSON tree in the cell viewer. See
`docs/plans/milestone-13.md`.

### 2026-11-16 — Shortcuts use Ctrl on macOS too; ⌘ is a bonus

On a Mac none of the ⌘ shortcuts reached the app: macOS terminals keep ⌘
for their own menus (⌘T, ⌘W, ⌘F, ⌘S…), Terminal.app never sends it to the
program, and multiplexers drop the kitty keyboard protocol that carries
it. Every ⌘ shortcut now has a Ctrl key that works in every terminal and
mode, and that is what the app shows: `Ctrl+S` save, `Ctrl+O` open,
`Ctrl+F` find, `Ctrl+T` new tab, `Ctrl+B` toggle catalog, `Ctrl+T` test in
the connection form. ⌘ still works where it arrives. Running is `Ctrl+J`
(a distinct byte in raw mode, unlike `Ctrl+Enter`, which only kitty-protocol
terminals tell apart from Enter); the top bar, hints and editor placeholder
show `Ctrl+Enter` when the terminal supports it and `Ctrl+J` otherwise.
Trade-off: in INSERT mode `Ctrl+B`, `Ctrl+F` and `Ctrl+T` no longer move
the cursor or transpose as in readline (the arrows do); `Ctrl+W`, `Ctrl+U`,
`Ctrl+A`, `Ctrl+E` and `Ctrl+K` keep their editing meaning, so closing a
tab stays `W` in NORMAL mode (or ⌘W, or a click on its ×).

### 2026-11-16 — A click outside a dialog closes it

Dialogs used to swallow clicks outside them, so with the connections list
open a click on the catalog did nothing. Each dialog now records the area
it covers when drawn; a click outside closes it as `Esc` would (a
confirmation is declined, a filter undone, a first `Esc` that only clears a
filter is followed by another) and, once nothing is open, the click reaches
the pane underneath. The connection form closes the same way only when
nothing was typed in it; otherwise it says "Unsaved changes: Esc discards
them", so a stray click never throws away a half-filled form.

### 2026-11-16 — Project connections are edited in the app

Project connections were read-only in the app, which made the connection
form behave differently depending on where a connection came from. The
form's Folder field now decides where a connection is saved: "this
project" writes the project's `.tablecli/connections.toml` (editing a
project connection saves it back there, and a new one can be created
there), any other folder the user's own file; changing it moves the
connection between the two. Deleting removes it from whichever file holds
it. The "this project" folder itself isn't written to the file, and
passwords still go only to each person's keychain.

### 2026-11-16 — Project files: .tablecli/ in a repository (12.9)

Teams want the connections and queries of a project next to its code. A
`.tablecli/` folder, found by walking up from the start directory (but not
past the home directory, whose config is the user's own), now provides
`connections.toml` (same format as the user's file, listed under "Saved ›
this project", found by name on the command line) and `queries/*.sql` (one
file per saved query; `:save` writes there inside a project, `L` lists them
first). Plain files, not a database, so they review and merge in git.
Project connections are read-only in the app: editing them there would
mean rewriting a shared file from a form; the status says to edit the file.
Passwords never go in it: each person's keychain, a password command or
`${env:NAME}` supplies them. Relative SQLite and DuckDB paths are resolved
against the repository root so they work from any subdirectory. Milestone
12 is complete.

### 2026-11-16 — Run a command before connecting (12.11)

SSH tunnels covered one way of reaching a private database; production
databases are as often behind `kubectl port-forward`, an SSM session or a
VPN. A server connection's **Run before connecting** field takes any shell
command: tablecli starts it, waits for the database port to accept TCP
connections (or for the command to finish with the port open), connects,
and kills the command when the connection closes, with the same
keep-alive wrapper the SSH tunnel uses. `{port}` is replaced by a free
local port that becomes the connection's address, so the command needs no
fixed port (the placeholder has no `$`, unlike `${env:…}`, which is
expanded first). The command runs through the user's shell on purpose: it
is the user's own setting, like a password command.

### 2026-11-16 — Folders, duplicate, demo database (12.15)

- A connection's **Folder** field groups it in the connections list
  (`Saved › work`). It's a plain connection option, so nothing changes in
  the profile format or for adapters, and saved tabs (keyed by profile id)
  survive moving a connection between folders.
- `y` in the list duplicates a saved connection into a new form named
  "… copy". The password isn't copied: reading it could trigger a keychain
  prompt, and a copy is usually for a different user or server anyway; a
  password command is copied.
- `tablecli --demo` writes a small shop database (customers, products,
  orders with foreign keys, an index, a view, a CHECK; a few thousand rows)
  to `demo.db` in the state directory and opens it, so tablecli can be
  tried, and screenshots made, without a database. The data is generated
  by SQL at startup rather than shipped in the binary.

### 2026-11-16 — Suspend, column widths, text in BLOBs (12.16)

- `Ctrl+Z` (when not typing, where it stays undo) or `:suspend` leaves the
  TUI and stops tablecli like any shell job; `fg` brings it back as it was.
  The terminal is restored before stopping and set up again after.
- `{` and `}` narrow and widen the cursor's column (up to 200 columns); a
  column sized this way is no longer grown to fit its values.
- The cell viewer shows bytes that are valid, printable UTF-8 as text
  ("bytes as text"), since JSON or text in BLOB columns is common; other
  bytes stay hex.

### 2026-11-16 — Databases in Docker containers (12.12)

Local databases usually run in Docker, and connecting meant reading the
compose file for the port and password. The connections list now has a
**Docker containers** section: opening the list runs `docker ps` and
`docker inspect` in the background (3-second limit, silent without
Docker), recognises Postgres-family, MySQL, MariaDB and ClickHouse images,
and builds a URL from the published port and the image's environment
(`POSTGRES_USER`/`POSTGRES_PASSWORD`/`POSTGRES_DB`, `MYSQL_*`, `MARIADB_*`,
`CLICKHOUSE_*`); `Enter` connects. It shells out to the `docker` CLI rather
than linking a Docker API client (no dependency, works with Docker Desktop,
Colima or OrbStack the same way), and keeps adapters unaware of Docker: a
table in `docker.rs` maps images to a URL template that the adapter parses
like any other URL. Containers without a published port are left out: on
macOS their network isn't reachable from the host.

### 2026-11-16 — History: each statement once, pins, preview (12.14)

Running the same query ten times filled the history with ten copies; the
list now shows each statement once, at its latest run (every run is still
recorded, with its time and duration). `Ctrl+P` pins a statement to the
top; pins are kept per statement text in `state.db` (migration 7), so they
survive pruning of old runs. The selected statement is shown in full under
the list, since a one-line summary of a long query rarely says which one it
is. `Enter` already inserted at the cursor rather than replacing the editor.

### 2026-11-16 — Structure page: comments, checks, triggers (12.13)

The structure page (`I`) now also shows column comments (Postgres, MySQL),
CHECK constraints (Postgres, MySQL 8.0.16+ and MariaDB) and triggers
(Postgres, MySQL, SQLite). Unique constraints were already there, as unique
indexes. These come from separate queries after the main ones, and a
database that refuses one (an older server, a missing catalog view) still
gets the rest of the page.

### 2026-11-16 — Environment variables in settings; --password-stdin (12.10)

Connection settings and secrets can hold `${env:NAME}` (or `${NAME}`),
replaced when connecting, so one saved connection can point at different
hosts per shell, or take its password from the environment CI already
sets. It happens in the one function both connecting and the form's Test
button use, before the SSH tunnel. An unset variable is an error, not an
empty string (an empty host or password fails later with a confusing
message); `$${` escapes. For scripts, `--password-stdin` reads the password
from stdin's first line instead of the keychain, so it never appears in the
process list or shell history.

### 2026-11-16 — Vim editing in the editor (12.8)

The editor's NORMAL mode had movement only; it now has the vim editing
people reach for: `d` and `y` with motions (`h j k l w b e 0 $ g G`), `dd`
`yy` (line-wise, `p`/`P` put lines below/above), `x` `D` `C` `A` `I` `O` `e`,
counts, and `V` for whole lines (extend with `j`/`k`, then `d` `y` `c` `>`
`<`, or `r` to run just those lines). The rule was that tablecli's own keys
keep their meaning, so the key list bends where vim's clashes: `r` still
runs, `R` runs all, `v` opens `$EDITOR`, `X` explains, `F` formats, `c`
opens connections (so no `c` operator; `C` changes to the end of the line),
and `1` `2` `3` still switch panes, so a count starts with 4–9 (any digit
continues one or follows an operator: `d2w`, `12j`). The modeless preset
has no NORMAL mode and is unaffected.

### 2026-11-16 — Copy rows as INSERT; duplicate a row (12.7)

`C` then `i` copies the selected rows (or the cursor's) as `INSERT`
statements, into the table they came from (qualified and quoted for the
dialect) or a `table_name` placeholder for other queries, hidden columns
left out: handy for moving a few rows between databases or into a test
fixture. `D` adds a pending copy of the cursor's row without its primary
key, so the database assigns one; `w` reviews it like any edit. No DEFAULT
value was added for editing: an untouched cell of a new row already gets
the column's default, and an empty string is what an emptied cell gives.

### 2026-11-16 — Row view and editing a cell in $EDITOR (12.6)

`r` shows the cursor's row with one field per line, names aligned, so a
wide row reads top to bottom (`c` copies it; `C` already copies rows as
JSON). While editing a cell, `Ctrl+E` opens its value in `$VISUAL` /
`$EDITOR` through the same hand-over as the query editor's `v`, and the
edited text comes back into the cell box for Enter to keep: long text and
JSON values are easier to change there than on one line.

### 2026-11-16 — Hide columns, remembered per table (12.5)

Wide tables made the grid hard to read. `x` hides the cursor's column and
`X` lists every column with a checkbox (Space toggles, `a` shows all).
Hidden columns are skipped by cursor movement and left out of copied
blocks; export still writes every column (it is a data export, not a
screenshot). For a table's rows the choice is stored in `state.db` per
connection and table (migration 6) and applied whenever the table is shown
again; for other queries it lasts until the next run. Reordering columns is
left for later: hiding covers most of the need at a fraction of the
complexity.

### 2026-11-16 — Rows that reference a row (12.4)

`o` followed a foreign key to the row it points to; `O` now goes the other
way: it lists the tables with a foreign key to this table (`orders.customer`,
`invoices.cust`) and opens the rows holding this row's key in a new tab
(directly when there is only one). The incoming keys come from a new core
query, `referencing`, per dialect (Postgres `pg_constraint`, MySQL
`KEY_COLUMN_USAGE` filtered on the referenced schema so it stays fast on
big servers, SQLite's `pragma_foreign_key_list` over the schema, standard
`information_schema` elsewhere); a key declared without columns
(`REFERENCES t` in SQLite) uses the table's primary key.

### 2026-11-16 — Completion finds tables in schemas not loaded yet (12.3)

Completion already fetched the tables of up to 64 databases or schemas in
the background, so a server with more had tables completion couldn't see.
When a table name is expected (after `FROM`, `JOIN`, `INTO`, `UPDATE`) and
none matches, the remaining schemas load once, at most 256 more, and the
popup updates as they arrive. The cap keeps a server with thousands of
schemas responsive; catalog search (`/`) still loads them all on request.

### 2026-11-16 — Every database of a Postgres server (12.2)

A Postgres connection is bound to one database, so the catalog only showed
that one. Its root now ends with an **Other databases** folder listing the
server's other connectable databases; `Enter` on one opens it as its own
session (`prod › analytics`) with the same host, user, tunnel and password
(a saved connection's keychain entry or password command is reused without
creating a new profile). A separate session per database, rather than
switching one connection back and forth, keeps tabs, browsing, editing and
transactions unambiguous about which database they run in. MySQL and
ClickHouse already listed every database.

### 2026-11-16 — Production connections: environment badge and write confirmation (12.1)

Between "anything goes" and `--read-only` there was nothing, and
`--read-only` is too strict for daily work on production. Each connection
now has an Environment (shown as a coloured badge: production red, staging
yellow, development green) and a Confirm writes level: auto (production
confirms every write, staging destructive ones), destructive (`DROP`,
`TRUNCATE`, `ALTER … DROP`, any `DELETE`, `UPDATE` without `WHERE`), all, or
never. The confirmation lists each statement with the reason. Destructive
detection is a token scan in core (`destructive`), so a `WHERE` inside a
subquery doesn't count and `ON DELETE CASCADE` or `FOR UPDATE` don't
trigger it. Both settings are plain connection options, so they're saved
with the profile and need nothing from adapters; `--env` marks a URL or
file. Statements already confirmed elsewhere (a drop from the actions menu,
reviewed grid edits, imports) don't ask twice, and headless runs don't ask.

### 2026-11-16 — No other projects named in the repository; the name is stable

Docs and decision records described designs by pointing at other tools;
they now say what we do and why in our own words (the research notes on
other projects are removed). A comparison with alternatives belongs in the
README once the project is public, not in design notes. The name tablecli
is no longer provisional.

### 2026-11-16 — Browse big tables on the server (11.9)

A table opened from the catalog showed its first 1000 rows, and filtering
or sorting only saw those: the most common complaint about terminal
database browsers. Such a tab now keeps what it shows (filter, sort, limit)
and runs `SELECT * … WHERE … ORDER BY … LIMIT n+1` for every change: `/`
filters with the same syntax as before, translated to SQL per dialect
(`ILIKE` on Postgres and DuckDB, `LIKE` with the default case-insensitive
collations on MySQL and SQLite, `LOWER(CAST(…))` elsewhere); `s` sorts;
reaching the last row doubles the limit.

Why re-run with a bigger limit rather than fetch `OFFSET` pages: the result
stays one consistent snapshot in one order (pages read at different times
can skip or repeat rows when the table changes), editing and keys keep
working on a plain result, and doubling keeps the total work within twice
the rows finally shown. Why `n+1`: it says whether more rows exist without
a count. Counting is explicit (`#`) because `COUNT(*)` can take minutes on
a big table; Postgres and MySQL show the catalog's estimate meanwhile.
These steps don't go to history, and the global row limit doesn't apply to
them (the memory cap still does).

### 2026-11-16 — Three fixes found by comparison (11.10)

- The tab bar stopped at the first tab that didn't fit, so the active tab
  could be off screen; it now scrolls to keep it visible, with `‹` when
  tabs are hidden on the left.
- Pasting only worked in the editor and the connection form. It now works
  in every text box (filter, `:` prompt, rename, find, catalog search, edit
  cell, password, history and saved-query filters), with line breaks turned
  into spaces; the editor also accepts bare `\r` line breaks.
- Headless table output printed control characters from cell data as is,
  so a value holding an ESC sequence could change the terminal (colours,
  title). They are now shown escaped (`\x1b`); the TUI grid already
  dropped them. CSV, TSV and JSON output stay byte-exact.

### 2026-11-16 — Reopen a closed tab (11.8)

`U` (or `:reopen`, `Alt+T` with modeless keys) brings back the last closed
tab: its query text, name, connection and file, not its results (they can
be large; running it again is one key). The last 20 closed tabs are kept
for the session; empty ones aren't kept. Reopening into a window with only
an empty tab replaces it.

### 2026-11-16 — Tab width and completion keys (11.7)

`tab_width` in settings.toml (default 4, 1–16) sets the indent of every
editor. `accept_completion` in `[keys]` chooses which keys take a
suggestion (default Tab and Enter), so with `accept_completion = "tab"`
Enter always starts a new line. It lives in `[keys]` with the actions,
although it isn't one, because that is where people look for key settings.

### 2026-11-16 — Themes: presets, a picker, colour overrides (11.6)

`theme` accepts four presets (nord, gruvbox, dracula, solarized-light) as
well as auto, dark and light; `:theme` previews them live; `[colors]` in
settings.toml changes any colour by name (`keyword = "#c678dd"`,
`tab_active = "16 on 117"`). Presets are just colour lists applied on top
of the dark or light theme with the same mechanism as `[colors]`, so there
is one code path and adding a preset is a table entry. Hex colours become
the nearest 256-colour entry unless `COLORTERM` says the terminal takes
24-bit colour, because Terminal.app (the macOS default) garbles 24-bit
sequences. The picker applies for the session only: settings.toml is
hand-edited, so tablecli doesn't rewrite it. Unknown names and bad colours
are reported, never fatal.

### 2026-11-16 — Plans revised from a review of what users ask for

A wider review of open-source terminal database browsers (their features,
open issues and pull requests, what users ask for most) reshaped the plan.
In milestone 11, server-side sort (11.9) grows into browsing big tables:
filter and sort run on the server, more rows load as you scroll, and the
row count says whether it is exact or estimated, because filtering only the
first 1000 rows was the most common complaint. A new 11.10 fixes three
bugs found by comparison: the active tab could be hidden when tabs
overflow, pasting was ignored outside the editor, and headless table
output passed control characters from cell data to the terminal. Themes
(11.6) gain bundled presets and a picker. Milestone 12 collects the rest:
write protection for production, every database of a server, reverse
foreign keys, a column picker, a row view, vim editing, project files,
pre-connect commands, Docker discovery and more. See
[milestone-11.md](docs/plans/milestone-11.md) and
[milestone-12.md](docs/plans/milestone-12.md).

### 2026-11-16 — ClickHouse adapter (11.5)

ClickHouse is the most requested database for terminal SQL tools. The
adapter talks to the HTTP interface rather than the native protocol: it is
documented, stable across versions, works through proxies and load
balancers (and ClickHouse Cloud), and needs only a small HTTP client
(`ureq`, rustls with ring like the other adapters) instead of a native
driver. Results use `JSONCompactEachRowWithNamesAndTypes` and stream line
by line, so the row limit stops reading and dropping the response cancels
the query on the server; `KILL QUERY` by `query_id` cancels on request.
64-bit integers come unquoted and decimals quoted with trailing zeros, so
values keep their exact form; arrays, maps and tuples show as JSON. Errors
that arrive after rows started are recognised in the stream. No session is
used, so the catalog can load while a query runs; the price is that `USE`
and `SET` don't persist, and there is no manual-commit mode (ClickHouse has
no general transactions anyway). Built in by default (`clickhouse`
feature). Tests run against a ClickHouse container. See
[ADR 11](docs/decisions/0011-clickhouse-over-http.md).

### 2026-11-16 — Open CSV, Parquet and JSON files directly (11.4)

`tablecli sales.csv` (also `.tsv`, `.parquet`, `.json`, `.jsonl`, `.ndjson`,
and globs like `'logs/*.parquet'`) opens an in-memory DuckDB, creates a
view named after the file and shows it. The SQL is put in the tab's editor
rather than hidden, so it is clear where the data comes from and easy to
change (another file, a filter). With `-e`/`-f` the view is created first,
so `tablecli sales.csv -e "select count(*) from sales"` works in scripts. A
target is only treated as a data file when no adapter claims it and the
file exists (or is a glob); it needs the DuckDB plugin or feature.

### 2026-11-16 — Copy works in Terminal.app (11.3)

Copying only wrote the OSC 52 escape sequence, which Terminal.app ignores
and iTerm2 only honours after a prompt or setting: on the default macOS
terminal, `y` did nothing. On a local macOS session copying now pipes to
`pbcopy` (as pasting already used `pbpaste`); over SSH, or if `pbcopy`
fails, OSC 52 is still used.

### 2026-11-16 — Reserved-word names are quoted (11.2)

Completion and "insert name" wrote lower-case names bare, so a table
`order` or a column `user` produced invalid SQL. `tablecli_core::is_bare_identifier`
now also rejects words reserved in any supported dialect (one shared list
of the reserved words that are plausible names, rather than one per
dialect: quoting a word that one dialect would have accepted bare is
harmless).

### 2026-11-16 — Postgres reconnects after a dropped connection (11.1)

After a server restart or a network drop, every statement failed with
"connection closed" until the user disconnected and reconnected. The
adapter now keeps its connection settings and, when the socket has closed,
opens a new session before the next statement, catalog load or DDL (the
cancel token follows). The statement that meets the closed socket still
fails: re-running it automatically could repeat a write. A transaction open
before the drop is gone, as it is on the server.

### 2026-11-16 — Milestone 11 planned: what users keep asking for

A review of what users of terminal SQL tools report and request, checked
against tablecli, found four bugs here (a Postgres connection never recovers
after a server restart; reserved-word names are inserted unquoted; copying
does nothing in Terminal.app; data files can't be opened directly) and a
set of often-requested features we lack: ClickHouse, custom themes, tab
width and completion keys, reopening closed tabs, and sorting cut-off
results on the server. See [milestone-11.md](docs/plans/milestone-11.md).

### 2026-11-11 — Zoom a pane; jump to a column (10.7)

`z` makes the focused pane fill the window (`Alt+Z` in the modeless preset;
the top bar says "zoomed"). Zoom is a mode rather than a pane: moving focus
with `1` `2` `3` or `Tab` shows the newly focused pane zoomed, so a zoomed
grid and a zoomed editor can be flipped between. In results, `f` moves the
cursor to the best-matching column as a name is typed (the catalog search's
fuzzy scorer), and `Esc` puts it back; `:col name` does the same from the
editor's command prompt. Milestone 10 is complete.

### 2026-11-11 — Autocomplete knows CTEs and subqueries (10.6)

Completion already resolved `alias.` to a catalog table. It now also knows
the tables a statement defines: CTE names and FROM subqueries complete as
tables (labelled `cte`) and `name.` / `alias.` complete their columns, read
from the explicit column list or the select list; `SELECT *` borrows the
source table's loaded columns. This is a token scan, not a parser: enough
for the shapes people type (and cheap on every keystroke), at the cost of
missing columns of expressions without an alias. Also fixed: a table used
twice kept only its first alias, and a CTE's own `name AS (…)` hid the
alias it was given later.

### 2026-11-11 — Catalog search (10.5)

`/` in the catalog (`Ctrl+F` in the modeless preset) finds a table, view,
schema or other object by name across connected sessions and jumps to it,
expanding its parents. Matching is a small subsequence scorer (`fuzzy.rs`,
no dependency): exact, prefix, word-start and consecutive matches score
higher, shorter names win ties, and relations rank above other kinds with
the same score. Columns are left out, so a search lists objects rather than
thousands of columns. Opening the search loads every non-system schema not
loaded yet (the autocomplete prefetch, without its budget), and results
update as they arrive; the loaded catalog is the cache, so there is no
on-disk cache yet.

### 2026-11-11 — Headless mode: `-e`, `-f`, `--format` (10.4)

`tablecli TARGET -e "SQL"` (or `-f file.sql`, `-e -` for stdin) runs the
statements without the TUI and prints every result set: an aligned table on
a terminal, CSV when piped, or `--format tsv|json|jsonl`. Connecting goes
through the same code as the TUI (`connections::open_connection`, split out
for this), so saved connections use the keychain or `password_command`, and
`--read-only`, `--timeout` and `--ssh` behave the same. Why these choices:

- Every result set is printed rather than only the last: output streams as
  it arrives, and which statement is "last with rows" isn't known up front.
- Machine formats reuse the export writers and stream with no default row
  limit (like an export); the table format must hold its rows to size the
  columns, so it keeps the 10000-row default. `--limit` now has no clap
  default so the two cases can differ; the TUI still defaults to 10000.
- Errors stop the run with exit code 1, the message on stderr, like `psql
  -v ON_ERROR_STOP=1`; a missing SQLite file is an error rather than created.

### 2026-11-11 — Copy and export use the grid as edited (10.3)

`y`, `Y`, the copy formats and export read the rows as loaded, so a cell
edited but not yet applied was copied with its old value and rows marked
for deletion were still exported. They now take what the grid shows. An
edited grid that hit the row limit is exported from memory rather than
re-read from the database, which would silently drop the edits.

### 2026-11-11 — Unapplied grid edits are no longer dropped silently (10.2)

Running a query in a tab replaced its results, and with them any edits not
yet applied with `w`. Now running, closing the tab or quitting first says
how many changes would be lost and waits for `y`. Applying edits itself
re-reads the rows without asking (`run_now`), since it consumes them.

### 2026-11-11 — MySQL and MariaDB checked end to end (10.1)

New tests against MySQL 8.4 and MariaDB 11 containers cover table
structure, applying grid edits (the edit test now runs the same steps on
SQLite and MySQL), importing a CSV, EXPLAIN and read-only connections. They
found two bugs, now fixed:

- `:import file schema.table` created a table literally named
  `"schema.table"`; a qualified name now targets that schema (a database on
  SQLite and MySQL).
- MariaDB has no `EXPLAIN FORMAT=TREE` or `EXPLAIN ANALYZE`, so `X` failed
  there. When MySQL-dialect EXPLAIN is refused, tablecli asks for MariaDB's
  JSON plan (`EXPLAIN`/`ANALYZE FORMAT=JSON`) and shows it indented, rather
  than detecting the server up front.

### 2026-11-11 — Milestone 10 planned: everyday speed

Milestone 9 loose ends first (MySQL was never checked end to end; running a
query silently dropped unapplied edits; copy ignored them), then the
features used daily: headless mode, catalog search, autocomplete aware of
CTEs and aliases, zoom and jump to column. Comparing results and queries
across connections stay planned for later. See
[milestone-10.md](docs/plans/milestone-10.md).

### 2026-11-11 — Integration tests in containers; CI is one Linux job

Integration tests now get real servers from `tablecli-testdb` (test-only):
`TABLECLI_TEST_*_URL` if set, otherwise a Postgres 17, MySQL 8.4
(`TABLECLI_TEST_MYSQL_IMAGE=mariadb:11` for MariaDB) or DynamoDB Local
container started with testcontainers and removed after the test.
`TABLECLI_TEST_CONTAINERS=0` turns containers off, `=1` makes a missing
Docker a failure. CI drops the Linux/macOS/Windows matrix and the
per-database jobs for one Linux job; platform builds remain on release
tags. Why: the matrix used most of the CI minutes for little coverage, and
integration tests should run locally without setup. See
[ADR 10](docs/decisions/0010-integration-tests-in-containers.md).

### 2026-11-10 — SQLite file tools

The actions menu on a SQLite database (or its connection) offers
**Database info** (file, size on disk, pages and page size, free pages,
journal mode, encoding, `user_version`), **Integrity check** and **Vacuum**
(confirmed, not on read-only connections). DuckDB gets **Database info**
(`PRAGMA database_size`). `:attach other.db as other` adds a second SQLite or
DuckDB file to the connection, and the catalog shows it.

- Info reads plain `PRAGMA "db".x` statements one at a time: the
  table-valued pragma forms don't all accept a schema the same way, and
  `pragma_journal_mode(x)` would set the mode instead of reading it.
- The confirmation for statements run from the menu now names its action
  (Drop, Vacuum) instead of always saying Drop.

Milestone 9 is complete.

### 2026-11-10 — Saved queries

`:save name` keeps the editor's text under a name; `L` (`Ctrl+L` in the
modeless preset) lists saved queries with a filter, Enter opens one in a new
tab, `Ctrl+D` deletes after asking.

- Stored in `state.db` (a fifth migration: `saved_queries`), next to history,
  with the adapter and connection they were written for. Saving an existing
  name replaces it.
- Not tied to a connection: a query opens in a tab of the active connection,
  so the same report runs against staging and production.
- `Ctrl+D` rather than `d` to delete, because typing filters the list.

### 2026-11-10 — Readable EXPLAIN

`X` in the editor (`F7` in the modeless preset, or `:explain`) shows the
plan of the statement under the cursor as a tree; `:explain analyze` runs
it and shows real timings.

- Postgres plans are read as JSON (`EXPLAIN (FORMAT JSON)`) and SQLite's
  `EXPLAIN QUERY PLAN` rows by their parent ids; both become one tree with
  cost and estimated rows (or time and actual rows), joins and conditions,
  and the step whose own work (its cost minus its children's) is highest is
  marked "◀ most work". MySQL `FORMAT=TREE` and DuckDB already print trees,
  shown as they are.
- `EXPLAIN ANALYZE` executes the statement, so it is refused for anything
  but reads, on every connection (not only read-only ones). SQLite has none.
- The plan runs on the connection directly, not through the grid, so the
  results stay as they were.

### 2026-11-10 — Import CSV, TSV, JSON and JSONL

`:import file [table]` loads a file into a new or existing table.

- **Review first:** a first pass counts rows and guesses column types; the
  confirmation shows the `CREATE TABLE` (or the existing columns) and the row
  count before anything runs.
- **Streamed and atomic:** a second pass reads the file on a blocking thread
  and sends 200-row `INSERT`s inside one transaction; `Esc` stops between
  batches and rolls back, and so does any error. Queries on that connection
  wait until the import ends, so they can't land inside its transaction.
- **Types:** integers, decimals and booleans when every value is one, else
  text; `007` stays text so codes keep their zeros. JSON keeps its own types
  and stores nested values as JSON text.
- A hand-written RFC 4180 reader (quotes, doubled quotes, newlines in
  fields, CRLF, BOM) rather than a CSV crate: forty lines. JSON uses
  `serde_json`, already in the build for plugins.
- Found on the way: the Postgres structure queries failed for a table that
  doesn't exist (`::regclass` raises); they use `to_regclass` now.

### 2026-11-10 — Edit rows in the grid, review the SQL, apply

`e` edits a cell, `a` adds a row, `d` marks rows for deletion, `u` undoes,
`w` shows the generated statements and applies them after a confirmation.

- **Nothing is written before the review.** Changes live in the grid
  (coloured; deleted rows struck through) and become `DELETE`, `UPDATE` and
  `INSERT` statements only on `w`, quoted for the dialect.
- **Rows are identified by the primary key only,** with its original values,
  so editing a key column still updates the right row. Tables without a
  primary key, views, and read-only connections refuse editing with a reason.
  SQLite's `rowid` isn't used: `SELECT *` doesn't return it, and adding it to
  previews would change what users see.
- **One transaction, then a re-read.** Applying runs `BEGIN … COMMIT` (or
  joins the open transaction in manual-commit mode, for the user to commit),
  then the table's query again, so the grid shows what the database now has.
  If a statement fails, the run stops and the status bar shows the open
  transaction with Commit/Rollback, rather than tablecli deciding.
- Added rows insert only the cells that were set, so column defaults apply.

### 2026-11-10 — Follow a foreign key

When the results are a table's rows (a preview, an opened table, or a row
reached this way), the header shows `PK type` and `→ table` instead of the
type for key columns, and `o` on a foreign key opens the referenced row in
a new tab (`SELECT * FROM ref WHERE key = value`, every column of a
composite key). A NULL key says there is nothing to open.

- **The tab remembers which table its rows came from, with the SQL that
  read them;** the link holds only while the shown result's SQL is the same,
  so editing the query into a join turns the marks off instead of guessing.
- Values become literals through the dialect (`sql_literal`: numbers as is,
  text quoted, bytes as hex), shared with editing next.

### 2026-11-10 — Table structure from catalog queries per dialect

`I` on a table (or **Structure** in the actions menu) shows its columns
with types, nullability, defaults and keys, its indexes and its foreign
keys, as a readable page. The structure is cached for following foreign keys
and editing rows (next).

- **Dialect queries in core, not a new adapter method.** `table_info` runs
  catalog queries through the existing `execute`: SQLite pragmas, Postgres
  `pg_catalog`, MySQL `information_schema`, and standard
  `information_schema` for DuckDB and ODBC. No trait change, no plugin
  protocol change, and every adapter of a dialect (plugins included) gets it.
  An adapter method can still be added later for engines whose catalog SQL
  doesn't fit a dialect.
- Verified on SQLite (composite and `WITHOUT ROWID` keys, `REFERENCES t`
  without columns) and Postgres (expression indexes, defaults); the DuckDB
  queries were checked with the DuckDB CLI. MySQL is untested here (no
  server on this machine).

### 2026-11-10 — Sort and filter results

`s` (or a click on a column name) sorts the loaded rows by that column:
ascending, descending, then the original order. `/` filters as you type:
plain text matches any cell; `col = 5`, `col > 5`, `col ~ text` and
`col is null` match one column. The title shows "2 of 3 rows" and the
filter.

- **In memory, on the loaded rows,** not by re-running the query with
  `ORDER BY`/`WHERE`: wrapping arbitrary SQL is dialect-specific and can
  change what a statement does. When the result was cut off, the status
  says so and suggests `ORDER BY`.
- A column sorts as numbers only when every value is one (so `10` follows
  `9`), else as text ignoring case; NULL is last both ways. The sort is
  stable.
- The grid keeps the rows and an index of shown rows, so the original order
  comes back for free and streaming rows are placed as they arrive.
- Copy, selection and export use the shown rows: exporting a sorted or
  filtered grid writes what you see rather than re-running the query.

### 2026-11-10 — Milestone 9 planned: what GUI database browsers have

Sort and filter, table structure, follow foreign keys, edit data in the
grid, import CSV/JSON, readable EXPLAIN, saved queries and SQLite tools
([plan](docs/plans/milestone-9.md)). An ER diagram was considered and left
out: drawing one in a terminal costs a lot for little; a Mermaid export is in
the backlog. macOS is the target for now; work is tested locally.

### 2026-11-10 — SSH tunnels through the system ssh

An **SSH tunnel** field on saved connections of adapters with a host and a
port (Postgres, MySQL, and plugins that declare both), and `--ssh` for a URL
on the command line. tablecli starts `ssh -N -L 127.0.0.1:<free port>:<host>:<port>`
and connects to the local end.

- **System `ssh`, not a library:** the user's `~/.ssh/config`, `ProxyJump`,
  keys, agent and hardware keys work as they do in the shell, and the binary
  stays small. The cost is that `ssh` must be installed (it is on macOS).
- **`BatchMode=yes`:** tablecli owns the terminal, so `ssh` may not prompt
  for passwords or unknown host keys; it fails with its own message instead.
  `ExitOnForwardFailure=yes` makes a failed forward an error, not a silent
  hang.
- **The tunnel lives with the connection:** the connection is wrapped so
  dropping it stops `ssh`; the form's Test button tunnels too.
- **The destination can't inject options:** it may not start with `-` or
  contain spaces, and comes after `--`.
- Verified against a local `sshd` and Postgres
  (`TABLECLI_TEST_SSH` + `TABLECLI_TEST_POSTGRES_URL` run the test).

### 2026-11-10 — Modeless keys preset

`key_preset = "modeless"` (or `--keys modeless`) gives GUI-editor keys for
people who don't want modes: the editor always types, `Esc` only dismisses,
and commands move to Ctrl and function keys (list in docs/usage.md).

- **A second keymap layer, not a second code path.** The preset is a table of
  action names and keys (`keymap::MODELESS`) loaded under the user's
  `[keys]`, so the user still wins and the `?` menu shows both. Lookup now
  prefers the focused pane's binding over a global one, which lets `Ctrl+J`
  insert a name in the catalog and run elsewhere.
- **Editing keys stay in the editor.** Undo/redo, select all, cut/copy/paste,
  cut line and word moves aren't app actions; the editor handles them in
  modeless mode. Copy and cut also reach the system clipboard; `Ctrl+V` reads
  it with `pbpaste` on a local macOS session, else pastes what the editor
  copied.
- **Ctrl+C cancels a running query before any binding**, so binding it to
  copy (the preset does) never loses the way to stop a query.
- New registry actions so the preset (and `[keys]`) can name them:
  `find_next`, `find_prev`, `save_file`, `open_file`, `copy_name`.
- Tests no longer write OSC 52 to the terminal running them (it set the
  developer's clipboard).

### 2026-11-10 — About: square logo, short licence, adapters copied not shown

- The logo is 8 rows (7 visible with the half-block edges) instead of 7, so
  it looks square: a terminal cell is about twice as tall as it is wide.
- The licence reads "MIT or Apache-2.0", the SPDX wording; "at your option"
  added length without meaning anything more.
- The adapters row is gone: the list grows with every plugin and would not
  fit. A new **Copy details** button (`c`) copies the version, platform and
  adapters for a bug report; `tablecli --adapters` still shows them in full.

### 2026-11-10 — Your own keys (milestone 8.6)

`[keys]` in settings.toml maps action names to one key or a list
(`format_sql = ["=", "alt+f"]`). *Names* come from the action registry
(`FormatSql` → `format_sql`), so every action in the `?` menu is bindable
and new ones are automatically; a test keeps the list in docs/usage.md
complete. *Additive:* user keys are checked first and built-in keys keep
working, so a typo can't lock anyone out. *Modes:* a plain character acts
only in NORMAL mode (typing text is never taken over); keys with
Ctrl/Alt/⌘ and F-keys work in every mode. Bindings follow the action's
pane. Mistakes are reported at startup and the rest applies. The `?` menu
shows user keys before the built-in ones.

### 2026-11-10 — Transactions (milestone 8.5)

`M` switches the active connection between auto-commit (default) and
manual commit; `:commit` and `:rollback` end the transaction, also as
status-bar buttons while one is open. *How:* in manual mode a run sends
`BEGIN` first when no transaction is open (not shown as a statement);
`COMMIT`/`ROLLBACK` run as ordinary statements, so they're in history.
Hand-typed `BEGIN`/`COMMIT`/`ROLLBACK` (not `ROLLBACK TO SAVEPOINT`) update
the indicator in either mode. A new `transactions` adapter capability (and
plugin protocol field, default false) marks adapters whose statements share
one session: SQLite, Postgres, MySQL, DuckDB; not DynamoDB (no
`BEGIN`) or ODBC (`BEGIN` means different things per driver). The mode
can't be switched off with a transaction open, the quit prompt names
connections with uncommitted changes, and reconnecting clears the state.
Not done: a prompt on disconnect (servers roll back on close anyway).

### 2026-11-10 — Catalog actions menu (milestone 8.4)

`m` or a right-click on a catalog entry opens a menu built from what the
entry is: open, preview, count rows, copy name (qualified and quoted),
insert name, show DDL (when the adapter provides it), refresh, and drop
for tables, views and materialized views. Each item has a letter, so the
menu is also a quick key sequence (`m c` counts). *Drop* asks for an
explicit `y`, names the object and connection, isn't offered on read-only
connections, and runs as ordinary SQL in the current tab, so it lands in
history and the catalog refreshes afterwards. The SQL comes from the
adapter's dialect (quoting, qualification), so no adapter changes were
needed; adapter-specific actions can be added the same way later.

### 2026-11-10 — SQL formatting (milestone 8.3)

`F` in the editor's NORMAL mode (or `:fmt`) formats the selected lines, or
the whole buffer: upper-case keywords, one clause per line, one item per
line in lists with several items, `AND`/`OR` indented under `WHERE`,
`HAVING` and `ON`, subqueries and CTEs indented. *Own formatter* in core
(`format_sql`, ~300 lines on the existing tokenizer) rather than a crate:
it can't alter string literals, quoted names or comments, because it only
rewrites whitespace and keyword case, and tests check that the tokens are
unchanged and that formatting twice changes nothing. Clause breaks apply
only at the top level and in subqueries, so `OVER (PARTITION BY … ORDER
BY …)`, `EXTRACT(… FROM …)` and `FOR UPDATE` stay on one line. *Key:* `F`
rather than vim's `=`, which already grows the editor pane.

### 2026-11-10 — Query timeout (milestone 8.2)

`--timeout SECONDS` or `query_timeout` in settings.toml (off by default).
*Per statement*, like Postgres's `statement_timeout`, so a long script of
quick statements isn't cut off. At the deadline tablecli cancels the way
`Esc` does (server-side cancel for Postgres and MySQL, interrupt for
SQLite); if the statement hasn't returned 5 s later, or the adapter can't
cancel, it stops waiting. The error says "cancelled after 30 s (query
timeout)" rather than the driver's cancel message, and the run stops
there. Client-side rather than a server setting, so it works the same for
every adapter.

### 2026-11-10 — Read-only mode (milestone 8.1)

`--read-only` (every connection of the run) and a **Read only** checkbox
on every saved connection (SQLite and DuckDB already had one; the key is
the same, `read_only`, now `tablecli_core::READ_ONLY_OPTION`). *Two layers,
because neither is enough alone:* the database's own mode (read-only file
for SQLite/DuckDB, `default_transaction_read_only` as a startup option for
Postgres, an init statement for MySQL) catches side effects tablecli can't
see, but a session can lift it with `BEGIN READ WRITE`; tablecli's check
(`read_only_violation` in core, on the tokenizer so strings and comments
don't count) allows only reads by first keyword, refuses data-changing
words anywhere (data-modifying `WITH`, `SELECT … INTO`, `FOR UPDATE`) and
mode changes, and covers adapters with no server-side mode. Conservative
on purpose: a column named like a write keyword is refused too. A script
with one write runs nothing, so nothing is half-applied. The option rides
in the connection values, so plugins receive it without a protocol change.

### 2026-11-10 — Milestone 8 plan

Roadmap items 6–10 become milestone 8 ([plan](docs/plans/milestone-8.md)):
read-only mode, query timeout, SQL formatting, catalog actions,
transactions, keymaps, the modeless keys preset and SSH tunnels. Keymaps
move after the features that add keys, so each key is defined once in the
registry rather than migrated twice. SSH tunnels go through the system
`ssh` (the user's config, keys and agent) instead of an SSH library.

### 2026-11-10 — About dialog

A click on "tablecli" in the top bar (or *About* in the `?` menu) opens a
dialog with the logo drawn in 15×7 cells (the SVG's colours, the same in both
themes; hidden when the terminal is too small), the version, a one-line
description, links to the source and to issues, the licence, the adapters
found and the platform. The last two are what a bug report needs. `s`/`i`
(or a click) open the links with the desktop's opener; over SSH, where that
would open a browser on the server, the link is copied instead (OSC 52).
No author name: the licence and repository say who maintains it.

### 2026-11-10 — Connections list: Connect, Edit

The list's buttons now say what they do: *Connect* (was Open) and *Edit*
for every row (recent entries said "Save…"; editing one still opens the form
titled "Save connection", since a recent entry becomes a saved connection
when saved). Kept on purpose: *Remove* for recent entries versus *Delete*
for saved ones (removing only takes the entry off the list, the file or
database is never touched, while deleting erases the saved connection and
its keychain secret) and *New* (with Connect taking ⏎, "Open" would be
ambiguous between a file and a new connection).

### 2026-11-10 — Open and save .sql files; edit in $EDITOR (milestone 7.6)

The `:` prompt now runs commands, vim-style: a line number, `:w [file]`,
`:w! file`, `:e file`; `⌘S`/`⌘O` prefill it. *Safety:* `:w` never
overwrites another existing file without `!`, and `:e` opens in a new tab so
an unsaved buffer is never replaced. `v` (NORMAL mode) edits the buffer in
`$VISUAL`/`$EDITOR`, as bash's vi mode does. *How:* the event stream is
dropped while the editor runs (otherwise it would steal keystrokes), the
terminal leaves and re-enters TUI mode, and the result comes back as one
undoable edit. The temp file ends with a newline, as editors expect.
Verified by driving the real binary in a pseudo-terminal. Milestone 7 is
complete.

### 2026-11-10 — Editor: find, go to line, toggle comment, indent (milestone 7.5)

`/` finds and `n`/`N` repeat (NORMAL mode), `:` goes to a line, `#` or
`Ctrl+/` toggles `-- ` comments on the current or selected lines, `Tab` and
`Shift+Tab` indent and dedent a selection. *Keys:* vim's, since the editor
is modal. `n` already means "new connection"; it repeats a search only
while one is active, and `Esc` ends the search. `Shift+Tab` dedents only
with a selection, so it keeps cycling panes otherwise. `Ctrl+/` is matched
as Ctrl+/, Ctrl+_ and Ctrl+7, which is how different terminals send it.
*No regex dependency:* a literal, ASCII case-insensitive search is a few
lines; the widget's search feature would link the regex engine.

### 2026-11-10 — Range selection and copy as TSV/CSV/Markdown/JSON (milestone 7.4)

Results can now select a block of cells: `Shift`+arrows, a mouse drag, or
`V` then motions (vim's visual mode); `A` selects all, `Esc` or a click
clears. `y` copies the block as tab-separated values, which spreadsheets
paste as cells; `Y` copies the selected rows; `C` chooses TSV, CSV,
Markdown or JSON with headers. *Why `V`/`A`/`C`:* `v` already opens the
cell viewer and `c` opens connections everywhere; the shifted letters were
free in the results pane. The formats reuse the export writer, so copy and
export quote and type values the same way.

### 2026-11-10 — Roadmap: cross-connection queries, result diff; DuckDB stays a plugin

Two roadmap items: querying across connections through the DuckDB plugin
(its Postgres/MySQL/SQLite attach), and comparing two result sets by key.
DuckDB stays a plugin rather than built in: it would take the main binary
from about 10 MB to about 60 MB for a database many sessions never use;
`--features duckdb` still builds a single binary.

### 2026-11-10 — Export results to CSV, TSV, JSON, JSONL (milestone 7.3)

`E` in the results pane exports the shown result set; the file extension
picks the format. *Full exports without the memory cap:* when the result
was truncated, a plain read is re-run with no limit and streamed to the file
one batch at a time. *Never runs a write twice:* re-running is decided by a
conservative keyword check (first keyword a read, no `insert`, `update`,
`delete`, `returning`, `into`… anywhere); otherwise only the loaded rows are
written and the status says why. *Never overwrites:* existing paths are
refused and the file is opened with `create_new`. Esc cancels an export and
removes its partial file. JSON keeps numbers, booleans, nulls and JSON
documents typed; CSV follows RFC 4180. No new dependency.

### 2026-11-10 — One result set per statement (milestone 7.2)

Running a script showed only the last statement's rows. Now every statement
that returns rows keeps its own result set, labelled above the grid
(`#1 · 2 rows  #3 · 1 row`), switched with `J`/`K` or a click. *Why
`J`/`K`:* `j`/`k` move the cursor and `[`/`]` switch editor tabs; shifted
j/k are free and close to the motion keys. *Memory:* each set keeps the row
limit and memory cap, and a tab keeps at most 20 sets (oldest dropped), so a
long script can't grow memory without bound. A statement that fails midway
drops its partial rows; earlier results stay and the error goes to the
status bar, where the grid can't hide it.

### 2026-11-10 — Coloured JSON in the cell viewer (milestone 7.1)

JSON in the cell viewer (typed `json` values, and text that pretty-prints as
an object or array) is now coloured: keys, strings, numbers, booleans,
`null` and punctuation each use a theme syntax style, so the light theme
works too. A ~90-line tokenizer in `ui/json.rs` instead of a highlighting
crate, which would add megabytes for one language; malformed input falls
back to plain text. Milestone 7 (feature parity, part 1) is planned in
`docs/plans/milestone-7.md`.

### 2026-11-10 — Roadmap: feature checklist, opt-in modeless keys, coloured JSON

The goal is feature parity with the most complete terminal SQL tools, and
beyond: as many features as possible, without giving up speed, size or
robustness. The plans now carry a prioritised list from a feature checklist
(result tab per statement, export, range selection, editor basics,
files/`$EDITOR`, keymaps, transactions, formatting, catalog actions,
production safety); the full checklist is `docs/research/feature-checklist.md`.
A modeless key preset (GUI-editor style) is planned, off by default: it
needs an editor without NORMAL mode and takes terminal editing keys that
the default keys leave alone; its key list and the conflicts are in
`docs/research/modeless-keymap.md`. Coloured JSON in the cell viewer is
planned on top of the existing pretty-printer, without a dependency.

### 2026-11-10 — README: shorter, with a logo; details move to docs/usage.md

The README had grown into a manual (every key, every path, every build
flag), so the first screen didn't say what tablecli is. It now has a logo,
a one-line pitch, links, the demo GIF, seven feature bullets, install and a
quick start. The key table, file locations, settings and build options
moved, unchanged, to `docs/usage.md`. The logo (`assets/logo.svg`) is a
results grid under a terminal prompt: no lettering, so it survives a rename.

### 2026-11-10 — ODBC stays out of releases; documented as a build feature

The ODBC plugin links unixODBC, which most machines don't have, and is
useful to fewer people than the built-in adapters. Release archives,
Homebrew and Nix therefore don't build it (dist uses the default features,
which don't include `odbc-plugin`). `docs/usage.md` now has an ODBC section:
how to build it, where to put it, and how to connect. Revisit if people ask
for it.

### 2026-11-10 — Ask for a password when the server wants one

Opening `postgres://user@host/db` (no password in the URL) against a server
that requires one failed with "password missing", with no way to type it:
the only fix was creating a saved connection. Now, when a connect fails with
an authentication error ("password missing", "password authentication
failed", "Access denied") and the adapter has a secret option and no
`password_command`, a prompt asks for the password and retries. A refused
password asks again and says so. The password is masked, kept in memory for
that session only (never written anywhere; saving the connection is what
stores it in the keychain), and the prompt's text type redacts itself in
`Debug`. Detection is by message text because drivers report auth failures
as plain connect errors; a false positive only shows a prompt that Esc
dismisses.

### 2026-11-10 — Connection form: wrap long errors

A failed Test or connect showed its error on one line, so a long driver
message ("error connecting to server: failed to lookup address information:
…") ran past the form's border and the end was unreadable. The message now
wraps at word boundaries to the form's width and the form grows to fit.

### 2026-11-10 — Nix: provide SQLite to the build

- **`flake.nix` adds `sqlite` and `pkg-config`.** The first CI run of the
  flake built everything, then failed at the final link with `cannot find
  -lsqlite3`: in the Nix build, libsqlite3-sys links SQLite dynamically
  instead of using the bundled copy, unlike every other build. Providing
  Nix's SQLite makes the link succeed either way, and Nix pins the version.

### 2026-11-09 — ODBC adapter and plugin (milestone 6.6)

- **`tablecli-odbc`** adapter crate on `odbc-api` (MIT), with no default
  features: its `prompt` feature pulls a GUI toolkit. It reaches any
  database with an ODBC driver, from a DSN or a connection string.
  - Values are read per column with typed getters: 64-bit integers, floats,
    exact decimals as text, booleans, dates, times, timestamps, binary. They
    don't all come back as text.
  - The catalog uses ODBC's `SQLTables`/`SQLColumns`: schemas → tables and
    views → columns with type names.
  - Rows affected for DML; row limit.
  - Not yet: cancel and DDL.
- **Passwords stay out of connection strings.** A `PWD=`/`PASSWORD=` in the
  string is refused with a pointer to the Password field. That field is a
  keychain secret, appended as `PWD={…}` (braced, `}` escaped) only when
  connecting. *Why:* the connection string is saved in `connections.toml`.
- **Shipped as the `tablecli-odbc` plugin** (feature `odbc-plugin`, not
  default). It links the ODBC driver manager (unixODBC on Linux and macOS),
  which tablecli itself must not require. It's not in release archives yet:
  a binary linked to Homebrew's unixODBC wouldn't start on machines without
  it, which needs a packaging decision.
- **Tests** against PostgreSQL through psqlODBC: typed values, DML counts,
  limit, catalog, errors, password refusal, and the plugin compared with
  the in-process adapter. They also ran end to end in the TUI, with a saved
  connection whose password comes from a `password_command`. CI installs
  unixODBC on every runner (the crate is a workspace member) and runs the
  ODBC tests in the Postgres job with `odbc-postgresql`.

### 2026-11-09 — Plugin `describe` (connection labels)

- **Protocol: optional `describe` request.** If `hello` says
  `"describe": true`, tablecli asks the plugin to name a connection
  (`{values}` → `"warehouse"`). The host asks once per set of values, waits
  at most 0.5 s, and caches the answer. Rust plugins served by
  `server::main` answer with the adapter's own `describe`, so labels match
  the in-process adapter. *Why:* the ODBC plugin showed whole connection
  strings as labels. Its logic (the DSN, else server/database) doesn't fit a
  `label` template, and the UI can't make a process round trip every frame.

### 2026-11-09 — Spend fewer CI minutes

- **The Nix workflow runs only when the flake changes** (or on demand), and
  on Linux only. It used to run on every `Cargo.toml`/`Cargo.lock` change, on
  macOS as well. *Why:* the repository is private, so Actions minutes are
  billed (macOS at 10×). A Nix build compiles everything, DuckDB included,
  from scratch.
- Release tags are cut only when needed (not for every test build), and
  commits are pushed in batches.

### 2026-11-09 — Plugins; DuckDB ships as one (milestone 6.1–6.5)

- **Plugin protocol v1** ([ADR 0009](docs/decisions/0009-plugins-as-processes.md),
  [docs/plugins.md](docs/plugins.md)). An adapter can be an executable
  `tablecli-<name>` that speaks JSON lines over stdin/stdout. The methods
  are `hello` (description and options), `parse_target`, `connect`,
  `execute` (streamed `columns`/`rows` events), `children`, `ddl` and
  `close`, plus `stop`/`cancel` notifications. Values are plain JSON where
  unambiguous and tagged otherwise. *Why:* DuckDB was about 80% of the
  binary, some drivers need native libraries, and third parties couldn't add
  adapters. Processes over dynamic libraries because there's no stable Rust
  ABI, `unsafe` is denied, and processes isolate crashes.
- **New crate `tablecli-plugin`:**
  - `host::PluginAdapter` implements `Adapter`, so the app can't tell a
    plugin from a built-in;
  - `server::main(&adapter)` serves any Rust adapter as a plugin;
  - `discover` finds `tablecli-*` executables in `$TABLECLI_PLUGIN_PATH`,
    `<config>/plugins` and next to the binary.

  Probing is parallel with a 5 s limit; failures are logged and listed by
  `--adapters`. Plugin stderr goes to the debug log. `close` waits for the
  process to exit, so file locks are released. Connection labels come from
  an optional `label` template, because the UI can't ask a process every
  frame.
- **Runtime registry**: built-ins first, then plugins, and a built-in wins
  on an id clash. Plugins load right after logging starts and before
  anything lists adapters. A guard catches listing too early: the first
  version froze the registry before plugins loaded, which the end-to-end
  test caught. `--adapters` shows each plugin's path and rejected
  candidates. `--version` lists only built-ins, to stay instant.
- **DuckDB is a plugin by default**: `tablecli-duckdb`, a second binary
  serving the unchanged DuckDB adapter (feature `duckdb-plugin`). The
  `duckdb` feature still builds it in-process. The release binary goes from
  59 MB to 10.5 MB, plus the 49 MB plugin; discovery adds about 10 ms.
  Release archives, the Homebrew formula, the shell/PowerShell installers
  and Nix install both binaries. Verified by unpacking a locally built
  release and running `tablecli --adapters` from it.
- **Tests**:
  - the DuckDB plugin compared with the in-process adapter on every value
    type, the catalog at every level, DDL and errors;
  - limits, memory cap, cancel, catalog during a running query;
  - a Python reference plugin (`examples/plugins/tablecli-csv`, CSV files
    queried with SQLite) through the same host;
  - broken plugins: junk output, early exit, invalid id, hang (gives up at
    the timeout), death mid-connection (requests fail with "connection
    closed" instead of hanging).
- Errors for files whose adapter is missing now point to the plugin.

### 2026-11-09 — DuckDB: no panic on untyped NULL columns

- **`select null` no longer crashes the DuckDB adapter.** duckdb-rs hits
  `unreachable!()` reading an untyped (`SQLNULL`) column, and with
  `panic = "abort"` that kills the whole app. Such columns are now filled
  with `NULL` without asking the driver. A new test runs every DuckDB type
  on its own and requires a value or an error, never a panic. *Why:* found
  by the plugin tests (milestone 6), which compare plugin results with the
  in-process adapter.

### 2026-11-09 — Demo GIF at the top of the README

- **The README opens with the VHS recording** (`docs/demo/demo.gif`) instead
  of an ASCII sketch of the layout. The GIF is committed rather than hosted
  with `vhs publish`. *Why:* user request. The repo is private for now, and
  a committed image needs no external host. It is re-recorded only on
  visible UI changes, to keep history small.

### 2026-11-09 — Fixes found while recording the demo

The VHS recording (milestone 5.5) surfaced these:

- **Autocomplete after `FROM`/`JOIN`/`INTO`/`UPDATE`/`TABLE` ranks tables and
  views first.** Columns of tables already in the statement used to win, so
  `from ord` + Tab inserted the column `ordered_at`.
- **The cell viewer pretty-prints JSON**, including JSON stored as text (as
  in SQLite). `ui::json::pretty` is a single re-indenting pass with no JSON
  library. Text that isn't a well-formed object or array is shown unchanged.
- **The `?` menu's key column fits its widest entry**, so
  `T, double-click tab` is no longer cut into the description.
- **The status message and hints share the bottom bar.** The message keeps
  up to about 55% of the width, and pane hints that don't fit are dropped,
  keeping Keys (?) and Quit (q). The message used to be overwritten
  (`Co…`).
- The selected row in the connections list shows `▸` in its own column, so
  a connected row no longer reads `●▸name`.

### 2026-11-09 — Demo recording, `--locked` (milestone 5.5)

- **`docs/demo/`**: a VHS tape (`demo.tape`, Catppuccin Mocha, 1200×720,
  about 40 s) that records the README GIF, plus `make-demo-db.sh`. That
  script builds a deterministic, fictional SQLite shop database (customers,
  products and orders with JSON columns, NULLs and dates). The tape uses
  throwaway config and state directories. The GIF is gitignored and will be
  published with `vhs publish` once the repo is public. *Why:* ratatui's
  release recipe (screenshot tips, don't store images in the repo). A
  scripted recording stays reproducible as the UI changes.
- README installs from source with `--locked`, so builds use the tested
  `Cargo.lock`.

### 2026-11-09 — Release builds: older glibc on arm64, build cache

- **arm64 Linux builds on `ubuntu-22.04-arm`** (was 24.04), so the binary
  needs glibc 2.35 like the x86_64 one, not 2.39. That covers Debian 12 and
  Ubuntu 22.04 on arm servers (e.g. Hetzner's Ampere machines). *Why:* the
  rc.1 arm64 binary required glibc 2.39.
- **`cache-builds = true`**: release jobs reuse compiled dependencies through
  `rust-cache`. *Why:* a release took 18–30 min per target. The cost is fat
  LTO with one codegen unit, plus compiling bundled DuckDB (C++) from
  scratch on 4-core runners. The cache removes the DuckDB part on later
  releases. LTO stays: releases are rare, and LTO buys speed and size.

### 2026-11-09 — Light theme, detected from the terminal (milestone 5.4)

- **`Theme::light()`** alongside `Theme::dark()`. Text keeps the terminal's
  16 colours where they read well. Backgrounds (bars, buttons, tabs, cursor
  row, selection, popups) and the colours that wash out on white (yellow,
  light red/cyan, gray) use fixed light-theme entries. A test checks
  contrast of at least 4.5:1 (WCAG AA) for every chrome text/background pair
  in both themes. *Why:* the chrome used fixed dark backgrounds, so on a
  light terminal the cursor row was dark gray under dark text.
- **Auto-detection** with `terminal-colorsaurus` (MIT/Apache-2.0; small: `libc`,
  `mio`). It asks the terminal for its background colour (OSC 11), returns as
  soon as the terminal answers or reports it can't, and times out after
  400 ms on silent terminals or slow SSH links (150 ms was too short through
  a pty relay). It falls back to `COLORFGBG`, then dark. *Why a crate:*
  reading the reply portably needs raw tty I/O with a timeout, which our
  `unsafe_code = deny` rules out writing by hand. The crate also handles
  terminal quirks.
- **`settings.toml`** (new, hand-edited, `tablecli_store::Settings`):
  `theme = "auto" | "dark" | "light"`. Unknown keys are errors (shown in the
  status bar, defaults apply), so typos don't go unnoticed. **`--theme`**
  overrides it for one run. The chosen theme and how it was picked are
  logged.

### 2026-11-09 — Crash reports, file logging, paths (milestone 5.1–5.3)

- **Crash reports.** The panic hook still restores the terminal first. It
  then calls `crash::report`:
  - Debug builds print the full backtrace.
  - Release builds print a short apology and save
    `<state dir>/crash-<time>.txt` (version, platform, adapters, message,
    location, backtrace) for attaching to an issue.

  This works like `human-panic`/`better-panic` in about 60 lines, without
  their dependencies (rule 8). Release backtraces are symbol-less because
  binaries are stripped; the panic location is still exact. A hidden
  `--crash` flag tests the path end to end. *Why:* ratatui's panic recipes.
  A crash should leave a usable shell and something to report.
- **Logging with `tracing`**, to `<state dir>/tablecli.log`, off unless
  `--log <filter>`, `TABLECLI_LOG` or `RUST_LOG` is set. A bare level
  (`debug`) applies to tablecli's crates, with drivers at `warn`.
  - It logs startup, the secret store in use, connections opened, failed and
    closed (adapter and label), statement timings and row counts, slow
    redraws (>50 ms) and panics.
  - It never logs secrets, connection options, SQL text or values. Database
    error messages are logged as-is.
  - `tracing-subscriber` comes without `env-filter`, so no regex engine; its
    `Targets` filter reads the same syntax.

  *Why:* ratatui's tracing recipe. A full-screen app can't print diagnostics,
  and testing on a remote server needs a way to see inside.
- **`tablecli --version`** shows the version, adapters and the config, state
  and log paths. `--paths` prints only the paths. *Why:* ratatui's
  config-directories recipe suggests showing them. The directories
  themselves stay as decided in ADR 0006.

### 2026-11-09 — Version 0.1.0-rc.1

- **Workspace version `0.1.0-rc.1`** for a test pre-release. *Why:* `dist`
  only releases a tag that matches the package version, so `v0.1.0-rc.1` on
  `0.1.0` was rejected. Pre-releases build every artifact but skip Homebrew
  publishing.
- **Release notes come from a short `## [version]` section**, with the
  decision log under its own heading. *Why:* without a version heading,
  `dist` used the whole log as release notes. The log contains an example URL
  with credentials, which GitHub's runner masks, and the masking discarded
  the build plan, so no binaries were built.

### 2026-11-09 — Nix flake (milestone 4.6)

- **`flake.nix`**: `nix run github:tgdn/tablecli` runs tablecli without
  installing it, and `nix profile install` installs it. `nix develop` gives
  the contributor toolchain. It is built with `rustPlatform.buildRustPackage`
  from `Cargo.lock`. CI (`nix.yml`) builds and runs the flake on Linux and
  macOS when it or the dependencies change. *Why:* user request. Nix builds
  are reproducible. Tests stay in the
  main CI rather than the Nix build, which would otherwise compile
  everything twice.

### 2026-11-09 — One label style; Disconnect

- **Every button and hint reads `Label (key)`**: `Edit (e)`, `Delete (d)`,
  `Close (Esc)`, top bar `Connections (c)` … `Keys (?)`, the hint bar
  (`Run (r)`, `Quit (q)`), the form's `Test (⌘T)` / `Save (⌘S)` /
  `Cancel (Esc)`, and the border help (`Field (↑↓) · List (⏎/Space)`).
  Buttons share one renderer (`ui::draw_button`). *Why:* user feedback.
  `e Save` didn't read as a button, and the styles differed from place to
  place.
- **Disconnect (`x`)**, in the connections list (shown when the row is
  connected) and as a catalog hint. A saved connection stays in the catalog,
  ready to reconnect. An unsaved file/URL is closed and removed from it.
  Removing a recent entry also closes it if open, and recent rows now show
  `●` when connected. *Why:* there was no visible way to close a connection.
  Deleting a recent entry left its session open in the catalog.
- On Linux and Windows the form's Test shortcut is `Alt+T` (⌘ rarely reaches
  terminals there); its label says so.
- The top bar shortens the connection indicator (memory first) instead of
  hiding it on narrow terminals, and clicking it opens the connections list.

### 2026-11-09 — Rendering tests with ratatui's TestBackend

- **`ui/tests.rs` draws the whole app into `TestBackend`** and drives it with
  real key and mouse events. It covers:
  - modes (INSERT/NORMAL badge and hints, `q` confirm, readline `Ctrl+W`);
  - top bar order at 80 and 120 columns;
  - tab `×`, `+` and middle-click;
  - the connections list (keys, end stops, highlight, filter, Save…/Remove
    labels, form and confirm stacking);
  - mouse hit areas (top bar, list rows, modal buttons, pane focus, clicks
    outside a modal).

  *Why:* layout and key changes could break these silently. Reintroducing the
  old list-cursor bug now fails two tests.

### 2026-11-09 — Modal fixes: stacked dialogs, buttons, list cursor

- **Dialogs stack.** Edit/New from the connections list opens the form *above*
  the list, and Delete opens a confirmation above it. Closing either returns
  to the list. The list stays visible but dimmed underneath (`App::overlay_stack`).
  *Why:* user feedback. `e` used to replace the list, so it looked like nothing
  happened.
- **The connections list stops at its ends.** Pressing `↓` on the last row
  used to keep counting invisibly, so `↑` needed as many presses to come back.
  The selected row now uses a strong highlight (`theme.list_selected`), and so
  do the `?` menu and history.
- **`d` deletes in the connections list** (`D` still works), and recent files
  can be acted on: `e` saves one as a connection (it then leaves the recent
  list), and `d` removes it from the list (`StateDb::forget_recent`). Neither
  touches the file. A click selects a row; double-click opens it.
- **Modals have clickable buttons**, e.g. `⏎ Open`, `e Edit`, `d Delete`,
  `n New`, `/ Filter`, `Esc Close` (`Action::OverlayKey`). The confirm dialog
  has `y Delete` / `Esc Cancel`. Clicks outside a modal no longer reach the
  panes behind it.
- **Cell viewer:** `c` copies (`y` still works, as in vim), it has Copy/Close
  buttons, and scrolling stops at the end with a "lines 31–50 of 50"
  indicator. The ratatui feature `unstable-rendered-line-info` provides the
  wrapped line count.
- While a modal is open, the hint bar shows only "Esc close" instead of the
  hints for the pane behind it.

### 2026-11-09 — Release pipeline (milestone 4.1–4.2)

- **Releases are built by [`dist`](https://opensource.axo.dev/cargo-dist/)**
  (`dist-workspace.toml` → `.github/workflows/release.yml`): pushing a `v*`
  tag builds macOS (arm64, x86_64), Linux (x86_64, arm64) and Windows
  binaries on native runners, with checksums, a shell and a PowerShell
  installer and a Homebrew formula for `tgdn/homebrew-tap`. Release notes
  come from this file. *Why:* standard Rust release tooling. It generates
  CI, installers and the formula from one config, so there's no hand-written
  release YAML. Linux x86_64 builds on Ubuntu 22.04 so the binary runs on
  glibc 2.35+. glibc rather than musl because bundled DuckDB (C++) doesn't
  build well against musl. See [milestone 4](docs/plans/milestone-4.md).
- `[profile.dist]` inherits `release`; `homepage` added to the package metadata.

### 2026-11-09 — Close tabs with a click

- **Each tab has a `×` button; middle-click a tab also closes it** (as in
  browsers). Tabs holding text still ask before closing. `W`/`⌘W` keep
  working. *Why:* user feedback — closing a tab wasn't discoverable.

### 2026-11-09 — Memory: measured and capped (milestone 3.11)

- **The top bar shows the process' resident memory** (`75 MB · ● conn`),
  sampled at most once a second with the small cross-platform `memory-stats`
  crate.
- **Per-result memory cap, default 256 MiB (`--max-result-mb`, 0 = off).**
  `RowSink` estimates each row's size (`Value::heap_size`) and stops the
  adapter once the budget would be exceeded; the result keeps what arrived
  and its title says `(memory cap)`. *Why:* tools that load whole results can be
  OOM-killed on large ones; the row limit alone doesn't protect
  against wide rows or huge cells, and `--limit 0` removes it.
- **Measured:** an unlimited 10-million-row SQLite query with ~500-byte rows
  (≈5 GB if materialised) stopped at 118,987 rows under a 64 MiB cap, with the
  whole process at 75 MB RSS. A core test checks the cap stops early.

### 2026-11-09 — Secrets on headless Linux, and `password_command` (milestone 3.10)

- **Linux fallback chain: Secret Service → kernel keyring → memory.** The
  Secret Service (GNOME Keyring/KWallet) needs a session D-Bus and a keyring
  daemon, which an Ubuntu VPS over SSH usually lacks. Each store is *probed*
  (reading a missing item must say "not found"), and if it doesn't work we use
  the **kernel keyring** via `linux-keyutils-keyring-store`: always available,
  no daemon, survives logouts (persistent keyring) but **is cleared on
  reboot** — the UI says so. Asked by the user.
- **`password_command` on saved connections** (all platforms): a command
  whose first output line is the password, run at connect time
  (`pass show db/prod`, `op read op://vault/db/password`,
  `vault kv get -field=password secret/db`, `aws secretsmanager …`). Nothing is
  stored; errors show the command's stderr, never its output. It's an extra,
  optional row in the connection form, saved in `connections.toml` (the
  command is not secret; its output is). *Why:* the durable, auditable answer
  for servers and teams that already use a password manager. Verified against
  Postgres with password authentication.

### 2026-11-09 — Autocomplete knows tables and columns up front (milestone 3.9)

- **Schemas and their tables are prefetched in the background after
  connecting**, without expanding the tree (non-system databases/schemas, at
  most 64 loads per connection), so `from prod…` completes `products` right
  away. Requested by the user.
- **Columns of the tables in the statement are loaded on demand and
  suggested unqualified, ranked first** (`select na from products where na`
  → `name`).
- **Aliases resolve:** `from products p … p.pr` completes `products`'
  columns (`p AS x` too).

### 2026-11-09 — Connection form dropdowns and mouse (milestone 3.8)

- **Choice fields are dropdowns:** the database type and every select option
  (SSL mode, TLS…) show as `[ value ▾ ]`; `Enter`, `Space` or a click opens a
  list, `↑↓`/click choose, `Esc` closes the list without closing the form.
  `← →` still cycle without opening it. Flags toggle on click/Space.
  Requested by the user.
- **Full mouse support in the form:** click a field to focus it, click
  outside to cancel, and **Test / Save / Cancel are clickable buttons**
  (also `⌘T`, `Ctrl+S`/`⌘S`, `Esc`). The form records where it drew rows,
  buttons and list items to map clicks.

### 2026-11-09 — Resizable panes (milestone 3.7)

- **Drag the editor's left border to resize the catalog, and the editor's
  bottom border to split editor/results**; the
  catalog's own right border keeps its scrollbar. **Keys (NORMAL):** `<` `>`
  catalog width, `+` `-` editor height. Sizes are clamped (catalog 16–120
  columns, editor 15–85 %, centre column ≥ 30 columns). Requested by the user.
- **Remembered in `state.db`** (schema v4: a `settings` key/value table) and
  restored at startup. ratatui has no built-in resizing; the app tracks the
  drag itself from mouse down/drag/up events.

### 2026-11-09 — Scrollbars (milestone 3.6)

- **Thin scrollbars on the pane borders** — results (rows on the right,
  columns along the bottom), catalog and editor — drawn only when content
  overflows, with ratatui's `Scrollbar` (no arrow caps, so no space is lost).
  Clicking the track jumps there. *Why:* position in a 5000-row result was otherwise
  invisible (user request).

### 2026-11-09 — Mouse in the results grid (milestone 3.5)

- **Click a cell to select it, click a header to select its column,
  double-click a cell to open the cell viewer.** The grid remembers where it
  drew each column so clicks map back to cells. Requested by the user.
- **Wheel scrolls rows; Shift+wheel (or a horizontal wheel/trackpad swipe)
  scrolls columns.** The wheel also scrolls the catalog.

### 2026-11-09 — One Connections button (milestone 3.4)

- **The top bar's `+ New` button is gone;** new connections are created from
  the Connections modal (its "+ New connection" button or `n`), and `n` still
  opens the form directly from anywhere in NORMAL mode. *Why:* two buttons
  for one concept was redundant (user feedback).

### 2026-11-09 — Readable badges and tabs (milestone 3.3)

- **Mode badge, tabs, top bar, buttons and popup use fixed 256-colour palette
  entries** chosen for WCAG contrast (badges 8.6:1 and 12.1:1, active tab
  13.2:1, inactive tabs 6.3:1, buttons 8.3:1). *Why:* named ANSI colours
  change with the terminal theme, so "white on blue" could become light grey
  on mid-blue; entries 16–255 are identical everywhere (user feedback:
  INSERT/NORMAL and tab names were hard to read). Text colours inside panes
  still follow the terminal palette.

### 2026-11-09 — Tree navigation is just arrows (milestone 3.2)

- **The catalog moves with `↑↓←→`, and their vim equivalents `j k h l`** —
  `←` collapses (or goes to the parent), `→` expands, like a file tree. Hints
  and help now present `h`/`l` as the vim spelling of `←`/`→` rather than
  extra shortcuts; the redundant `Space` toggle is gone. *Why:* user feedback
  that a separate "collapse key" felt like one shortcut too many.

### 2026-11-09 — Terminal editing keys are left alone (milestone 3.1)

- **Removed app shortcuts on `Ctrl+W` (close tab), `Ctrl+T` (new tab),
  `Ctrl+B` (catalog), `Ctrl+J`/`Ctrl+R` (run).** *Why:* they are readline
  editing keys people use everywhere, especially over SSH (user feedback).
  The ⌘ versions stay (⌘ is never a terminal editing key), NORMAL mode has
  letters (`t`, `W`, `B`, `r`), and running uses `⌘↵`, `Ctrl+↵` (kitty
  protocol) or `Alt+↵`.
- **`Ctrl+U` deletes to the line start in the editor** (the widget used it for
  undo); undo is `Ctrl+Z`/`⌘Z`, redo `Ctrl+⇧Z`/`⌘⇧Z`. The rest of the
  readline set (`Ctrl+W`/`K`/`A`/`E`/`B`/`F`/`D`/`H`) already worked.
- **All single-line inputs** (form fields, filters, tab rename) share one
  readline-style editor: `Ctrl+W` deletes a word, `Ctrl+U` clears,
  `Ctrl+H`/Backspace delete a character.
- The form's "test connection" moved from `Ctrl+T` to `⌘T` (`Ctrl+S` stays:
  raw mode disables XON/XOFF flow control, so it is free).
- `F`-keys still work as aliases.

### 2026-11-09 — Milestone 3 planned

- **`docs/plans/milestone-3.md`** splits the latest feedback into 11 tasks:
  stop hijacking terminal editing keys (`Ctrl+W`…), simpler tree navigation,
  contrast, a single Connections button, clickable result cells, scrollbars,
  resizable persisted panes, form dropdowns with mouse support, autocomplete
  without expanding the catalog, secrets on headless Linux (kernel keyring,
  `password_command`), and memory measurement/caps.

### 2026-11-09 — MySQL adapter verified against MySQL 8.4 and MariaDB 11 (milestone 2.15)

- **CI runs the MySQL integration tests against MySQL 8.4 and MariaDB 11.8;**
  all adapter behaviour (types, DML, limits, catalog, DDL, `KILL QUERY`
  cancellation) works on both.
- **MariaDB differences, documented rather than papered over:** column types
  keep display widths (`int(11)`), and MariaDB's `JSON` is an alias for
  `LONGTEXT`, so JSON values arrive as text (MySQL reports a real JSON type).
  The tests accept either form.

### 2026-11-09 — DynamoDB adapter (milestone 2.14)

- **`tablecli-dynamodb` on the official AWS SDK, with PartiQL** as the query
  language (`SELECT * FROM "users" WHERE pk = 'a'`, plus INSERT/UPDATE/DELETE),
  paginated through `ExecuteStatement` and stopped at the row limit. Requested
  by the user.
- **AWS SDK without its default TLS:** we pass an `aws-smithy-http-client`
  built with rustls + `ring`. *Why:* the default aws-lc-rs provider needs
  cmake/NASM to build, and every other adapter already uses ring.
- **Credentials and region follow the standard AWS chain** (env, profiles,
  SSO, process credentials, instance metadata); options allow a profile, a
  region, a custom endpoint (DynamoDB Local) and static keys (secret in the
  keychain). `tablecli dynamodb://eu-west-1?profile=dev` or `dynamodb:`. The
  connection is checked with `ListTables` so bad credentials fail at connect.
- **Columns for schemaless items:** key attributes first (from a cached
  `DescribeTable` of the `FROM` table), then the other attributes of the first
  page alphabetically. *Why:* item maps are unordered, so first-seen order
  would be random. Attributes that first appear on later pages are not shown
  in the grid (known limitation).
- **Values:** `N` stays an exact `Decimal`, `M` becomes JSON, sets and lists
  become lists, `B` bytes.
- **Catalog:** tables → key attributes (`S partition key`, `N sort key`) and
  an "Indexes" folder (global/local, with keys); DDL shows a table summary
  (status, item count, size, keys, billing, indexes). Preview is
  `SELECT * FROM "table"` (PartiQL has no `LIMIT`) or `"table"."index"`.
- **Cooperative cancellation:** DynamoDB can't cancel server-side; the
  statement stops while awaiting or between pages.
- **Enabled by default.** Integration tests run against DynamoDB Local
  (`TABLECLI_TEST_DYNAMODB_ENDPOINT`), locally and in a new CI job.

### 2026-11-09 — Continuous integration

- **GitHub Actions on Ubuntu, macOS and Windows:** fmt (Ubuntu), clippy and
  tests with warnings as errors, plus a slim build without DuckDB. *Why:* the
  only reliable way to verify the Windows/Linux secret stores and the
  portability goal.
- **Database integration jobs:** Postgres 17, MySQL 8.4 and MariaDB 11 as
  service containers, feeding `TABLECLI_TEST_*_URL` (this also covers
  milestone 2.15, verifying the MySQL adapter against live servers).

### 2026-11-09 — Windows and Linux secret stores (milestone 2.12, 2.13)

- **`KeychainStore` became `OsKeyringStore`**, one implementation over
  `keyring-core`'s common API with a per-OS backend: macOS login Keychain,
  **Windows Credential Manager** (`windows-native-keyring-store`, without its
  regex search feature), **Linux Secret Service** — GNOME Keyring, KWallet —
  via `zbus-secret-service-keyring-store` with `rt-async-io-crypto-rust`.
  *Why zbus + rust crypto:* pure Rust, no libdbus or OpenSSL to install, so
  the binary stays portable. Requested by the user.
- Falls back to the in-memory store when the OS store can't be opened (e.g. a
  headless Linux machine without a Secret Service); the UI already says so.
- Dependencies are target-gated; macOS behaviour is unchanged (real Keychain
  test still passes). Windows/Linux are verified by CI (next entry) rather
  than locally: cross-checking from macOS fails on bundled SQLite's C build.

### 2026-11-09 — Editor autocomplete (milestone 2.11)

- **A suggestion popup appears while typing in INSERT mode** — after two
  identifier characters, or right after `name.` — and closes inside strings,
  comments and quoted identifiers. `Tab`/`Enter` accept, `↑↓` (or
  `Ctrl+P`/`Ctrl+N`) move, `Esc` closes it (a second `Esc` leaves INSERT).
- **Sources:** SQL keywords and type names (now exported by core from the
  tokenizer's lists) and catalog names already loaded. Tables/views rank
  first, then columns, schemas, keywords; non-plain names are inserted
  quoted; keywords follow the case you type (`sel` → `select`, `SEL` →
  `SELECT`).
- **`table.` completes that table's columns** (`schema.` its relations); if
  they aren't loaded yet the catalog loads them in the background and the
  popup refreshes when they arrive. *Why lazy:* loading every column of a big
  database up front would be slow and wasteful.
- The popup is drawn above all panes (found while testing: the results pane
  was painting over its lower rows).

### 2026-11-09 — Tabs survive restarts (milestone 2.10)

- **`state.db` schema v3: `tabs`** (connection key, position, name, SQL,
  cursor, active), keyed like recent connections (`profile:<id>`, or the
  ad-hoc target's non-secret options). Requested by the user: reopening a
  connection brings back its tabs and their queries.
- **Restore on connect, once per run:** saved tabs are added (a pristine empty
  placeholder tab is replaced) and the previously active one is selected. With
  nothing saved, unbound tabs adopt the connection.
- **A tab belongs to the connection it is first typed into** (or last ran
  against).
- **Saving:** a 2 s tick writes only connections whose tabs changed (compared
  with the last written snapshot), plus a final save on quit. Closing a tab
  removes it from the saved set; deleting a saved connection forgets its tabs.
- Unsaved ad-hoc targets (files/URLs) get persisted tabs too.

### 2026-11-09 — Rename tabs (milestone 2.9)

- **`T` or double-clicking a tab opens a rename box** (`Enter` saves, `Esc`
  cancels, `Ctrl/⌘+U` clears). *Why `T`:* `R` already means "run all" in the
  editor's NORMAL mode. Requested by the user.

### 2026-11-09 — Open a table in a new tab (milestone 2.8)

- **Double-click a table or view in the catalog — or `Enter`/`o` on it —
  opens a new tab named after it**, pre-filled with its preview query, runs
  it and focuses the results. Requested by the user.
- **`Enter` on a relation now opens it** (expanding moved to `l`/`→`/`Space`);
  `Enter` still toggles databases, schemas and folders. *Why:* opening the
  data is the common intent.
- **Clicks select catalog rows**; double-click (two clicks on the same row
  within 400 ms) toggles non-relation nodes. crossterm reports no
  double-clicks, so the app tracks the last click itself.

### 2026-11-09 — Tabs (milestone 2.7)

- **Each tab owns an editor, its results and its running query.** A clickable
  tab bar sits above the editor (`1:Query 1  2:users  +`, `⏳` on tabs still
  running). `t`/`⌘T`/`Ctrl+T` new tab (starts typing), `W`/`⌘W`/`Ctrl+W` close
  (asks when the tab holds text), `[` `]` previous/next, `⌘1`…`⌘9` jump.
  Requested by the user.
- **Queries keep streaming into their own tab** while another is shown:
  messages carry the tab id plus a globally unique run id; stale runs and
  closed tabs are ignored, and closing a running tab cancels its query.
- **A tab binds to the connection it last ran against**; switching to it
  re-selects that connection in the catalog and status bar.
- **Close is `W`, not `w`:** `w` stays the editor's vim "next word" motion in
  NORMAL mode (pane keys win over global ones).
- There is always at least one tab; closing the last one opens a fresh tab.

### 2026-11-09 — Connections modal and recent connections (milestone 2.5, 2.6)

- **Starting without a target opens a connections modal**:
  saved connections (most recently opened first, `●` when connected) and
  recent unsaved files/URLs, each with "opened 2h ago". `Enter`/click opens,
  `n` new (also a clickable button), `e` edit, `D` delete (confirm), `/`
  filter, `Esc` closes. Also opened with `c` or the top bar's `Connections`.
  Requested by the user.
- **`state.db` schema v2: `recent_connections`.** Saved connections are keyed
  by profile id; ad-hoc targets by adapter + their non-secret option values
  (so two `app.db` files in different folders don't collide). Secrets are
  never stored there. Deleting a saved connection forgets its row.
- Opening a recent target reuses an already-open session for the same
  target instead of creating a duplicate.

### 2026-11-09 — Top bar, hint bar and actionable keys menu (milestone 2.3, 2.4)

- **Named-action registry (`actions.rs`):** one table of actions with their
  scope, displayed keys and labels; buttons, hints and the `?` menu render from
  it and run through `App::perform`. *Why:* one place to keep labels and keys
  consistent, and the basis for configurable keymaps later.
- **Top bar** with clickable buttons and underlined shortcut letters —
  `Connections` (c), `+ New` (n), `History` (H), `▶ Run` (r), `? Keys` — and
  the active connection on the right. *Why:* the user asked for visible
  buttons for connections, history and running, so every action is discoverable.
- **Hint bar** at the bottom: mode badge, status, and the focused pane's keys,
  each hint clickable.
- **Pane titles are numbered** (`[1] Catalog`, `[2] Editor`, `[3] Results`)
  to match the `1` `2` `3` focus keys.
- **`?` opens an actionable keys menu** (replaces the static help): the focused
  pane's actions, then global ones; type to filter, `↑↓`, `Enter` or a click
  runs the action, `Esc` closes.
- `c` focuses the catalog until the connections modal lands (2.5).

### 2026-11-09 — ⌘ works like Ctrl (milestone 2.2)

- **Every Ctrl shortcut also accepts ⌘ (Super):** `⌘↵` runs, `⌘S`/`⌘T` in
  the connection form, etc. Terminals that speak the kitty keyboard protocol
  (kitty, WezTerm, Ghostty, iTerm2 with CSI u) report ⌘ as Super; verified by
  sending `CSI 13;9u`. Some terminals keep shortcuts like ⌘Q/⌘C/⌘V for
  themselves; the Ctrl versions always work. Requested by the user.
- **macOS editing in the editor:** `⌘A` select all, `⌘Z`/`⌘⇧Z` undo/redo,
  `⌘X`/`⌘C`/`⌘V` on the editor's own clipboard, `⌘←/→` line start/end,
  `⌘↑/↓` top/bottom, `⌘⌫` delete to line start. *Why:* passing ⌘ through
  as Ctrl would give emacs semantics (`Ctrl+A` = line start), which is not
  what Mac users mean by `⌘A`.
- Hints show `⌘⏎` on macOS and `^⏎` elsewhere.

### 2026-11-09 — Modal keys, no F-keys required (milestone 2.1)

- **NORMAL / INSERT modes** like vim. INSERT: the editor gets
  text. `Esc` → NORMAL, where single keys are commands everywhere. Focusing
  the editor (`2`, Tab, click) starts in INSERT, like a text box.
- **NORMAL keys:** `1` `2` `3` focus catalog/editor/results, `Tab`/`⇧Tab`
  cycle, `?` help, `q` quit, `H` history, `n` new connection, `Esc` cancels
  a running query. In the editor: `r` run, `R` run all, `i`/`a`/`o` type,
  `hjkl w b 0 $ g G` move, `u` undo.
- **Pane keys take precedence over global ones**, so the
  catalog's `h` (collapse) and the results' `h` (left) keep working; history
  is therefore `H`.
- **`q` asks before quitting**; `q` again, `Enter` or `y` confirms. `Ctrl+Q`
  still quits at once. *Why:* the user asked for a confirmed `q`.
- **F-keys remain as aliases** but are no longer advertised first. *Why:*
  they need Fn on Mac laptops (user feedback).
- **Mode badge** (`NORMAL` blue / `INSERT` green) leads the hint bar; hints
  change with mode and pane.

### 2026-11-09 — Milestone 2 planned

- **New task list in `docs/plans/milestone-2.md`:** modal keys
  without F-keys, ⌘ support, clickable top bar and hint bar, actionable `?`
  menu, a connections modal at startup, recent connections,
  tabs (open tables by double-click, rename, persisted per connection in
  `state.db`), autocomplete, Windows/Linux secret stores, DynamoDB, MySQL
  verification. *Why:* user feedback — F-keys need Fn on Mac laptops, actions
  should be discoverable and clickable, and work should survive restarts.

### 2026-11-09 — State moves to SQLite (`state.db`)

- **Query history now lives in `state.db` (SQLite, WAL) in the state dir;
  `history.toml` is gone.** Configuration — `connections.toml` — stays in
  TOML. *Why:* safe concurrent writes from several tablecli processes,
  indexed search/listing, and one versioned home for upcoming state (recent
  connections, catalog cache, editor buffers). Decided with the user.
  → [ADR 0008](docs/decisions/0008-state-in-sqlite.md)
- **No migration from `history.toml`** — it was never released.
- History rows now also record the profile id and adapter; the F8 overlay
  queries the database when the filter changes instead of filtering in
  memory every frame.

### 2026-11-09 — Release binary sizes (plan 09)

- **Measured on macOS arm64** with the release profile (fat LTO, one codegen
  unit, `panic = "abort"`, stripped):

  | Features | Size |
  |---|---|
  | `sqlite` | 2.9 MB |
  | `sqlite,postgres,mysql` | 5.8 MB |
  | default (`sqlite,postgres,duckdb,mysql`) | 52.5 MB |

  *Why it matters:* DuckDB (C++ engine + Arrow) is ~47 MB of the default
  binary. It stays a default feature because querying Parquet/CSV from the
  terminal is a headline use case; the README documents the slim build.

### 2026-11-09 — Query history (plan 09)

- **Every executed statement is appended to `history.toml`** in the state dir
  (`TABLECLI_STATE_DIR` → `XDG_STATE_HOME/tablecli` →
  `~/.local/state/tablecli`; `%LOCALAPPDATA%` on Windows) with time,
  connection, SQL, success and duration. *Why TOML appends instead of SQLite
  or one file per query:* appending a `[[query]]` block
  keeps the file valid without rewriting it, needs no extra dependency (the
  SQLite adapter is optional), and stays human-readable. Compacted to the
  newest 1000 entries once it exceeds 2000. A broken history file is ignored,
  never fatal.
- **F8 opens the history overlay:** newest first with ✓/✗, age and
  connection; type to filter; Enter *inserts* the query at the cursor rather
  than replacing the buffer (which may hold unsaved work).

### 2026-11-09 — Explain targets that need a missing adapter

- **`tablecli x.duckdb` on a build without DuckDB now says which adapter is
  missing and how to get it**, instead of "don't know how to open". A small
  table of every known adapter's schemes/extensions is always compiled in.
  *Why:* reported by the user after running a slim size-measurement build.

### 2026-11-09 — Saved connections in the UI (plan 08, part 2)

- **Every saved profile is a collapsed catalog root; expanding it connects.**
  *Why:* one tree for everything, and no connection (or keychain read) happens
  until the user asks. Several connections can be open at once; the selected
  one receives queries.
- **Sessions have stable ids** (deleted ones are tombstoned) so in-flight
  background messages can never land on the wrong connection.
- **Connection form generated from the adapter's `OptionSpec`s** (`n` new,
  `e` edit, `S` save an ad-hoc URL/file connection): adapter choice, name,
  then one row per option — text, ← → for choices, space for flags, masked
  secrets. `Ctrl+T` tests the connection, `Ctrl+S` saves. Validation reuses
  `ConnectConfig::new`, so the form and the CLI enforce the same rules.
- **Editing never reads the keychain up front:** secret fields show "saved in
  keychain — type to replace"; empty means keep. *Why:* reading could trigger
  an OS prompt just for opening a form.
- **Secrets are read/written on `spawn_blocking`**, never on the UI task
  (keychain calls can block on a permission prompt). Without an OS keychain
  the status bar says the password is kept for this session only.
- **Delete (`D`) asks for confirmation** and removes the profile and its
  keychain items; `x` disconnects. *Why:* deleting a saved connection and its
  password is not undoable.
- **If `connections.toml` fails to load, saving is disabled** (with the reason
  in the status bar) instead of overwriting the user's file.
- **`tablecli <name>` opens a saved connection**; URLs and paths still work.
  Profiles referring to an adapter missing from the build are reported, not
  dropped.
- Verified end to end against Postgres with the real macOS Keychain: create →
  test → save (file is `0600`, no password inside) → reopen by name → query
  → delete (keychain item gone).

### 2026-11-09 — SQL syntax highlighting in the editor

- **`tablecli_core::tokenize`** classifies every byte (keywords, types,
  functions, identifiers, quoted identifiers, strings incl. dollar-quoted,
  numbers incl. hex/exponents, comments, parameters `$1 ? :name @name`,
  operators, punctuation), reusing the splitter's dialect rules (MySQL `"`
  strings and `#` comments, SQLite `[ident]`, Postgres `$tag$`). Never fails;
  unterminated constructs run to the end. Requested by the user.
- **Highlighting is an overlay:** `ratatui-textarea` renders as usual, then we
  patch only the foreground/modifiers of the visible cells using its scroll
  offset and line-number width. *Why:* the widget has no per-token styling;
  replacing it would mean re-implementing editing, undo, selection and
  scrolling. Patching foreground only keeps the cursor and selection
  backgrounds intact. Wide characters and tabs are accounted for.
- **Colours in `Theme::syntax`** (ANSI palette: bold magenta keywords, cyan
  types, blue functions, green strings, yellow numbers, dim italic comments),
  ready for configurable themes.

### 2026-11-09 — Fix: stray `1u62;22c` printed in the shell after quitting

- **Keyboard-enhancement support is queried once at startup and remembered.**
  *Why:* `restore()` queried the terminal again on exit; its replies
  (`ESC[?1u`, `ESC[?62;22c`) arrived after raw mode was off and were echoed
  into the user's shell. Reported by the user.

### 2026-11-09 — Dev builds without dependency debug info

- **`[profile.dev.package."*"] debug = false`.** *Why:* the bundled DuckDB
  C++ build with debug info grew `target/` to 35 GB and filled the disk; our
  own crates keep full debug info. Clean dev build: ~1.5 min, `target/` 2.5 GB.

### 2026-11-09 — Store: saved profiles and the macOS Keychain (plan 08, part 1)

- **New `tablecli-store` crate** (UI-free) for `connections.toml` and secrets.
- **Config dir resolved by hand** per ADR 0006 (`TABLECLI_CONFIG_DIR` →
  absolute `XDG_CONFIG_HOME` → `~/.config/tablecli`; `%APPDATA%` on Windows).
  Relative `XDG_CONFIG_HOME` is ignored, as the XDG spec requires.
- **`connections.toml`:** `version = 1`, `[[connection]]` tables with `id`,
  `name`, `adapter`, `[connection.options]`; a header comment says secrets are
  not stored there. Files from a newer format version are refused rather than
  silently rewritten. Names are unique (case-insensitive).
- **Atomic, private writes:** temp file in the same directory created with
  `0600`, `sync_all`, then `rename`. *Why:* a crash or full disk never leaves a
  truncated file, and other local users can't read hostnames/usernames.
- **Profile ids are 128-bit random hex from `RandomState`'s OS-seeded keys.**
  *Why:* no `uuid`/`rand` dependency for one id per saved connection.
- **`SecretStore` trait with `KeychainStore` (macOS login keychain via
  `keyring-core` + `apple-native-keyring-store` `keychain`) and `MemoryStore`
  (session-only fallback).** Items: service `tablecli`, account
  `<profile id>/<option key>`. Keychain dependencies are target-gated to macOS.
  Verified locally against the real Keychain (ignored test, run with
  `--ignored`).

### 2026-11-09 — MySQL / MariaDB adapter (plan 07)

- **`mysql_async` with `default-rustls-ring`** (rustls + ring, webpki roots,
  pure-Rust compression). *Why:* same TLS stack as Postgres, no OpenSSL or
  C toolchain beyond what we already need.
- **TLS modes mirror the Postgres ones** (`disable`, `prefer` default,
  `require`, `verify-full`); `prefer` tries TLS without verification and
  falls back to plain text, like libpq. URL `ssl-mode=REQUIRED` etc. are
  understood.
- **Two connections per session:** one dedicated to user statements (so
  `USE`, `SET`, transactions and temp tables persist, as in the `mysql`
  client) and a lazily opened side connection for catalog queries. *Why:*
  `mysql_async::Conn` needs `&mut`; sharing one behind a mutex would freeze
  catalog browsing during long queries. A broken side connection is dropped
  and reopened on next use.
- **Cancellation with `KILL QUERY <id>` from a fresh connection;**
  `ER_QUERY_INTERRUPTED` (1317) maps to `Cancelled`, the session survives.
- **Text protocol for user statements, typed by column metadata** (ints incl.
  unsigned 64-bit, floats, decimals, dates/times/datetimes as returned,
  JSON, binary charset 63 → bytes). *Why:* the text protocol returns values
  formatted exactly like the `mysql` client and works for every statement
  type; the binary protocol needs prepare round trips and per-type decoding.
- **Catalog via `information_schema`** (databases with system ones last →
  tables/views + "Routines" → columns with pk/not null + "Indexes"), DDL via
  `SHOW CREATE TABLE/VIEW/PROCEDURE/FUNCTION`.
- **Same row-limit caveat as Postgres:** after the limit, remaining rows are
  drained and discarded.
- **Not yet verified against a live server** in this environment (no MySQL
  available locally); unit tests cover URL parsing and value conversion, and
  integration tests run when `TABLECLI_TEST_MYSQL_URL` is set.

### 2026-11-09 — DuckDB adapter (plan 06)

- **`duckdb` crate pinned to `=1.20000.1` with `bundled`, `parquet` and
  `json`.** *Why:* DuckDB compiled in (no system library); Parquet/JSON are
  why people reach for DuckDB in a terminal (`select * from 'x.parquet'`).
  Cost: the bundled C++ build adds ~2.5 min to a clean build and pulls in
  Arrow; it stays a default feature but `--no-default-features` removes it.
- **Streaming execution through public APIs:** `Statement::stream_arrow`
  starts DuckDB's streaming execution; we drop the Arrow iterator and read
  through `raw_query`, which steps that streaming result chunk by chunk with
  the crate's typed value conversion. *Why:* `Statement::query` materialises
  the entire result first — fatal for `SELECT * FROM 'huge.parquet'`. A test
  pulls 100 rows from a 10-billion-row `range()` in well under 5 s. Relies on
  crate internals' behaviour, hence the exact version pin.
- **DML detection by result shape:** INSERT/UPDATE/DELETE without RETURNING
  return a single BIGINT column named `Count`; we report it as rows affected.
  *Why:* duckdb-rs keeps the statement type private. Edge case: a query whose
  only column is a BIGINT aliased exactly `Count` is shown as an affected-row
  count. Statements with zero result columns (DDL) use `raw_execute`.
- **Column types from DuckDB logical type ids** (not Arrow types), so
  `timestamptz`, `uuid`, `enum`, `hugeint` are labelled and converted
  correctly.
- **Values via duckdb's owned `Value`**: hugeint/uhugeint fall back to
  `Decimal` text when outside 64 bits; lists/arrays → `List`; structs and maps
  rendered as `{a: 1}` / `{k=1}`; unions unwrap; unknown future variants
  (the enum is `#[non_exhaustive]`) render via `Debug` instead of failing.
- **Catalog:** databases (`duckdb_databases()`, attached files included) →
  schemas → tables/views → columns with pk / not null from
  `duckdb_constraints()`. DDL from `duckdb_tables().sql` / `duckdb_views().sql`.
- **Default path `:memory:`**, so `tablecli duckdb:` opens a scratch engine for
  querying files. Read-only option for sharing a file between processes.
- **Cancellation via `InterruptHandle`.**

### 2026-11-09 — Core: shared date/time formatting

- **`tablecli_core::temporal`** (`format_date`, `format_time`,
  `format_timestamp`, `format_interval`) moved out of the Postgres decoder.
  *Why:* DuckDB (and later MySQL) need identical psql-style output from
  different epochs/units; one tested implementation keeps adapters consistent.

### 2026-11-09 — PostgreSQL adapter (plan 05)

- **`tokio-postgres` + `tokio-postgres-rustls`, rustls with the `ring`
  provider and platform roots (`rustls-native-certs`).** *Why:* pure-Rust TLS
  keeps the binary portable (no OpenSSL); `ring` avoids aws-lc-rs' cmake/NASM
  build requirements.
- **`sslmode` follows libpq:** `disable`, `prefer` (default) and `require`
  encrypt *without* verifying the certificate; `verify-full` verifies chain and
  host. *Why:* matches what Postgres users expect from connection strings;
  `require` against self-signed servers is the common case. The no-verify path
  still checks handshake signatures.
- **Prepare, then stream with the extended protocol, decoding binary values
  ourselves** (ints, floats, numeric, money, text types, bytea, json/jsonb,
  uuid, date/time/timetz/timestamp/timestamptz with ±infinity and BC dates,
  interval in psql style, inet/cidr, arrays incl. multi-dimensional, enums,
  domains). Unknown types fall back to UTF-8 text, then bytes. *Why:* the
  simple query protocol gives text but no column types; enabling
  chrono/rust_decimal features would add dependencies for display-only needs.
  Dates use Hinnant's `civil_from_days`. `timestamptz` is shown in UTC (`+00`).
- **Known limitation: stopping at the row limit still lets the server send
  the remaining rows,** which the driver discards. *Why:* bounded portals need
  a transaction, and wrapping statements in one could commit a transaction the
  user opened; cancelling could roll back side effects of volatile functions.
  Correctness first; server-side cursors are in the backlog.
- **Errors show the server's severity, message, DETAIL and HINT** (not
  tokio-postgres' generic "db error"); connection errors include the source
  chain (e.g. "Connection refused"). `query_canceled` maps to `Cancelled`.
- **Rows affected reported only when > 0** (DDL command tags report 0, which
  would otherwise show "0 rows affected" for `CREATE TABLE`), consistent with
  SQLite.
- **Catalog:** schemas (system ones last, tagged) → tables (partitions hidden
  under their parent), views, materialized views, foreign tables, then
  "Functions" / "Sequences" folders → columns (`format_type`, pk, not null) and
  "Indexes". Functions are named `name(argtypes)` so overloads are distinct and
  resolvable with `to_regprocedure`. All names are bound parameters.
- **DDL:** tables reconstructed from the catalog (columns with defaults,
  constraints, standalone indexes; Postgres 18 not-null constraints skipped as
  they're already on columns), views/materialized views via `pg_get_viewdef`,
  functions via `pg_get_functiondef`, indexes, sequences.
- **Cancellation via `CancelToken`** over the same TLS settings.
- **Array column types display as `text[]`** instead of the internal `_text`.
- **Integration tests** run against a real server when
  `TABLECLI_TEST_POSTGRES_URL` is set, each in its own schema; skipped
  otherwise. Verified against PostgreSQL 18.
- **Enabled by default** in the binary (`postgres` feature).

### 2026-11-09 — Catalog: names take priority over details

- **Node names get the width they need; the right-hand detail (type, kind
  label) gets the rest and is elided with `…`, or dropped below 3 columns.**
  *Why:* with Postgres types like `timestamp with time zone not null` the old
  half-and-half split cut column names, which matter more.

### 2026-11-09 — Core: server URL parser

- **`ServerUrl::parse`** for `scheme://user:pass@host:port/db?k=v`, with
  percent-decoding, IPv6 brackets and "last `@` wins" for unencoded passwords.
  *Why:* every server adapter needs it; the `url` crate would add IDNA tables
  for features we don't use. Error messages never echo the password (tested).

### 2026-11-09 — Data catalog (plan 04)

- **Catalog tree as a pure state machine** that returns `LoadRequest`s; the app
  runs them as background tasks and feeds results back. *Why:* the tree logic
  is unit-testable without a runtime or database, and the UI never blocks on
  catalog I/O.
- **Session roots.** Each open connection is a root node (multiple connections
  are already modelled for plan 08). Selecting a node makes its session the
  one queries run against.
- **Expanded paths are remembered by `(session, ObjectPath)`**, so refreshes —
  manual (`r`) or automatic after any statement without a result set (DDL/DML)
  — reopen what the user had open. *Why:* losing your place in the tree on every `CREATE TABLE` is painful.
- **Keys:** `j/k` move, `l`/`→` expand (or enter), `h`/`←` collapse (or go to
  parent), `Enter`/`Space` toggle, `p` preview rows, `i` insert the name at the
  editor cursor (qualified + quoted for relations, quoted only when needed for
  others), `s` show DDL, `r` refresh.
- **DDL opens in the read-only viewer overlay (copyable), not in the editor.**
  *Why:* replacing or appending to the user's buffer is destructive and
  surprising; `s` (show) instead of the planned `d` avoids muscle-memory
  collisions with "delete" in other tools.
- **Preview runs `SELECT * … LIMIT min(limit, 1000)` directly** without
  touching the editor buffer.
- **Load errors stay on the node** (✗ marker, message in the status bar when
  selected) instead of a modal.

### 2026-11-09 — TUI shell (plan 03)

- **Binary crate `tablecli`** with the adapter registry behind Cargo features
  (`sqlite` for now). URL schemes are matched before file sniffing so a URL is
  never mistaken for a path.
- **Small multi-threaded Tokio runtime (2 workers)**; the UI loop `select!`s
  over terminal events, task messages and a 100 ms tick that only runs while
  something is busy. Bursts of row batches are coalesced into one redraw.
  `shutdown_background` on exit so a hung driver thread can't block quitting.
- **Elm-style `App`:** key/mouse events and task `Msg`s are the only inputs;
  rendering only reads state. Query runs carry an id so late messages from a
  cancelled run are ignored.
- **Terminal hygiene:** draw to stderr, panic hook restores the terminal,
  ignore key-release events (Windows), bracketed paste, mouse capture (click to
  focus, wheel scrolls results).
- **Keyboard enhancement (CSI u) when the terminal supports it**, so
  Ctrl+Enter works in kitty/WezTerm/Ghostty/iTerm2. Because Terminal.app and
  others can't distinguish it, running is also bound to Alt+Enter, Ctrl+J,
  Ctrl+R and F5. *Why:* a Ctrl+Enter-only binding fails on many terminals.
- **Focus keys:** F2/F3/F4 and Alt+1/2/3 jump to a pane, Shift+Tab cycles from
  anywhere, Tab cycles outside the editor (inside, it indents). Ctrl+B toggles
  the catalog. *Why:* F-keys need Fn on Mac laptops and Alt needs "Option as
  Meta", so every action has a second binding. Keymaps become configurable
  later.
- **Editor on `ratatui-textarea` 0.9** (the maintained fork that supports
  ratatui 0.30). Runs the selection's statements, else the statement under the
  cursor; F6 runs the whole buffer. Statements run sequentially and stop at the
  first error.
- **Virtualised results grid drawn straight into the buffer** instead of
  ratatui's `Table`. *Why:* `Table` needs every row as a widget each frame and
  has no horizontal scrolling. Two header lines (name, compact type), widths
  from header + first 1000 rows capped at 40 and grown for rows on screen,
  numbers right-aligned, NULL dimmed/italic, control characters shown as `↵`,
  `…` elision, wide-char aware.
- **Errors and DML outcomes are shown inline in the results pane**, not in a
  modal. *Why:* a modal steals focus and has to be dismissed every time.
- **Copy via OSC 52** (cell `y`, row `Y` as TSV) with a 20-line base64
  encoder. *Why:* works over SSH and avoids a clipboard crate with X11/Wayland
  dependencies.
- **Styles live in a `Theme` struct using ANSI colours.** *Why:* follows the
  user's terminal palette and is the hook for configurable themes later.
- **Default row limit 10,000 (`--limit`, 0 = unlimited).** *Why:* 10k keeps memory small and the `+` marker
  tells the user there is more.

### 2026-11-09 — Fix: cursor right after `;` runs that statement

- **`statement_at` now treats the position just past a `;` as part of the
  statement it terminates.** *Why:* found while driving the TUI — with the
  cursor at the end of `select 1;` the next statement ran instead, which is
  never what you mean.

### 2026-11-09 — SQLite adapter (plan 02)

- **`tablecli-sqlite` on `rusqlite` with `bundled`** (no default features, plus
  `column_decltype`). *Why:* SQLite compiled into the binary — no system
  library, same version everywhere; default features (statement cache, wasm
  shim) are unused.
- **Implemented as a `BlockingConnection`**, opened with `SQLITE_OPEN_NO_MUTEX`
  because only its worker thread touches it; 5 s busy timeout so another
  process holding a lock doesn't fail queries instantly.
- **Missing files are not created unless "Create if missing" is set.** *Why:*
  SQLite's default silently creates an empty database on a typo'd path, which
  then looks like "all my tables are gone".
- **Target detection:** `sqlite:`/`sqlite3:` URLs, known extensions, or the
  16-byte `SQLite format 3` header for extension-less files.
- **Declared column types refine dynamic values:** `BOOL*` integers 0/1 →
  `Bool`, `DATE` → `Date`, `DATETIME`/`TIMESTAMP` → `Timestamp`, `JSON` → `Json`.
  *Why:* SQLite stores these as integers/text; the declaration carries intent.
- **Rows affected via `total_changes()` difference**, reported only when > 0.
  *Why:* `changes()` keeps the last DML count across DDL statements, which would
  report bogus numbers for `CREATE TABLE`.
- **Catalog:** databases (`pragma_database_list`) → tables/views (internal
  `sqlite_%` hidden) → columns (`pragma_table_xinfo`, includes generated
  columns) + an "Indexes" folder. Table-valued pragmas are used so names are
  bound as parameters, never interpolated.
- **Cancellation through `InterruptHandle`**; `SQLITE_INTERRUPT` maps to
  `Error::Cancelled` and the connection stays usable (tested).
- **`docs/adapters.md`:** step-by-step guide for writing an adapter, based on
  this crate.

### 2026-11-09 — Core: adapter traits and the blocking bridge

- **`Adapter` (static metadata + `connect`) and `Connection` (`execute`,
  `children`, optional `ddl`, `canceller`, `close`) via `async-trait`.**
  *Why:* the registry needs `dyn Adapter`; native async-fn-in-trait is not
  dyn-compatible yet. One box per call is negligible next to I/O.
- **Connections are `Arc<dyn Connection>` with `&self` methods.** *Why:* the UI
  runs a query and loads catalog nodes concurrently from different tasks.
- **Small `Capabilities` struct** (`cancel`, `ddl`) instead of a long
  flag list. *Why:* start minimal; optional trait methods with defaults cover
  the rest, flags are added when the UI needs them.
- **`Adapter::preview_sql` and `describe` have dialect-based defaults.** *Why:*
  most adapters get "preview rows" and a status-bar label for free.
- **`spawn_blocking_connection` opens the connection *on* its worker thread.**
  *Why:* the driver connection never crosses threads, so it need not be `Send`
  (proved by a test using `Rc`). The thread exits when the last handle drops.
- **`Canceller::from_fn`** wraps a synchronous interrupt (SQLite/DuckDB);
  async cancellation (Postgres cancel token) implements `Cancel` directly.

### 2026-11-09 — Core: connection options and the streaming row sink

- **`OptionSpec` as `const` data** with a builder (`.required()`, `.default()`,
  `.help()`). *Why:* adapters declare options in a `static` slice with no
  allocation; one declaration feeds forms, validation and secret routing.
- **Secrets travel separately** from plain option values in `ConnectConfig` and
  are wrapped in `secrecy::SecretString`. Passing a secret inside the plain map
  is an error. *Why:* makes it structurally hard to write a password to the
  profile file or a log; `Debug` output never shows it (tested).
- **`RowSink::finish` is the only way to build an `ExecSummary`.** *Why:* the
  type system guarantees every adapter flushes its last batch.
- **Separate `RowSink` (async) and `BlockingRowSink` types.** *Why:* calling
  Tokio's `blocking_send` from async code panics; distinct types make that
  mistake impossible instead of a runtime crash.
- **Columns are sent lazily with the first flush**, and the `limit`-th row
  triggers an immediate flush. *Why:* `set_columns` stays synchronous, and the
  consumer sees every row even if the adapter stops right at the limit.
- **Batches of 512 rows over a channel of 8 batches.** *Why:* amortises channel
  overhead while bounding in-flight memory (~4k rows) and giving back-pressure.

### 2026-11-09 — Core: values, catalog paths, dialects

- **Cargo workspace** (resolver 3, edition 2024, MSRV 1.88) with shared lints:
  `unsafe_code = "deny"`, clippy `all` + `unwrap_used`, `unreachable_pub`.
  *Why:* type and memory safety are goals; let-chains need edition 2024/1.88.
- **Release profile:** fat LTO, one codegen unit, `panic = "abort"`, stripped.
  *Why:* smallest and fastest binary; we restore the terminal in a panic hook
  rather than relying on unwinding.
- **`Value` is 24 bytes:** text-like payloads use `Box<str>`/`Box<[T]>` instead
  of `String`/`Vec`, and rows are `Box<[Value]>`. *Why:* a third less memory per
  cell than the naive layout, which adds up on 100k-row results. A test pins the
  size.
- **`ObjectPath` = list of `(kind, name)` segments.** *Why:* stable addresses for
  lazy catalog nodes that adapters can pattern-match, and that work for
  non-relational stores (`Collection`) too.
- **Hand-written statement splitter** instead of `sqlparser` or tree-sitter.
  *Why:* we only need terminator detection, not parsing; a ~200-line byte lexer
  is dependency-free, fast and handles dialect quirks (Postgres `$tag$` bodies,
  `E''` strings and nested comments; MySQL backticks, `#` comments and backslash
  escapes; SQLite `[ident]`). Unterminated constructs run to the end of input
  rather than erroring, so half-typed SQL still runs.
- **Cursor → statement rule:** the statement whose
  terminator is at or after the cursor, else the last one.

### 2026-11-09 — Project start

- **Studied existing terminal database tools** before writing code.
  *Why:* the goal is to combine the best ideas in the field.
- **Rust + ratatui + crossterm.** *Why:* one fast, portable, self-contained
  binary with strong typing. → [ADR 0001](docs/decisions/0001-rust-ratatui-crossterm.md)
- **Cargo workspace with one crate per adapter and a compile-time registry
  behind Cargo features.** *Why:* adding an adapter stays local to one crate,
  slim builds are possible, and there is no fragile dynamic plugin ABI.
  → [ADR 0002](docs/decisions/0002-workspace-and-adapter-registry.md)
- **Tokio + streaming `RowSink`; blocking drivers on dedicated threads.**
  *Why:* first rows paint immediately, memory is bounded, sync and async
  drivers share one contract. → [ADR 0003](docs/decisions/0003-async-streaming-execution.md)
- **Typed `Value` enum without chrono/decimal crates.** *Why:* type-aware
  display without heavy dependencies. → [ADR 0004](docs/decisions/0004-value-representation.md)
- **Secrets only in the OS keychain, keyed by a stable profile id.** *Why:* no
  plaintext passwords; renames don't touch the keychain.
  → [ADR 0005](docs/decisions/0005-secrets-in-os-keychain.md)
- **TOML profiles in `~/.config/tablecli` (XDG), also on macOS.** *Why:* where
  terminal users expect config, easy to hand-edit and version.
  → [ADR 0006](docs/decisions/0006-config-location-and-format.md)
- **Dual MIT / Apache-2.0 license.** *Why:* the project will be public; Rust
  convention. → [ADR 0007](docs/decisions/0007-licensing.md)
- **Milestone plans** in `docs/plans/` (foundation → SQLite → TUI → catalog →
  Postgres → DuckDB → MySQL → saved connections → polish). *Why:* build a
  usable vertical slice with one adapter before widening.
- **`CLAUDE.md` with `AGENTS.md` symlinked to it.** *Why:* one source of truth for
  every coding agent and human contributor.
- **Stable Rust toolchain pinned via `rust-toolchain.toml`** (developed on 1.99).
  *Why:* reproducible builds with rustfmt/clippy available.
