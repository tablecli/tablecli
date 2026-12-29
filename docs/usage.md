# Using tablecli

## Command line

```sh
tablecli                                   # opens the connections picker
tablecli app.db                            # SQLite file
tablecli analytics.duckdb                  # DuckDB file
tablecli duckdb:                           # in-memory DuckDB (query files)
tablecli sales.csv                         # a CSV, TSV, Parquet or JSON(L) file, through DuckDB
tablecli 'logs/*.parquet'                  # a glob: every file as one view
tablecli ~/data                            # a folder: its data files in the catalog (Files, through DuckDB)
tablecli s3://bucket/sales                 # an S3 bucket or prefix, the same way (?region=…&profile=…&endpoint=…)
tablecli postgres://me@localhost/app       # Postgres URL; asks for the password
tablecli 'postgres://me@db.example.com/app?sslmode=require&channel_binding=require'  # options: quoted
tablecli mysql://root@127.0.0.1:3306/shop  # MySQL / MariaDB URL
tablecli clickhouse://me@ch.local:8123/logs  # ClickHouse over HTTP (8443 or ?secure=true for TLS)
tablecli sqlserver://sa@db.local:1433/shop   # SQL Server (also mssql://); TLS on, see below
tablecli dynamodb://eu-west-1?profile=dev  # DynamoDB (standard AWS credentials)
tablecli "mongodb://me@localhost/shop?authSource=admin"  # MongoDB, reads only (see MongoDB below)
tablecli "odbc:DSN=warehouse"              # any ODBC data source (with the ODBC plugin, see below)
tablecli "local pg"                        # a saved connection, by name
tablecli --limit 500 app.db                # cap rows per result (default 10000; 0 = none)
tablecli --max-result-mb 64 app.db         # cap memory per result (default 256 MiB)
tablecli --read-only postgres://me@prod/app # refuse anything that writes (see below)
tablecli --timeout 30 app.db               # cancel statements running longer than 30 s
tablecli --adapters                        # list adapters: built in and plugins
tablecli --connections                     # list saved connections (--format csv, tsv, json, jsonl)
tablecli --demo                            # a small demo shop database to try things on
tablecli app.db -e "select * from users"   # no TUI: run SQL, print results (below)
```

Put a URL that contains `?` or `&` in single quotes: unquoted, the shell
takes `&` as "run in the background" and `?` as a file-name pattern, and
tablecli is handed a URL with its options cut off.

### Scripts (no TUI)

`-e "SQL"` runs statements and prints their results instead of opening the
TUI; `-f file.sql` reads them from a file, `-e -` or `-f -` from stdin.
SQL piped in runs the same way without either: whenever standard input
isn't a terminal, tablecli runs what it holds and never opens the TUI
(with nothing there, it runs nothing and ends). The target works as
usual, so `tablecli "prod" -e …` takes the saved connection's password
from the keychain or its `password_command`.

```sh
tablecli app.db -e "select * from users"                 # a table on a terminal
tablecli app.db -e "select * from users" > users.csv     # CSV when piped
tablecli "local pg" -f report.sql --format jsonl | jq .  # any of table, csv, tsv, json, jsonl
echo "select count(*) from orders" | tablecli app.db      # piped in: no -e needed
tablecli app.db < migrate.sql                             # or redirected
```

- Every result set is printed, in order: separated by a blank line (JSON
  Lines just continues; JSON prints one array per result set). Row counts of
  writes go to stderr.
- What the server says while a statement runs (Postgres notices and the
  lines of `VACUUM VERBOSE`; for MySQL and MariaDB, how many warnings a
  statement had) goes to stderr,
  one message per line with its severity first (`NOTICE: …`), so stdout
  stays the result.
- CSV, TSV, JSON and JSON Lines stream with no row limit unless `--limit`
  is given; the table format keeps the first 10000 rows (it needs them all to
  size its columns) and says so on stderr when it stops.
- Statements are split on `;`, except inside strings, comments and the
  `BEGIN … END` body of a `CREATE TRIGGER`, `PROCEDURE`, `FUNCTION` or
  `EVENT` (and Postgres `BEGIN ATOMIC`), which runs as one statement, as in
  the editor. MySQL `DELIMITER` lines are not understood.
- `--read-only`, `--timeout` and `--ssh` apply, and so does a saved
  connection's **Read only** setting. The first error stops the run: the
  message goes to stderr and the exit code is 1.
- `SIGTERM`, `SIGHUP` or `SIGINT` (`Ctrl+C`) cancels the running statement
  on the server, closes SSH tunnels, and the exit code is 128 plus the
  signal's number (143 for `SIGTERM`, 130 for `Ctrl+C`), as a shell
  expects. A run that can't get that far, because it waits to write to a
  pipe nobody reads, is ended six seconds after the signal with the same
  exit code. (Unix; on Windows `Ctrl+C` ends the process as before.)
- `--password-stdin` reads the password from the first line of stdin (for
  CI: `echo "$DB_PASSWORD" | tablecli postgres://app@db/app --password-stdin -f q.sql`).

### A schema diff in a script

`--diff` compares two schemas as [`:diff`](#comparing-two-schemas) does,
without the TUI: the script that turns the left side into the right one
goes to stdout, a summary of what differs to stderr, and the exit code
says whether they differ. Each side is one argument, spelled as in
`:diff` (a space is part of a name here, the shell having split the
arguments; quote it for the shell):

```sh
tablecli app.db --diff main staging:main          # main here against main on the saved connection staging
tablecli "local pg" --diff staging:public > migrate.sql   # one side: the left is the target's only schema
tablecli app.db --diff ./schema/ > migrate.sql            # what turns app.db into what the SQL files say
```

- **Exit codes:** 0 when the sides are alike, 3 when they differ, 1 on an
  error (as everywhere else; also when a table could not be read on a
  side, the comparison being incomplete), 2 for a mistyped command line.
- **Read-only:** every connection is opened read-only, whatever it says,
  and `--read-only` is accepted; nothing runs the script.
- A side on another connection names a saved connection (or a trusted
  project's). `--password-stdin` gives the target's password; another
  connection's comes from the keychain or its `password_command`.
- A DuckDB file's script names no database (`"main"."users"`, not
  `"app"."main"."users"`): it runs on another copy of the file, whatever
  its name.
- With nothing to do, stdout is the script's comment lines saying so.
  Between two kinds of database, or for one with no scripts, stdout is
  empty and stderr says why; the exit code still says they differ.

### Listing saved connections

`tablecli --connections` prints the saved connections, in the order of
`connections.toml`, and ends, for shell completion, pickers and terminal
multiplexers. It prints each one's name, adapter and environment (`dev`,
`staging`, `prod`, or empty), nothing else of its settings, and never asks
the keychain. Aligned columns by default; `--format` gives `csv` or `tsv`
with a header line, `json` (one array) or `jsonl` (one object per line):

```sh
$ tablecli --connections --format json
[
{"name":"local pg","adapter":"postgres","environment":"dev"},
{"name":"prod orders","adapter":"mysql","environment":"prod"},
{"name":"app","adapter":"sqlite","environment":null}
]
$ tablecli "$(tablecli --connections --format tsv | tail -n +2 | cut -f1 | fzf)"
```

A `connections.toml` that doesn't parse is an error (exit code 1, the
reason on stderr); none at all is an empty list. A project's connections
(`.tablecli/connections.toml`) are not listed.

### Environment variables in settings

Any connection setting, saved or in a URL, can take `${env:NAME}` (or
`${NAME}`): `${env:DB_HOST}` as the host, `${env:PGPASSWORD}` as the
password. It is read when connecting; a variable that isn't set is an
error. `$${` writes a literal `${`. Quote URLs in the shell so it doesn't
expand them first: `tablecli 'postgres://app:${env:PW}@db/app'`.

### Read-only mode

`--read-only` makes every connection of the run read-only; the **Read only**
checkbox does it for one saved connection. The top bar then says
"read-only". Two layers protect the data:

- **The database**, where it has a mode for it: SQLite and DuckDB open the
  file read-only; Postgres sets `default_transaction_read_only`; MySQL runs
  `SET SESSION TRANSACTION READ ONLY`; ClickHouse sends `readonly=2`;
  SQL Server asks for `ApplicationIntent=ReadOnly`, which only an
  availability group acts on (it routes to a readable secondary).
- **tablecli**, before sending anything: a statement runs only if its
  first word is a read (`SELECT`, `WITH`, `SHOW`, `EXPLAIN`, `VALUES`, …),
  whatever follows it (`EXEC('…')` and `COPY (SELECT …) TO PROGRAM` are
  refused), and no writing word appears later. A script with one write
  runs nothing. This also blocks `BEGIN READ WRITE`, `SET TRANSACTION READ
  WRITE` and the MySQL variables `tx_read_only`, `transaction_read_only`,
  `read_only` and `super_read_only`, which would otherwise lift the
  server's mode; functions that lift it or act where a read-only
  transaction doesn't reach (below); and MySQL executable comments
  (`/*! … */`, `/*M! … */`), in every dialect. On SQL Server and ODBC, where T-SQL runs
  a statement that follows another without `;` (`SELECT 1 DBCC …`), the
  T-SQL statements that write or act on the server are refused wherever
  they start: `DBCC`, `KILL`, `SHUTDOWN`, `BACKUP`, `RESTORE`, `DENY`,
  `RECONFIGURE`, `DISABLE` / `ENABLE TRIGGER`, `SETUSER`, `WRITETEXT`,
  `UPDATETEXT` and the Service Broker statements (`RECEIVE`, `SEND ON
  CONVERSATION`, …), and so is `EXEC('…')` / `EXECUTE (@sql)`, which runs
  a string as a batch, and `OPENQUERY`, `OPENROWSET` and `OPENDATASOURCE`,
  which run a query on another server. A column named like one of them
  must be written in brackets (`[backup]`) or with its table
  (`t.backup`), as T-SQL already asks for its reserved words.

The functions refused by name, because a `SELECT` that calls one changes
something even in a read-only transaction. For PostgreSQL they follow its
documentation, section by section; functions that only report
(`current_setting`, `currval`, `lo_get`, `pg_logical_slot_peek_changes`)
are not refused:

| What it touches | Functions |
|---|---|
| Settings | `set_config` |
| Other sessions, the server's configuration and log | `pg_terminate_backend`, `pg_cancel_backend`, `pg_reload_conf`, `pg_rotate_logfile`, `pg_log_backend_memory_contexts`, `pg_notify` |
| Backup, recovery and replication | `pg_backup_start`, `pg_backup_stop`, `pg_create_restore_point`, `pg_switch_wal`, `pg_promote`, `pg_wal_replay_pause`, `pg_wal_replay_resume`, `pg_export_snapshot`, `pg_log_standby_snapshot`, the functions that create, copy, advance, consume or drop a replication slot or origin, `pg_logical_emit_message` |
| Locks other sessions wait for | the advisory lock functions (`pg_advisory_lock`, `pg_try_advisory_lock`, …); MySQL's `get_lock` |
| Statistics and indexes | `pg_stat_reset` and its variants, `pg_clear_…_stats` and `pg_restore_…_stats`, `pg_import_system_collations`, `brin_summarize_new_values`, `brin_summarize_range`, `brin_desummarize_range`, `gin_clean_pending_list` |
| Sequences | `nextval`, `setval` |
| Large objects and the server's files | `lo_creat`, `lo_create`, `lo_import`, `lo_export`, `lo_from_bytea`, `lo_put`, `lo_truncate`, `lo_unlink`, `lowrite`; adminpack's `pg_file_write`, `pg_file_sync`, `pg_file_rename`, `pg_file_unlink` |
| Other servers | `dblink`, `dblink_connect`, `dblink_connect_u`, `dblink_exec`, `dblink_open`, `dblink_send_query`; T-SQL's `OPENQUERY`, `OPENROWSET`, `OPENDATASOURCE` |
| Code loaded into SQLite | `load_extension` |

A function defined in the database, or one from another extension, can't
be known here: for those the server's own read-only mode is the
protection, where it has one.

Which layer holds where:

| Connection | Enforced by the server | Relies on tablecli's check alone |
|---|---|---|
| SQLite and DuckDB files | yes, the file is opened read-only | |
| PostgreSQL, MySQL / MariaDB, ClickHouse | yes, the session is read-only | |
| SQL Server | only in an availability group (routed to a readable secondary) | a standalone server |
| Folders and S3 (DuckDB in memory), ODBC, DynamoDB, other plugins | | yes |
| MongoDB | | yes, and the adapter refuses every write in this version anyway |

Where only tablecli's check applies, a function or procedure defined in
the database that writes can't be recognised from the SQL that calls it
(`SELECT archive_old_rows()`). For full guarantees, also connect as a
database user that can only read.

### Encryption

Each database keeps its own client's default:

| Database | Default | Encrypted and verified |
|---|---|---|
| PostgreSQL | `sslmode=prefer`: TLS if the server offers it, certificate not checked, else plain text | `sslmode=verify-full` |
| MySQL / MariaDB | `tls=prefer`: the same; plain text only when the server has no TLS or the TLS handshake fails, never after a refused password | `tls=verify-full` |
| ClickHouse | plain HTTP | **TLS (HTTPS)** (`secure=true`, port 8443); HTTPS always checks the certificate |
| SQL Server | encrypted, certificate checked | the default; **Trust server certificate** skips the check |

That suits a database on your machine, in a container or behind a tunnel,
which rarely has a certificate. For one on another machine, after
connecting tablecli says once, in the status line, when the connection
**is not encrypted** or **is encrypted but the certificate wasn't checked**,
and names the setting that fixes it. With `prefer` it reports what the
server actually chose. No warning for `localhost`, loopback addresses,
socket paths, or a connection through an SSH tunnel or a command run
before connecting. Plugins report nothing.

A PostgreSQL URL's options are `sslmode` (above), `channel_binding`, and
`host`, `user` and `password` (instead of the parts before `/`).
`channel_binding` is libpq's: `prefer` (the default) binds the login to
the TLS session when the server authenticates with SCRAM over TLS
(`SCRAM-SHA-256-PLUS`), so a machine in the middle holding another
certificate can't pass the login on; `require` refuses to connect
otherwise (without TLS, with `sslmode=disable`, or when the server takes
a plain or md5 password); `disable` never binds. Hosted services' URLs
often end `?sslmode=require&channel_binding=require`. Both are also
fields of the connection form. Any other option in the URL is not used:
tablecli names it once, when it opens the connection ("URL options
ignored: …", on standard error with `-e` or `-f`; the option's name only,
never its value), and connects without it.

### Running a command before connecting

A server connection's **Run before connecting** field takes a shell
command that makes the database reachable: a Kubernetes port-forward, an
AWS SSM session, a VPN, or `docker compose up -d db`. tablecli runs it,
waits until the database's port answers (20 s at most), connects, and stops
the command when the connection closes. `{port}` in the command is a free
local port, which the connection then uses instead of its host and port:

```
kubectl port-forward -n prod svc/postgres {port}:5432
aws ssm start-session --target i-0abc --document-name AWS-StartPortForwardingSession --parameters localPortNumber={port},portNumber=5432
```

A command that finishes by itself (like `docker compose up -d`) is fine as
long as the port is open afterwards. It runs before an SSH tunnel, if both
are set.

The command ends with the connection, and with tablecli however it ends:
quitting, a signal (`SIGTERM`, `SIGHUP`, `SIGINT`), its terminal closed,
or a crash. On Unix it runs in a process group of its own, and the whole
group is stopped, so a pipeline (`a | b`), a list (`a && b`) or something
it started in the background ends too: asked with `SIGTERM`, killed half a
second later if still running.

- A command that has finished by itself by the time the port answers
  (`docker compose up -d`) isn't stopped: what it left running stays, as
  it would from a shell.
- The command has no terminal: it can't ask anything (a passphrase, a
  confirmation). One that tries is stopped and the connection fails with
  `wants to read from the terminal`; use an agent or a key without a
  passphrase.
- When tablecli itself is killed with `SIGKILL` (`kill -9`, or the system
  running out of memory) nothing can stop the command, which keeps
  running, also after the terminal closes: stop it by hand.
- On Windows only the command (`cmd /C`) is stopped, not what it started.

### Docker

The connections list (`c`) also shows databases running in local Docker
containers: Postgres (and images built on it: PostGIS, pgvector,
TimescaleDB), MySQL, MariaDB, ClickHouse and SQL Server (`mssql/server`,
`azure-sql-edge`). `Enter` connects with the user, password and database the
container was started with (`POSTGRES_PASSWORD`, `MYSQL_ROOT_PASSWORD`,
`MSSQL_SA_PASSWORD`, …) on its published port. A
container that doesn't publish its database port isn't listed, since it
can't be reached from the host. Without Docker, the section stays empty.

### SQL Server

`sqlserver://user@host:1433/database` (or `mssql://`), or the connection
form. Connections are encrypted and the server's certificate is verified
by default. Options (URL parameters in brackets):

- **Trust server certificate** (`trustServerCertificate=true`): encrypt
  without verifying the certificate, for servers with a self-signed one
  such as the official Docker images.
- **Encryption** (`encrypt=`): *Require* (the default), *Strict* (TDS 8.0,
  `encrypt=strict`) or *Disable* (`encrypt=false`, nothing encrypted; local
  servers only).

SQL logins only (no Windows or Entra ID authentication yet). The catalog
lists every database on the server, then schemas, tables, views and
routines; `s` shows a table's `CREATE TABLE` (rebuilt from the catalog,
with constraints and indexes) or a view's or routine's source. `BEGIN`
opens a transaction (`BEGIN TRANSACTION`).

Statements are split on `;` until the buffer holds a `GO` line: a line
with only `GO` (any case), optionally a repeat count (`GO 3` runs the batch
three times) and a `-- comment`. Then the script is cut into batches at
`GO` lines only and `;` no longer splits, so a procedure or trigger body
runs whole. `GO` inside a string or comment doesn't count. Running the
statement under the cursor runs the batch around it (once, whatever its
count). Each batch is sent as one; when it returns several result sets,
the first one with columns is shown.

`X` (`:explain`) shows the estimated plan from `SET SHOWPLAN_XML`, which
compiles the statement without running it; `:explain analyze` uses `SET
STATISTICS XML`, which runs it (reads only) and adds actual rows and
elapsed time per step. Both run on the session your statements use, so
temporary tables and `USE` apply. The step with the highest estimated
cost of its own is marked.

Cancelling (`Esc`, `Ctrl+C`, `--timeout`) stops the statement on the
server but also closes the session; the next statement opens a new one, so
temporary tables, `SET` options, `USE` and an open transaction (rolled
back) are gone, as the error message says. A query that returns far more
rows than the row limit transfers all of them before the next statement
runs (opening a table adds `TOP`, so browsing isn't affected; `SET
ROWCOUNT` would stop it but changes the answers of some reads). See
[ADR 0012](decisions/0012-sqlserver-driver.md) and
[ADR 0019](decisions/0019-row-limit-on-the-server.md).

### Production connections

Every connection has an **Environment** (none, development, staging,
production) and a **Confirm writes** setting in its form; for a URL or file
on the command line, `--env prod`. While connected, the top bar shows a
`PROD` (red), `STAGING` (yellow) or `DEV` (green) badge.

**Confirm writes** decides what asks before running, listing the
statements and why:

- **Auto** (default): every write on production, destructive statements on
  staging, nothing elsewhere.
- **Destructive**: `DROP`, `TRUNCATE`, `ALTER … DROP`, any `DELETE`, and an
  `UPDATE` without `WHERE`.
- **Every statement that writes**, or **Never**.

This is a guard rail for daily work; `--read-only` (above) is the hard
stop. Scripts run with `-e`/`-f` don't ask.

### SSH tunnels

To reach a database that is only visible from a bastion host, give the SSH
destination: the **SSH tunnel** field of a saved Postgres or MySQL
connection, or `--ssh` with a URL:

```sh
tablecli --ssh me@bastion postgres://app@db.internal:5432/app
tablecli --ssh prod-jump mysql://app@10.0.3.7/app   # a Host from ~/.ssh/config
```

tablecli runs your system `ssh -N -L` to forward a local port to the
database's host and port, so your `~/.ssh/config` (users, ports,
`ProxyJump`), keys and agent all apply. The tunnel closes with the
connection, and when tablecli ends, also by a signal or a crash; on Unix
what `ssh` started (a `ProxyCommand`) closes with it. Only `kill -9` of
tablecli leaves `ssh` running.

- `ssh` can't ask questions while tablecli owns the terminal: use a key or
  the agent, and connect once with plain `ssh` first so the host key is
  known.
- The host is resolved on the bastion, so internal names work.
- TLS modes that check the host name (`sslmode=verify-full`) fail through
  a tunnel, since the database is reached as `127.0.0.1`.

## Keys

tablecli is modal, like vim: in **INSERT** mode the editor takes
text; press `Esc` for **NORMAL** mode, where single keys are commands. The
badge in the bottom-left shows the mode, and `?` lists every key.

| Where | Keys |
|---|---|
| Anywhere (NORMAL) | `:` command palette: every `:` command and every action, filtered as you type (fuzzy, by name or description); `Enter` runs the selection (a command that needs an argument is filled in to complete), `Tab` completes, a full line such as `save monthly` or `12` runs as typed · `?` keybindings: this pane's keys, then the global ones, then the other panes', type to filter, `Enter` runs one · `1` `2` `3` focus catalog/editor/results · `Tab` next pane, `Shift+Tab` previous pane (`Shift+Tab` in every mode) · `q` quit (asks; a second `q`, `Enter`, `y` or `Ctrl+C` answers yes) · `c` connections · `H` history (each statement once, newest first; `Enter` inserts it at the cursor, `Ctrl+P` pins it to the top, the selected one is shown in full) · `L` saved queries (`:save name` keeps the editor's text; Enter opens one in a new tab, `Ctrl+D` deletes) · `n` new connection · `t` new tab · `W` close tab (or click its `×`, or middle-click) · `U` (or `:reopen`) reopen the last closed tab · `T` rename tab · `[` `]` switch tabs (or the wheel over the tab bar; when tabs don't fit, `‹ N` and `N ›` count the hidden ones and a click goes to the nearest) · `'` (or `:tabs`) lists every tab, filtered as you type; `Enter` goes to one · `B` toggle catalog · `z` zoom the focused pane to the whole window and back (switching panes keeps the zoom; `Esc`, or a click on `zoomed (Esc)` in the top bar, also leaves it) · `<` `>` `+` `-` resize panes (or drag the borders) · `Esc` cancel running query (in a tab waiting for its connection, give up the wait; see [Tabs on one connection](#tabs-on-one-connection)) |
| Any mode | `Alt+Enter` run (on macOS: Option+Enter with Option as Meta, see below), `Ctrl+Enter` where the terminal tells it apart from Enter, or `F5` · `Ctrl+C` cancels a running statement; with nothing running it copies the text selected in the editor, or else asks to quit as `q` does, so `Ctrl+C` twice leaves from anywhere · `Ctrl+S` save to a file · `Ctrl+O` open a file · where the terminal passes ⌘ through: `⌘T`/`⌘W` new/close tab, `⌘1`…`⌘9` jump to tab, `⌘B` toggle catalog, `⌘F` find · `Ctrl+Q` quit now · `Ctrl+Z` (when not typing) or `:suspend` back to the shell, `fg` returns · F-keys as aliases |
| Editor (INSERT) | a click puts the cursor there, a drag selects (any mode) · `Tab`/`Shift+Tab` indent/dedent the selected lines · `Shift+Tab` with nothing selected goes to the previous pane (to the results: `Esc` then `Tab`, or `3`) · `Ctrl+/` toggle comment (any mode) · `Ctrl+S` save · `Ctrl+O` open · shell editing keys (`Ctrl+W` word, `Ctrl+U` line, `Ctrl+A`/`E`, `Ctrl+K`, `Ctrl+B`/`F`, `Ctrl+T`, …) · `Ctrl+Z` undo · `Tab`/`Enter` accept suggestion (tables, columns of the tables in the statement, `alias.` columns, CTEs and `(SELECT …) AS x` subqueries with their columns, keywords) · `↑↓` choose · `Esc` close popup, then NORMAL mode |
| Editor (NORMAL) | `i` `a` `o` `A` `I` `O` type · vim editing: `d`/`y` with a motion (`dw`, `d$`, `yj`), `dd` `yy` `x` `D` `C` `p` `P` `e`, counts (`4j`, `d2w`; a count starts with 4–9 because `1` `2` `3` switch panes), `V` selects lines (`j`/`k` extend; then `d` `y` `c` `>` `<`, or `r` to run them) · `r` run statement/selection · `R` run all · `hjkl w b 0 $ g G` move · `u` undo · `/` find, then `n`/`N` next/previous (`Esc` ends the search) · `:` the command palette, where you can type a command: a line number, `w [file]` save, `w! file` overwrite, `e file` open in a new tab, `compare` diff this tab's first two result sets (or `compare 2`: tab 2's result against this one; `by id, day` matches rows by those columns, else by the table's primary key when known, else whole rows) into a new tab with a `change` column, `diff public staging:public` compare two schemas (see [Comparing two schemas](#comparing-two-schemas)), `erd` draw the selected database's tables and foreign keys (see Diagram) · `#` toggle comment · `F` (or `:fmt`) format the selection or the whole buffer · `X` (or `:explain`) show the statement's plan as a tree, the step doing the most work marked; `:explain analyze` runs it for real timings (reads only; MySQL shows its own `FORMAT=TREE` text; MariaDB's JSON plan becomes the tree, each table's access in words with MariaDB's term beside it (`full table scan (ALL)`, `index lookup (ref)`), the cost from 11.0 on, and with `analyze` the rows, loops and time next to the estimate; SQL Server shows the estimated plan, and with `analyze` the actual one with rows and times per step; ClickHouse's plan (`EXPLAIN json = 1, indexes = 1, actions = 1`) becomes the tree: each step with what it does (a join's kind, algorithm and clauses, the keys and functions of an aggregation, a sort's columns, a filter), each read of a MergeTree table with the granules and parts it reads of the table's, and under it a step for each index ClickHouse applied (MinMax, Partition, PrimaryKey, skip indexes) with its condition and what it kept; the plan has no costs, so the read with the most granules is marked; a plan of a shape not known is shown as ClickHouse's text `EXPLAIN` prints it, saying so; an `EXPLAIN PIPELINE` or any `EXPLAIN` you write yourself is run as it is and shown as text; ClickHouse has no `EXPLAIN ANALYZE`, and `:explain analyze` says so without sending anything) · `v` edit in `$VISUAL`/`$EDITOR` |
| Catalog | `↑↓` (`j k`) move · `←→` (`h l`) collapse/expand · `/` find a table, view or schema by name across connected databases (fuzzy: `oi` finds `order_items`; schemas not loaded yet are loaded), `Enter` jumps to it · `Enter`/`o`/double-click open table in a new tab · a click on a row's `▶`/`▼` expands or collapses it (a table shows its columns); a double-click elsewhere on a database, schema or folder does too · `p` preview rows · `s` show DDL · `I` structure (columns with comments, defaults by kind, primary and foreign keys, indexes, checks, triggers, and under Properties what the database says of the table; on ClickHouse: `materialized`, `alias` and `ephemeral` columns, the sparse primary key and skip indexes, the engine with its arguments, sorting, primary, partition and sampling keys, TTL, settings that are not defaults, comment, rows, size on disk and uncompressed with the compression ratio, active parts and partitions, projections, codecs; a view's query; a materialized view's query and target table; a dictionary's source, layout, key, lifetime, status, elements and memory; what the user may not read is listed under Not read) · `i` insert name · `r` refresh (the tree opens from a cache of the last listing, kept in `state.db`, and is listed again in the background; `r` always asks the database) · `n` new connection · `e` edit · `S` save ad-hoc connection · `D` delete · `x` disconnect (closes an unsaved one) · **Diagram**, a row under each connection whose tables have keys to read (after **Dashboard**), opens like a table (`Enter`, a double-click): the connection's tables and their relationships (see Diagram) · `a` the diagram of the selection: a table with the tables one step away, or every table of a connection, database or schema · `m` or right-click: actions menu (open, preview, count rows, copy name, insert name, DDL, refresh, drop with confirmation; no drop in read-only mode; on a table: Diagram around this table; on a connection, database or schema: its diagram (also `:erd`, see Diagram); on a SQLite database: database info, integrity check, vacuum; on DuckDB: database size) · `:attach other.db as other` adds a second SQLite or DuckDB file to the connection · a **Files** connection (a folder) lists sub-folders and CSV, TSV, Parquet and JSON files with their format and size; a file opens like a table (filter, sort, count, export; a Parquet file shows its exact row count at once, from its metadata) and expands to its columns, `I` shows its columns and, for Parquet, its files, rows, row groups, compression and writer, `*.csv` reads every CSV of the folder as one table and `**/*.parquet` every file under `key=value` partition folders, with the partition columns; the editor runs DuckDB SQL on them · an S3 bucket or prefix works the same (`s3://bucket/prefix`): credentials come from the AWS chain (environment, profile, SSO, roles) or an access key whose secret is kept in the keychain, Endpoint URL points at an S3-compatible store, a folder lists its first 1,000 entries, and the first S3 connection on a machine downloads DuckDB's S3 extension once · on Postgres, **Other databases** lists the server's other databases: `Enter` connects to one with the same settings (shown as `name › database`); MySQL, ClickHouse and SQL Server list every database already; on ClickHouse the URL's database comes first and opens on connect, a materialized view's hidden `.inner_id.…` table is not listed, and a dictionary is marked `dict` |
| Results | an error longer than the pane scrolls (`j k`, page keys, `g G`, wheel, scrollbar) and `y` copies it · click a cell · double-click to view · wheel / Shift+wheel scroll · `h j k l` move · `PgUp PgDn` page · `g G` first/last row · `0 $` first/last column · `{` `}` narrow / widen the column · `F` fit the column to its widest value, again for its automatic width (see [Column widths](#column-widths)) · `x` hide the column, `X` show, hide and reorder columns (Space shows/hides, `a` all, `K`/`J` or Shift+↑/↓ move the selected column, `R` restores the order; remembered per table; copying follows the grid's order) · `#` count the rows of a browsed table · a table opened from the catalog is saved with its tab, filter and sort included; at the next start it says what it will load and `Enter` in the pane loads it (nothing runs on its own) · `f` jump to a column by typing part of its name (`Esc` goes back; `:col name` from the editor) · `Enter` view cell · `r` view the row, one field per line · select a range with `Shift`+arrows, a mouse drag, or `V` then motions (`A` all, `Esc` clears) · `y` copy cell or selection (tab-separated) · `Y` copy row(s) · `C` copy as TSV/CSV/Markdown/JSON or `INSERT` statements · pages: a run shows one page per result set, a page of the server's messages right after the rows of the statement that raised them (`#2 · 3 messages`: Postgres notices, MySQL and MariaDB warnings; there even for a single statement), and, when a statement fails after earlier ones returned rows, or after some of its own rows arrived (those rows are a page), its error as the last page (in red); `J`/`K`, a click on a page's label or the wheel over the labels switch (`‹ N` / `N ›` count the pages hidden on each side) · `E` export to a file: pick CSV, TSV, JSON, JSON Lines or Parquet (with the DuckDB plugin installed) with `←→`/`Tab` or a click, and the file name's extension follows (`file.csv` → `file.json`, `file` → `file.json`); typing a known extension picks its format (Esc cancels; a sorted or filtered grid exports what it shows) · `s` (or a click on a column name) sort ascending, descending, off · on a table's rows (preview or opened), the header shows `PK` and `→ table` for keys, and `o` on a foreign key opens the row it points to in a new tab; `O` lists the tables whose rows reference this row and opens them · `/` filter rows as you type: text anywhere, `col = 5`, `col > 5`, `col ~ text` (contains), `col is null` |
| Connections list | `↑↓` (`j k`) select · click selects, double-click opens · `Enter`/`o` connect · `e` edit (a recent entry becomes a saved connection) · `d` delete (for a recent entry: remove it from the list; the file or database is untouched; asks first) · `x` disconnect · `y` duplicate a saved connection (its password isn't copied) · `n` new · `/` filter · a connection's **Folder** groups it under `Saved › folder` · `Esc` close — or click the actions in the bottom border |
| About (click "tablecli" in the top bar) | `s` source · `i` issues (opens the browser; copies the link over SSH) · `c` copies the version, platform and adapters for a bug report · `Esc` close |
| Transactions | `M` toggles auto-commit / manual commit for the active connection · `:commit` · `:rollback` (or click them in the status bar while a transaction is open) |
| Diagram (`:erd`) | Opened from the catalog: the **Diagram** row under a connection (`Enter`, a double-click) draws all its tables; `a` on a table, or Diagram around this table in its actions menu, draws the table with the tables one step away; `a` on a database or schema, or its actions menu, draws its tables · `:erd` draws every table of the selected database or schema; `:erd orders customers` only those (by name or as the diagram labels them, any case: `schema.table`, `database.table` on MySQL and MariaDB, `database.schema.table` where a database holds schemas), `:erd orders+` also the tables `orders` references and those referencing it (one step), `:erd orders++` the tables linked to those too (two steps; each `+` one more) · a new tab: the results pane draws each table as a box (columns with type, `PK`, `FK`; at most 24 per box, keys first), named alone when every table is in one schema of one database, else with what differs (`crm.customers` across two schemas, or two MySQL databases; `other.main.orders` across two DuckDB databases); system databases are left out, as system schemas are and each foreign key as a line from the referenced table down to the one holding the key; the editor holds the same diagram as Mermaid text (every column, whatever the level of detail), to save (`:w diagram.mmd`) or paste into Markdown · the first row of the pane, each label a click away: `Detail: columns ▾` (or `d`) chooses what a box shows: **columns**, **keys** (the name, the primary key and the foreign key columns) or **names** (the name alone); smaller boxes are laid out again, so a schema may fit whole, and the lines don't change; the outlined table stays outlined and in view; a diagram of more than 40 tables opens at keys and says so · `Around orders: 1 step ▾` (or `s`): 1 step, 2 steps, or the whole diagram (from the whole diagram, 1 or 2 steps go around the outlined table); the centre is outlined, its frame in the key colour, and the view starts on it; a table without any foreign key draws alone and says so · jump: a click on the `◎` on a box's top border (every box but the centre's), or `a` on the outlined table, redraws the diagram around that table at the same steps · `‹ Back` (or `b`) returns to the previous centre with its place and level of detail (leaving the centre for the whole diagram is a step back too); `Forward ›` (or `f`) goes forward again · jumps, steps, back and forward ask the database nothing: the keys read once are kept (a diagram of named tables without `+` reads them at its first jump) · `h j k l` or arrows scroll (`H`/`L` half a screen across) · `PgUp PgDn` (`Space`, `Ctrl+D`/`Ctrl+U`) page · `g G` top/bottom · `0 $` left/right edge · wheel scrolls, Shift+wheel across · `/` find a table by name (fuzzy), `Enter` scrolls to it and outlines it · click a box to outline it · `Enter` on the outlined table, or a double-click on its box, opens its rows in a new tab · `z` zooms the pane to the whole window · `y` copy the Mermaid text · running a query in the tab shows its results instead; up to 300 tables are drawn · a tab restored at the next start is redrawn from the database when shown (once connected; the text is refreshed to match), with its level of detail, its centre and its steps (not its history) · Mermaid `erDiagram` text, written by hand or opened with `:e diagram.mmd`, is drawn without a database: when the tab opens and when you run it (`r`/`R`); text that can't be read shows the error and its line; `Enter` on a table opens the table of that name in a connected catalog; jumps draw from the text's tables and leave the text as written · no Diagram row or entry for sources without tables with keys (DynamoDB, Files and S3) |
| Schema diff (`:diff`) | `j k` or arrows move in the list of tables (or scroll the details) · `Tab` or `Shift+Tab` (or `Enter`, `l`, `→`) the details, `Tab` or `Shift+Tab` (or `h`, `←`, `Esc`) the list again · `PgUp PgDn` (`Space`, `Ctrl+D`/`Ctrl+U`) page · `g G` top/bottom · `u` show or hide the tables alike on both sides · `/` filter the tables by name (`Enter` keeps it, `Esc` clears it) · `s` the script in a new editor tab (not run) · a click selects a table · see [Comparing two schemas](#comparing-two-schemas) |
| Chart (see [Charts](#charts)) | `p`, `:chart` (or a click on `Chart` in the pane's title) draws the result as a chart; `p`, `:grid` (or a click on `Grid`) back to the grid · `a` across, `u` up, `m` lines or bars (or a click on the `Across`, `Up`, `As` labels): a list, `Enter` or a click picks; in `Up`'s list `Space` or a click ticks · `h l` or `← →` move the marker point to point; on bars also `j k`, `↑↓`, page keys and `Ctrl+D`/`Ctrl+U`, bar to bar · `g G` first/last point · a click puts the marker on the nearest point or on a bar · `Enter` or a double-click: that row in the grid · `Esc` drops the marker · wheel scrolls bars · `E` export, `C` copy as, `/` filter, `J`/`K` pages work as on the grid; the grid's other keys do nothing |
| Cell viewer | `↑↓` `PgUp PgDn` scroll · `c` (or `y`) copy · `Esc` close · JSON opens as a tree: `↑↓` (`j k`) move, `→`/`←` (`l h`) unfold/fold (or step in, or go to the parent), `Enter`/`Space`/double-click fold or unfold, `+`/`-` unfold/fold all, `y` copy the value (strings without quotes), `p` copy its path (`.items[2].name`), `c` copy the whole document, `t` switch to the indented text and back |
| Connection form | click or `↑ ↓` field · `Enter`/click opens a dropdown · `← →` cycle · `Ctrl+T` (or `⌘T`) test · `Ctrl+S` save · `Esc` cancel · a click outside closes it unless something was typed |

Copying uses `pbcopy` on a local Mac, and the terminal's clipboard escape
(OSC 52) elsewhere, which also works over SSH in terminals that support it
(iTerm2, kitty, WezTerm, Alacritty, tmux with `set-clipboard on`).

`Ctrl+C` cancels the statement running in the tab. With nothing running
it closes the connections list (as it always has), copies the text
selected in the editor (with the modeless preset, also the cell in the
results and the name in the catalog), and otherwise asks to quit with
the question `q` asks, which says what would be lost; a second `Ctrl+C`
answers yes, so pressing it twice leaves from any pane and mode. It asks
rather than quits at once because the same key cancels a statement, and
one that ends a moment before the key arrives must not take its session
and an open transaction with it. For the same reason, pressed again
within a second of cancelling a statement it asks nothing: the key is
often pressed several times to cancel. A key you bind to `ctrl+c` in `[keys]`
wins over copying and quitting, not over cancelling. A `SIGINT` sent
from outside (`kill -INT`) is a signal, not a key, and still ends
tablecli at once.

Letters are commands only alone: `c` opens the connections list, while
`Ctrl+C`, `Alt+C` or `⌘C` never do. A `Ctrl` or `Alt` chord that nothing
binds does nothing.

Shell editing keys (`Ctrl+W`, `Ctrl+U`, `Ctrl+A`, `Ctrl+E`, `Ctrl+K`,
`Ctrl+B`, `Ctrl+F`, `Ctrl+T`, `Ctrl+J`, …) are never taken over: they edit
text as in your shell, also over SSH. Every action has a key in NORMAL
mode (`Esc`, then `r` runs, `t` opens a tab, `/` finds…), and `Ctrl+S` /
`Ctrl+O`, which a line editor doesn't use, save and open in any mode.

On macOS, ⌘ rarely reaches a terminal program: terminals keep it for their
own menus (⌘T opens a terminal tab, ⌘W closes it, ⌘F searches the
scrollback), Terminal.app never passes it on, and multiplexers (tmux,
Zellij, Herdr) drop it. Where it does arrive (kitty, WezTerm or Ghostty
with the key not bound by the terminal), the ⌘ shortcuts work. To run
while typing, use Option+Enter: turn on Option as Meta (Terminal.app:
Settings › Profiles › Keyboard › "Use Option as Meta key"; iTerm2: Profiles
› Keys › Left Option key: Esc+; Ghostty: `macos-option-as-alt = true`).
`Ctrl+Enter` works in terminals with the kitty keyboard protocol (kitty,
WezTerm, Ghostty, iTerm2 with CSI u, and multiplexers that pass it on,
such as Herdr); the hint bar shows whichever applies. Some terminals keep
Option+Enter for themselves (WezTerm toggles full screen): use
`Ctrl+Enter` or `F5` there. To see what your terminal sends, run with
`--log debug` and look for `key` lines in the log (`tablecli --paths`
says where it is).

Every popup shows its actions in its bottom border (`<enter> connect · e edit · <esc> close`): the key, then what it does; click one to run it. The main action is bold, a destructive one red.

Clicking outside a dialog closes it, as `Esc` would (a confirmation is
declined, a filter undone), and the click then reaches what's underneath.

### Transactions

By default each statement commits on its own. `M` switches the active
connection to **manual commit**: the first statement opens a transaction
and later ones join it, until `:commit` or `:rollback`. The status bar shows
`MANUAL COMMIT`, then `TRANSACTION OPEN`. A `BEGIN` typed by hand is
tracked the same way in auto-commit mode. Quitting with a transaction open
asks first; closing the connection rolls it back. A signal (`kill`, a
closed terminal window, a lost SSH session) can't ask: tablecli saves its
tabs, restores the terminal and closes its connections, which rolls an open
transaction back, and exits with 128 plus the signal's number. This holds
while the external editor is open (the editor is ended first) and after
`Ctrl+Z` (`kill %1` ends the stopped job). Available for SQLite,
Postgres, MySQL, SQL Server and DuckDB (not ClickHouse, DynamoDB or ODBC).

In Postgres a failed statement leaves the transaction unusable until
`:rollback`, and catalog queries share the connection, so they fail too
until then.

If the server ends a Postgres, MySQL or SQL Server session while a
transaction is open on it (an administrator's `KILL`, a timeout such as
`idle_in_transaction_session_timeout` or `wait_timeout`, a restart or a
failover; a dropped network does the same), the transaction is gone. The
next statement says so and is not run; the transaction mark is cleared,
and the statement after runs on a new session. If the session was lost
during a `COMMIT`, the message says it's not known whether it committed.
Outside a transaction a lost session is opened again without a word (its
`USE`, `SET` and temporary tables are gone with it). In SQL Server a
cancelled statement can cost the session too: the message then says that
the transaction was rolled back.

A server can also end a transaction that no `COMMIT` or `ROLLBACK` of
yours ended: MySQL commits it before DDL, SQLite rolls it back when a
change inside it is cancelled or a trigger raises `ROLLBACK`, SQL Server
rolls it back on an error with `XACT_ABORT ON`. SQLite, MySQL and SQL
Server tell tablecli after every statement whether a transaction is open,
so the mark follows them: it is cleared, and the status line says that
the transaction is no longer open (in manual commit, the next run opens a
new one). It is also set when the server opened one without a `BEGIN`
(`SET autocommit = 0`, `SET IMPLICIT_TRANSACTIONS ON`, a `SAVEPOINT` in
SQLite). For Postgres, DuckDB and plugins the mark follows the statements
you run.

### Tabs on one connection

Tabs on the same connection share its session, so a connection runs one
thing at a time: a run, an apply of grid edits, an import, an export that
reads the rows again, a plan. A run started while something else has the
connection (another tab's run, an import) waits for its turn: its tab
shows `⏳` and the status bar says what it waits for. Nothing of it is sent
before its turn, and the tab stays as it was until it starts. `Esc` in the
waiting tab gives up the wait (the other tab's statement goes on); closing
the tab does too. Whether a waiting run opens a transaction (manual
commit, an apply) is decided when it starts, so it joins one another tab
opened meanwhile. The query timeout counts from when a statement starts,
not from the wait. An import, an export or a plan asked for while the
connection is busy doesn't wait: it says what runs, to try again once it
ends. A transaction left open between runs doesn't hold the connection:
another tab runs inside it. Catalog loads, row counts and table structures
aren't runs and don't wait. Tabs on different connections run side by
side.

### Your own keys

Add keys in `settings.toml` under `[keys]`: an action name and one key or
a list. They are checked before the built-in keys, which keep working, and
the `?` menu shows them.

```toml
[keys]
format_sql = ["=", "alt+f"]   # plain characters act in NORMAL mode only
history = "ctrl+h"            # with Ctrl/Alt/⌘, or F-keys: in every mode
run_all = "f9"
```

Keys are written like `ctrl+h`, `alt+enter`, `cmd+k`, `shift+tab`, `F5`,
`H` (a capital letter is shift+h), `space`, `esc`. A mistake (unknown
action or key) is listed in a message when tablecli starts, with every
other problem found in the settings, and the rest still applies.

An action's key acts in that action's pane only (the table below): with
`start_typing = "j"`, `j` starts typing in the editor, and still moves
down in the catalog and the results. Keys of the **Anywhere** row act in
every pane. A pane's key wins over an Anywhere key in that pane. Action
keys don't act in dialogs and lists that pop up (the connections list,
the `?` menu, a confirmation): their keys are their own.

| Pane | Action names |
|---|---|
| Catalog | `open_in_tab` `toggle` `preview` `show_ddl` `structure` `catalog_search` `catalog_menu` `diagram` `insert_name` `refresh` `copy_name` `edit_connection` `save_connection` `delete_connection` `disconnect` |
| Editor | `start_typing` `run` `run_all` `find` `find_next` `find_prev` `save_file` `open_file` `external_editor` `toggle_comment` `format_sql` `explain` |
| Results | `view_cell` `copy_cell` `copy_row` `copy_as` `select_range` `select_all` `sort_column` `filter_rows` `jump_column` `count_rows` `follow_key` `referencing_rows` `hide_column` `fit_column` `view_row` `columns` `edit_cell` `add_row` `duplicate_row` `delete_rows` `undo_edit` `review_edits` `export` `next_result` `prev_result` `toggle_chart` |
| Diagram | `diagram_find` `diagram_open` `diagram_copy` `diagram_detail` `diagram_steps` `diagram_jump` `diagram_back` `diagram_forward` |
| Chart | `chart_across` `chart_up` `chart_as` `chart_row` |
| Schema diff | `schema_diff_script` `schema_diff_unchanged` `schema_diff_filter` `schema_diff_side` |
| Message | `message_copy` |
| Dashboard | `dashboard_refresh` `dashboard_repeat` `dashboard_row_menu` |
| Anywhere | `connections` `new_connection` `history` `dashboard` `saved_queries` `cancel` `focus_catalog` `focus_editor` `focus_results` `next_pane` `prev_pane` `toggle_catalog` `toggle_zoom` `new_tab` `close_tab` `reopen_tab` `rename_tab` `next_tab` `prev_tab` `tab_list` `toggle_transaction_mode` `commit` `rollback` `keys` `command` `about` `ask_question` `quit` |

#### Moving with other keys

`move_left`, `move_down`, `move_up` and `move_right` give other keys to
`h` `j` `k` `l`. A key bound to one is the built-in key wherever letters
are commands: in the catalog, the results, the editor in NORMAL mode, a
diagram, a chart, and the lists that pop up (the cell viewer and its JSON
tree, the columns list, the catalog's actions menu, the connections list
while not filtering, the theme picker…). Counts and operators work with it
as with `j`: with `move_down = "n"`, `4n` moves four lines and `dn`
deletes two, and `V` then `n` selects lines.

- Where you type, a plain letter is text: the editor in INSERT mode (and
  always with the modeless preset), every one-line box (filter, command
  palette, find, the `?` menu's filter, catalog search, the tab list,
  rename, export path, editing a cell, a password, the connection form's
  fields). A yes/no question takes its letter as the answer: `n` still
  says no. A movement key with Ctrl, Alt or ⌘, or a key like `F7`, moves
  the cursor in the editor while typing too (as its arrow), but not in the
  one-line boxes, whose editing keys stay theirs.
- The arrows always move, and can't be given to a movement. `h j k l` keep
  moving unless you bind them to something else.
- A key bound to a movement stops doing what it did before (`move_right =
  "i"` and `i` no longer starts typing). Bind that action to a key you
  freed: `start_typing = "l"`.
- A key bound both to a movement and to an action is in the message
  shown at startup: the action keeps it in its pane, the movement has it
  everywhere else.

The `?` menu lists the movements with their keys, yours first. The hint
bar shows your key for an action when you gave it one (`Type (l)`).

For example, the Colemak-DH layout, moving with `m n e i` on its home
row, with the commands those keys had moved to `h j k l`:

```toml
[keys]
move_left = "m"
move_down = "n"
move_up = "e"
move_right = "i"
# what m n e i did, now on h j k l
catalog_menu = "h"      # catalog: m
new_connection = "k"    # anywhere: n
find_next = "k"         # editor: n (in the editor, its own key wins)
edit_connection = "j"   # catalog: e
edit_cell = "j"         # results: e
start_typing = "l"      # editor: i
insert_name = "l"       # catalog: i
```

A few displaced commands have no action name yet: vim's `e` (end of word,
and `de`, `ye`) in the editor, `m` (lines or bars) on a chart (a click on
`As` does it), and in the connections list `n` (new) and `e` (edit), which
its bottom border also offers as buttons. In the catalog's actions menu
the letters `i`, `n` and `e` move instead of picking, as `↑↓` and `Enter`
still do.

### Modeless keys

`key_preset = "modeless"` in `settings.toml` (or `--keys modeless`) switches
to keys like GUI editors: the editor has no NORMAL mode and always types,
`Esc` only dismisses, and commands use Ctrl and function keys. Your `[keys]`
still apply on top. Single-letter commands keep working in the catalog and
results. The `?` menu (`F1`) lists every key.

| Where | Keys |
|---|---|
| Anywhere | `Tab` next pane (from the catalog and the results) · `Shift+Tab` previous pane · `F1` keys · `F2` editor · `F5` results · `F6` catalog · `F8` history · `Ctrl+L` saved queries · `Ctrl+B`/`F9` catalog on/off · `Alt+Z` zoom · `Ctrl+N` new tab · `Ctrl+W` close tab · `Alt+T` reopen it · `Ctrl+K` next tab · `Ctrl+Enter`/`Ctrl+J` run · `Ctrl+Q` quit |
| Editor | `Ctrl+Z`/`Ctrl+Y` undo/redo · `Ctrl+A` select all · `Ctrl+X`/`Ctrl+C`/`Ctrl+V` cut/copy/paste (the system clipboard; `Ctrl+C` with nothing selected asks to quit) · `Shift+Delete` cut line · `Shift`+arrows select · `Ctrl+←/→` word · `Ctrl+Home/End` top/bottom · `Ctrl+F` find · `F3`/`Shift+F3` next/previous match · `Ctrl+G` go to line · `F4` format · `F7` explain · `Ctrl+S` save · `Ctrl+O` open · `Alt+E` `$EDITOR` · `Tab`/`Shift+Tab` indent a selection, `Shift+Tab` with nothing selected goes to the previous pane |
| Catalog | `Ctrl+F` find a table · `.` actions menu · `Ctrl+J` insert name · `Ctrl+C` copy name (with nothing selected, asks to quit) · `Ctrl+R` refresh |
| Results | `Ctrl+C` copy (with no cell, asks to quit) · `Space` view cell · `Ctrl+A` select all · `Ctrl+E` export · `j`/`k` previous/next result set |

The preset takes over terminal editing keys that the default keys leave
alone (`Ctrl+W`, `Ctrl+A`, `Ctrl+K`, `Ctrl+N`). `Ctrl+C` still cancels a
running query, and where there is nothing to copy it asks to quit, as with
the default keys.

## Messages from the server

What the server says while a statement runs is shown with its result:
Postgres notices (`RAISE NOTICE`, warnings, the lines of
`VACUUM VERBOSE`) and, for MySQL and MariaDB, how many warnings a
statement had: `Warning: 2 warnings; SHOW WARNINGS lists them`. Each is
one line, its severity first, a detail or hint on lines of its own.

MySQL and MariaDB warnings are counted, not listed: the count is in the
server's reply, but the list takes a `SHOW WARNINGS`, and running one for
you would change what your next statement answers (`ROW_COUNT()` and
`FOUND_ROWS()` would be about it, not about yours). Run `SHOW WARNINGS`
yourself as the next statement. One known gap: with a row limit (the
default in the TUI), tablecli sets `sql_select_limit` on the session
before a statement whose cap differs from the last one, and on MySQL that
clears the warnings; so `SHOW WARNINGS` right after a capped `SELECT`
lists nothing there, and `ROW_COUNT()` can read 0 (MariaDB keeps the
warnings). `--limit 0` avoids it.

- A statement without rows shows them under its outcome
  (`OK · 12 ms`, then the lines). In a script, each such statement's
  messages stay under its own outcome.
- A statement with rows gets a page of them in the strip above the
  results, right after its rows: `#1 · 3 messages`. A click, `J`/`K` or the
  wheel over the labels shows it; `y` copies it.
- A statement that fails shows the messages it raised before the error
  under the error.
- A statement keeps its first 1,000 messages (at most 1 MiB of text); the
  last line says how many more came. A message that doesn't fit in what
  is left of the 1 MiB shows its beginning, marked `… (cut: 2.9 MiB)`
  with its whole size; the messages after it are only counted.
- Control characters in a message are shown as `�`, as in a cell.
- Messages are shown once the statement ends.

SQL Server's `PRINT` lines and informational messages are not shown yet
(the driver doesn't pass them on).

## The dashboard

Who is connected, what runs, who blocks whom, how busy and how big the
server is: one click on **Dashboard** in the top bar shows the dashboard
of the connection in use, in a tab of its own named after it (asking
again shows that tab). It is also the first row under a connection in
the catalog (`Enter`, a double-click), in the connection's actions menu
(`m`, a right-click), `:dashboard` and `F10`. Postgres, MySQL and
MariaDB, ClickHouse, SQLite, DuckDB and Files connections have one.

- **Pages** are labels in the results pane's strip: a click, `J`/`K` or
  the wheel switches. The editor holds the page's SQL: copy it, change
  it and run it for an ordinary result in the tab (not in the history
  as a page); the Dashboard button brings the pages back.
- A page asks the server when you first show it, and when you refresh it
  (`r`, or a click on `↻` at the end of the strip). The switch next to it,
  `every 5 s` (`5 s` when the pages need the room), repeats the page shown (`R`); it stops when another tab is
  in front, when the connection closes, and after an error. Nothing else
  asks: a dashboard in a tab behind sends no query, and one restored at
  the next start says what it is and asks nothing until you load it
  (`Enter`, `r`, `↻` or its page label), even in front: like a restored
  table, it opens no connection on its own. The query timeout applies.
- **Figures** (Overview) show a value in a readable unit and a bar where
  there is a maximum. A counter is a rate between two readings, a second
  apart, and shows `…` until the second. Where there is room (a wide
  terminal), a small line beside each counter and each figure with a
  maximum draws the readings taken while the page was shown, the last ten
  minutes at most: kept in memory only, empty each time the dashboard is
  opened, nothing read to fill it. The repeat adds a reading every 5
  seconds; with it off, each refresh adds one. A while without readings
  (another tab in front, the repeat off) is a gap in the line, as is a
  value that isn't a number. At 80 × 24 the figures take the room and the
  lines are left out.
- **Rows** pages (Sessions, Locks, Tables…) are the grid, with its sort,
  filter, copy and export, and its chart (`p`, or `Chart` in the title, when a
  column holds numbers); a refresh keeps them. At most 1,000 rows are
  loaded; the title says so when there are more. A row's actions (cancel
  its query, end its session) are in the hint bar and in a menu on the
  row (`m`, a right-click); each shows its statement and what it does,
  and asks first. In read-only mode, none that writes is offered; on a
  production connection the confirmation says so.
- On a server the dashboard has a connection of its own, so it answers
  while a long query runs in another tab, and can cancel it. It is opened
  with the same settings when the dashboard is first shown, through the
  same SSH tunnel, without running the command before connecting again
  or asking for the password again, and closed with the tab. If the
  server refuses it (its connection limit), the pages say so and use the
  tab's connection, waiting for its turn.

**Postgres:** Overview (version, uptime, connections of
`max_connections` by state, transactions per second, cache hit ratio,
database size, deadlocks and temporary files, the oldest open
transaction, the distance to transaction ID wraparound), Sessions (the
dashboard's own marked; cancel the query, end the session), Locks (who
waits for whom, the longest wait first; end or cancel the blocking
session, cancel the waiting query), Tables, Indexes (invalid and never
used first), Queries (`pg_stat_statements`; without it, how to add it),
Replication (on a server that has some), Roles and Maintenance. A role
without `pg_monitor` (or `pg_read_all_stats`) sees other users' queries
as `<insufficient privilege>`; the pages it affects say so.

**MySQL and MariaDB:** Overview (version, uptime, threads connected and
the most since start of `max_connections`, threads running, queries per
second, slow queries, the buffer pool's hit ratio and the data in it,
row lock waits, refused connections, bytes in and out per second),
Sessions (the process list, running sessions first, the dashboard's own
marked; kill the query, kill the session), Locks (each InnoDB
transaction waiting for a row lock and the one holding it; kill the
blocking session or query, kill the waiting query), Tables (data, index
and free bytes, rows and engine, as the server last measured them),
Queries (the performance schema's statement digests), Replication (when
the server is a replica), Replicas (when replicas read from it) and
Maintenance. A user without the `PROCESS` privilege sees only its own
sessions, and Sessions says so; Locks needs it too. With the performance
schema off (MariaDB's default), Queries says how to turn it on, and so
does Locks on MySQL, which keeps its lock waits there.

**ClickHouse:** from the `system` tables. Overview (version, uptime,
queries running of `max_concurrent_queries`; queries, failed queries,
rows and bytes selected and inserted per second; memory in use of the
server's limit; connections of `max_connections`; merges and mutations
running; the most active parts in one partition, of
`parts_to_throw_insert`; delayed inserts; the data in MergeTree tables;
with replicated tables, the largest replica delay and the queue), Queries
(what runs now, the longest first, without the dashboard's own: user,
seconds, rows and bytes read, progress where the server knows the rows
it will read, memory, the query's first line and all of it; kill the
query, `KILL QUERY … SYNC`), Merges (merges and the parts mutations
rewrite: progress, size, rows), Mutations (those not done, with the
parts left and why the last attempt failed; kill the mutation), Tables
(by size on disk: rows, parts, partitions, the most parts in one
partition, compression ratio), Parts (the 50 partitions with the most
active parts, marked where inserts are delayed or refused at the
server's default thresholds), Replication and Queue (only when the
server has replicated tables: read-only replicas, queue sizes, delay,
Keeper and queue errors; the replication queue with its tries and
errors), Disks (free and total) and Recent (queries of the last hour
that failed or took a second or more, from `system.query_log`). A page
whose table your user can't read says so with the server's reason, and
the others still work; the Overview leaves what it can't read empty and
says so. A server without `system.query_log` (not configured, or not
flushed yet) gets a note on Recent saying why. Maintenance says what a
table's and a dictionary's menu offer (below).

**SQLite:** about the `main` database's file: Overview (what Database
info in the catalog shows: file, size, pages, free pages, page size,
journal mode, encoding, `user_version`), Tables (each table with its
indexes by the space they take, from `dbstat`) and Maintenance.

**DuckDB:** Overview (the current database's file, size, blocks and
write-ahead log; the memory in use and spilled to disk, the memory
limit, threads, extensions), Extensions (loaded, then installed),
Settings (those changed from a new DuckDB's defaults) and Maintenance.
An in-memory database has no size and no maintenance, and neither has a
**Files** connection, which is DuckDB in memory: its dashboard is the
engine's.

### Maintenance

The dashboard's last page, **Maintenance**, lists the actions on the
whole database it names; a table's menu in the catalog (`m`, a
right-click) has **Maintenance…**, which lists the same for that table,
and a materialized view's or a dictionary's lists its own. Each action says what it does
and what it locks, and a click on it (or its number, or `Enter` on the
selected one) shows the exact statement, with the object's quoted name in
it, and asks before it runs; a connection marked production says so too.
It runs as your own statement in a tab named Maintenance on the
connection's session (reused while idle): it waits for a query running
there, `Esc` cancels it, its duration and what the server said (the
verbose lines of `VACUUM (VERBOSE)`, a warning that a table was skipped)
are shown, and it is in the history. An action that can't run inside a
transaction (`VACUUM`, `REINDEX … CONCURRENTLY`) is refused while one is
open in manual commit, and none is opened for it. In read-only mode none
is offered, and the list says so.

On Postgres: Analyze, Vacuum, Vacuum and analyze, Vacuum full and
Reindex concurrently, for the database or a table; for a materialized
view, Refresh, Refresh concurrently (only when the view has a unique
index on columns, without a `WHERE`) and Analyze.

On MySQL and MariaDB: Analyze, Optimize and Check, for a table (the
dashboard's page says where they are). Each would commit an open
transaction, so none runs while one is open.

On SQLite: Integrity check, Foreign key check, Analyze, Optimize, WAL
checkpoint and Vacuum on the main database (the last two not inside a
transaction), and Analyze for a table.

On DuckDB: Checkpoint, which writes the write-ahead log into the file
(not inside a transaction that has changed something).

On ClickHouse, for a table of the MergeTree family (`MergeTree`,
`ReplacingMergeTree`, `Replicated…`, …; other engines get none):
Optimize (`OPTIMIZE TABLE`, which may merge nothing) and Optimize final
(`OPTIMIZE TABLE … FINAL`, which rewrites every partition into one part);
Drop partition and Detach partition, listed once for each partition of
the table with active parts in `system.parts`, with its rows and size
(`ALTER TABLE … DROP PARTITION ID '…'`), only when the table has a
partition key; Attach partition (`ALTER TABLE … ATTACH PARTITION ID
'…'`), listed once for each partition with parts in
`system.detached_parts`, with their number, which brings a detached
partition back: only a partition whose detached parts all have an empty
`reason` (put there by a `DETACH`), not one with parts the server
detached as broken or unexpected, which `system.detached_parts` says
why for and are left to you;
Stop merges and Start merges (`SYSTEM STOP MERGES`, `SYSTEM START
MERGES`, on this server; left stopped, inserts pile up parts until the
server refuses them). For a dictionary: Reload dictionary (`SYSTEM
RELOAD DICTIONARY`). Dropping a partition counts as a destructive
statement for a connection marked production.

## Comparing two schemas

`:diff left right` compares two schemas table by table and opens the
differences in a new tab. Nothing is written: both sides are only read,
and the script it offers is put in the editor, never run.

```text
:diff public next                 two schemas of this connection
:diff public staging:public       public here, against public on the saved connection staging
:diff staging:public              the schema in view, against staging's public
:diff "my db":main main           quotes for a name with spaces, a colon or a quote ("" inside)
:diff main ./schema/              main against what the SQL files in ./schema/ create (SQLite, DuckDB)
```

- **A side** is a schema of this connection (the one the catalog's
  selection is on), or `connection:schema` for another connection, named
  as the catalog shows it: a saved connection, or one open in this run
  (exactly, or ignoring case when only one matches). A "schema" is where
  the tables are: a Postgres or DuckDB schema, a MySQL or MariaDB
  database, a SQLite database (`main`, or one added with `:attach`).
  Where a database holds schemas (DuckDB, SQL Server), `database.schema`
  names one in another database; a bare schema name is found in the one
  database that has it.
- **SQL files as a side** (SQLite and DuckDB so far): a folder's `.sql`
  files (not its subfolders'), or one `.sql` file, are run in name order
  on a new in-memory database of the other side's kind, whose schema is
  then compared and the database thrown away. The files are split into
  statements as the editor splits them; a statement that fails stops it,
  named by its file, its place in the file and its line. Nothing is
  written: SQLite's `ATTACH` and `VACUUM` are refused, and DuckDB is set
  to reach no file (`enable_external_access = false`). A side is a path
  when it starts with `/`, `./`, `../` or `~/` (on Windows also `\`,
  `.\`, `..\` or a drive, `C:\`), or, with no colon in it, holds a `/` or
  ends in `.sql`; quote one with spaces (`"./my schema/"`). Against
  Postgres, MySQL or another server, a line says they aren't supported
  yet (a throwaway server for them is planned).
- **With one side**, it is the right one, and the left one is the schema
  in view: the schema (or database) the catalog's selection is in, or
  the connection's only one.
- **Another connection** that isn't open is opened read-only for the
  reading and closed after; one already open (in the catalog) is read on
  its open connection. One whose password is typed when opened asks for
  none here: open it once in the catalog and type it (or save it in the
  keychain), then `:diff` again. A production connection can be read.
- **Reading** shows its progress in the status bar (`Reading public: 12
  of 40 tables`); `Esc` cancels it. A table whose structure can't be
  read (a privilege missing) is named at the top of the page and left
  out of the comparison on both sides.
- **The page** lists the tables that differ, each with a mark: `+` only
  on the right (added), `-` only on the left (removed), `~` on both and
  defined differently, with what changed in it counted (`+1 -1 ~2`). `u`
  lists the tables alike on both sides too (marked `=`). The selected
  table's differences are on the right, grouped: columns, primary key,
  indexes, foreign keys, checks, triggers, comments; an added or removed
  table is shown whole. A changed thing has its left definition above
  its right one (a changed column also says what changed: type,
  nullability, default, primary key); one of several lines, such as a
  trigger's body, is shown once, the lines both sides share dimmed and
  those that differ marked `left` and `right`. When nothing differs, the page
  says so. Things are matched by name: a renamed column is one removed
  and one added. Views, functions, sequences and other objects aren't
  compared yet.
- **The script**, `s` on the page (or *Schema diff: the script* in the
  palette), opens in a new editor tab for the left side's connection: the
  statements that turn the left side into the right one, in an order
  that works, for Postgres, MySQL, SQLite and DuckDB. Steps that lose
  data (a table or column dropped, a type changed, a column made `NOT
  NULL`) are commented out with a line saying why; what the database
  can't do in place (most of SQLite's `ALTER TABLE`) is a comment saying
  so. Between two kinds of database, or for another kind, there is no
  script: the page lists the differences. Names are written in the left
  side's schema (`"main"."users"`); on DuckDB the database is named only
  for a database attached to the connection, not the current one (the
  file opened, whose name DuckDB takes from the file's), so a script
  written from `app.duckdb` runs on a copy of it under any name.
- **Without the TUI**, `tablecli TARGET --diff left right` prints the
  script, for CI: see [A schema diff in a script](#a-schema-diff-in-a-script).

## Column widths

A column of the grid is as wide as its name, its type and its widest value
among the first 1000 rows (and the rows on screen past them), up to 40
cells. When the columns take less than the pane, the room left goes to the
columns whose values are cut, the one that needs the least to be whole
first, each up to its widest value: so one long column in a wide pane is
shown whole. The widths follow the pane: making it narrower (a smaller
terminal, the catalog shown again, the zoom left) takes the room back, and
with more columns than fit nothing is widened and the grid scrolls sideways.

- `{` `}` narrow or widen the cursor's column by hand; it then keeps that
  width.
- `F` fits the cursor's column to its widest value, up to the pane's width,
  even when the other columns then have to scroll; `F` again gives it back
  its automatic width.

## Browsing tables

A table opened from the catalog (`Enter`, `o`, `p`) is browsed on the
server, so its size doesn't matter:

- The first 1000 rows load; moving past the last one loads twice as many
  (the cursor stays where it was), up to the memory cap.
- `/` filters with a `WHERE` (applied on `Enter`) and `s` sorts with an
  `ORDER BY`, over the whole table rather than the loaded rows. The filter
  syntax is the same as for other results; `%` and `_` in text act as
  wildcards.
- The title says how many rows are loaded and whether there are more:
  Postgres and MySQL show the catalog's estimate (`of ~4.3M`), and `#`
  counts exactly (with the filter).
- The editor shows the query each step ran, so it can be copied or changed;
  editing rows keeps working. These steps aren't added to history.

Results of queries you write yourself keep sorting and filtering the loaded
rows in memory. A column sorts as numbers when every value in it is one
(text such as `nan` or `inf` is a word, not a number), else as text
ignoring case; NULL goes last and NaN just before it, in both directions.

## Editing rows

On a table's rows (a preview, an opened table, or a followed key), the
grid can change data: it adds rows to any table, and changes or deletes
the table's own rows when its whole primary key is among the columns:

| Key | Does |
|---|---|
| `e` | edit the cell (`Ctrl+N` sets NULL, `Ctrl+E` edits a long value in `$EDITOR`); a number typed in a numeric column is written exactly as typed, and Enter on unchanged text changes nothing; binary values aren't edited as text (an `UPDATE` in the editor changes them) |
| `a` | add a row (cells left empty get the column's default); its cells are edited with `e` and it is dropped with `d` before it is written, without a key |
| `D` | duplicate the row as a new one, without its primary key (a key that doesn't make rows unique, ClickHouse's, is copied with the rest) |
| `d` | mark the selected rows for deletion (again: unmark) |
| `u` | undo the last change |
| `w` | review the generated `UPDATE` / `INSERT` / `DELETE` statements, then apply them |

Changes stay in the grid, coloured, until you review them; nothing is sent
before. The review names the connection they will run on; on one whose
writes are confirmed ([Production connections](#production-connections)),
applying asks that too. Rows are the table's only on the connection it was
opened from: the same query run with the catalog on another connection
shows that connection's rows, which can't be edited until the table is
opened there. Applying runs them in one transaction (or in the open one, in
manual commit mode) and reads the rows again. If a statement fails (a
constraint, a type), the transaction tablecli opened is rolled back at
once, nothing is changed, and the grid keeps your changes with the error in
the status line: correct them and press `w` again. Each statement must
change exactly one row: one that changes none (the row was deleted or its
key changed since it was read) or more counts as failed the same way. On a
connection without transactions (ClickHouse, DynamoDB, ODBC), the review
says so: the statements run one by one, and a statement whose database
reports no count is taken as applied. When one fails there, the changes
before it stay made: the status line says how many were made and how many
were not, and the rows are read again, so the grid shows the table as it
now is (make the changes that were not made again). If the first one
fails, nothing was changed and the grid keeps your changes. In a transaction you
opened yourself, the failure is left to you (`:rollback`). Running another
query in the tab, closing it or quitting asks first when changes are not
yet applied. Copying and exporting take the grid as shown: edited values,
added rows, and no rows marked for deletion. Read-only connections and
views can't be edited. Tables without a primary key, or whose primary key
doesn't make rows unique, take new rows, but their own rows can't be
changed or deleted.

### ClickHouse: rows are added, and changed by mutation

On ClickHouse, rows already in a table are not edited or deleted in the
grid. An `UPDATE` or a `DELETE` there is a mutation: in the background,
it rewrites every data part that holds a matching row. And a table's key
doesn't make its rows unique, so one row can't always be singled out.
`e` on a cell and `d` on rows open a panel instead, which says so and
shows the statement you could run yourself, written for that cell or
the selected rows:

```sql
ALTER TABLE `shop`.`events`
UPDATE `name` = 'ada'
WHERE `id` = 1 AND `ts` = '2026-01-02 03:04:05.678'
```

(`DELETE WHERE …` for rows). The `UPDATE` sets the cell's current value,
for you to change. The `WHERE` names a row by the values of the table's
sorting-key columns (`ORDER BY`) when the result has them all, otherwise
by every column shown; floats, arrays, maps, tuples and binary values
are left out of it, and the panel lists them. Neither is known to be
unique, so the panel says the statement may match more than the row,
and it says when the column is in the sorting key, which ClickHouse
refuses to `UPDATE`. `Enter` puts the whole statement in a new tab's
editor, not run; `c` copies it; `Esc` or a click outside closes the
panel. Nothing is ever run from the panel; a mutation you run is
followed on the dashboard's Mutations page. In read-only mode the
read-only message comes first, as on other databases.

Rows are added to a ClickHouse table as anywhere else (`a`, `D`, then
`w`): the review shows each `INSERT INTO db.table (…) VALUES (…)` and
says that, without transactions, each row is inserted at once and can't
be rolled back. Cells left empty are left out of the column list, so the
table's `DEFAULT` and `MATERIALIZED` expressions apply; `MATERIALIZED`
and `ALIAS` columns are never in it (and a cell of one isn't edited); a
row left empty is `INSERT INTO … (first column) VALUES (DEFAULT)`, every
column its default. A value is typed as `clickhouse-client` reads it
(`2026-01-02 03:04:05.678`, `true`, an `Enum`'s name, `10.0.0.1`, a
UUID) and written quoted, numbers bare; an array, map or tuple is typed
as a ClickHouse literal (`['a','b']`, `{'k':5}`, `(1,'x')`) and the
server checks it. A duplicated row's arrays, maps and tuples are written
as ClickHouse literals of their type.

## Importing a file

`:import data.csv` loads a file into a table named after it;
`:import data.csv orders` names the table (`sales.orders` for another
schema, or another database on SQLite and MySQL). The last word is taken
for the table unless it ends in `.csv`, `.tsv`, `.json` or `.jsonl`, so
`:import my data.csv` reads a file whose name has a space. CSV (with a
header row), TSV, JSON (an array of objects) and JSONL work.

- A new table gets a column per field, typed from its values: integers,
  decimals or booleans when every value is one, otherwise text. A text
  column takes every value as written: `007`, `+41791234567`, `1.10`,
  `1E5` and `TRUE` stay as they are (a leading zero or a leading plus is
  never read as a number). Empty CSV fields are NULL; nested JSON is stored
  as JSON text, and a JSON number or boolean in a text column as the file
  wrote it.
- An existing table takes the rows when every field matches one of its
  columns (ignoring case). Its text columns (`TEXT`, `VARCHAR`…) take values
  as written; other columns take them typed.
- Before anything runs, a confirmation shows the `CREATE TABLE` (or the
  columns) and the row count. Rows go in batches inside one transaction:
  `Esc` stops, and a failure keeps nothing.
- CSV and TSV are streamed, so file size doesn't matter; JSON files are read
  whole.

## Charts

A result with a number column can be looked at as a chart: click
`Chart` at the right end of the results pane's title (`Grid │ Chart`, the
one shown highlighted), or press `p`, or type `:chart`. `Grid`, `p` or
`:grid` go back. Each result set of a script has its own; running the tab
again keeps the chart, and what was chosen, when the new result has the
same columns.

The first chart is guessed from the columns:

| The result has | Across | Up | Drawn as |
|---|---|---|---|
| a time column and numbers | the first time column | every number column, at most six | lines |
| a text column and numbers, no time column | the first text column | the first number column | bars |
| number columns only, two or more | the first | the others, at most six | lines |
| one number column | the row's position | it | lines |

What a column holds comes from its values: integers, floats and decimals
are numbers, dates and timestamps are time. A text column whose values
read as numbers stays text, but one whose values are all ISO dates
(`2024-01-15`), dates and times (`2024-01-15 10:30`, `2024-01-15T10:30:00Z`)
or months (`2024-01`) counts as time: SQLite has no date type, and a
query that formats its dates (`strftime`, `DATE_FORMAT`, `to_char`)
returns text. A later row that doesn't read as a date is left out and
counted in the title. Lines of months are labelled `2024-01`. Keys (`PK`, `→ table` in the header) and
columns named `id` or ending in `_id` are left out of the guess; they can
still be chosen.

The first row of the chart says what it draws, `Across: day ▾  Up:
revenue, orders ▾  As: lines ▾`; a click on a label (or `a`, `u`, `m`)
opens a list to change it. In `Up`'s list, `Space` or a click ticks
number columns: up to six lines, or one for bars.

- **Lines** draw one line per column up, in the theme's chart colours,
  with the least, middle and greatest value on each axis and a legend
  for more than one line. Rows are drawn in the order of the value
  across, whatever the grid's sort. Times with a zone are placed by
  their instant; the axis labels are in UTC and as short as tells them
  apart (a date, a time, or both).
- **Bars** are horizontal, one per row in the grid's order (nothing is
  added up: group in the query), the name at the left, the number at the
  right in a readable unit (`1.2M`). They are scaled to every row loaded,
  so scrolling never changes their length; negative numbers go left of a
  zero line.

The chart draws the rows the grid shows: a filter or a sort in the grid
is the chart's too, and while rows arrive it is drawn from those loaded.
A null breaks a line; NaN and infinite values are left out and counted
in the title, which also says how many rows the chart draws when the
result was cut at the row limit (`chart of the first 10,000 rows`). A
browsed table is drawn from the rows loaded; the chart never loads more.

To read a value, move the marker with `h`/`l` or the arrows (on bars,
`j`/`k` too), or click the chart: the second row gives the value across
and each value up at the marker, exactly as the grid shows them. `Enter`
(or a double-click) goes to that row in the grid.

The chart is a view of the results pane like the diagram: `z` zooms it.
Under 20 columns or 6 rows it says it is too small. Its colours are
`chart_1` … `chart_6` in `[colors]` (see [Themes](#themes)).

## Exporting results

`E` in the results pane exports the shown result set. The file name's
extension picks the format: `.csv` (RFC 4180), `.tsv`, `.json` (an array of
objects, with numbers, booleans, nulls and JSON documents kept as such) or
`.jsonl` (one object per line). Existing files are never overwritten.

- In JSON and JSON Lines, columns of the same name get distinct keys: the
  first keeps its name, the next get `_2`, `_3`…, skipping a name another
  column already has (`id, id, id_2` → `id, id_3, id_2`). CSV and TSV
  headers keep the names as they are.
- A JSON column's value is embedded as JSON only when it is valid JSON;
  otherwise it is written as a string.
- A list (an array column) is a JSON array in every format, in full.

If the result was cut off by the row limit or the memory cap, a plain read
(`SELECT`, `WITH`, `VALUES`, `TABLE`, `SHOW`) runs again with no limit and
streams straight to the file, so exports aren't bounded by memory. A
statement that changes data (`UPDATE … RETURNING`, `INSERT`, a `WITH` that
deletes…) is never run twice: only its loaded rows are exported. `Esc`
cancels a running export and removes the partial file.

## Project files

A `.tablecli/` folder at the top of a repository (found by walking up from
where tablecli starts, stopping at your home directory) holds what a team
shares through git:

- `.tablecli/connections.toml`: connections, in the same format as your
  own `connections.toml`. They're listed under **Saved › this project**,
  and `tablecli "name"` finds them once the project is trusted (below). The form's **Folder** field decides
  where a connection is saved: `this project` writes the project's file
  (new ones too), anything else your own; editing a project connection
  saves it back to the project's file. Passwords never go there: each
  person's keychain (asked on first connect), a `password_command`, or
  `${env:NAME}`. A relative SQLite or DuckDB `path`
  is relative to the repository; the form shows and saves it as written
  (moved to your own file, it is saved as the full path).
- **Trust.** A project's connections can run commands on your machine (a
  `password_command`, **Run before connecting**), load files their
  settings name (an ODBC `Driver=` library is code that runs), read
  environment variables, and send your credentials to a host of the
  file's choosing (a server address, an S3 or DynamoDB `endpoint`). A
  repository you cloned isn't your own file. So they're used only once
  you trust the project, and again whenever its `connections.toml`
  changes (a `git pull` that edits it asks again). Until then they're
  listed as *not trusted*: choosing one (or editing, or expanding it in
  the catalog) shows the project's folder, every command its file would
  run, every file its settings name (with whether it is inside the
  project), every environment variable it reads, and every connection
  with its adapter and all its settings as written; a password in the
  file is never shown. The dialog scrolls (arrows, `PgUp`/`PgDn`,
  `Home`/`End`, the wheel); nothing connects or runs before you press
  `y`. `tablecli "name"`
  and `-e`/`-f` refuse an untrusted project's connection with an error
  that names the project, also when you have a connection of that name
  yourself (inside a project, a name is the project's); `--trust-project`
  trusts the project found from the current directory as it is, for
  scripts and CI, without showing anything: read the file first. Trust is kept in
  `state.db`, per folder and file content. When tablecli itself saves a
  connection to a trusted project's file, it stays trusted. If the file
  changed on disk since tablecli read it (a `git pull`), saving or
  deleting a project connection is refused instead: the new version is
  neither overwritten nor trusted, and is reviewed when tablecli is opened
  in the project again. Saved queries
  are only text for the editor and need no trust.
- `.tablecli/queries/*.sql`: saved queries, one file per query. In a
  project, `:save name` writes `queries/name.sql`, and `L` lists the
  project's queries first. Saving never writes through a symbolic link:
  a `name.sql` that is a link is replaced by the saved file (what it
  pointed to is left as it was), and a `queries` folder that is a link
  leading outside the project is refused with a message.

## Where things are stored

| What | Where |
|---|---|
| Saved connections (no secrets) | `$TABLECLI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/tablecli`, else `~/.config/tablecli/connections.toml` |
| Passwords | OS credential store, service `tablecli`: macOS Keychain, Windows Credential Manager, Linux Secret Service — or the Linux kernel keyring on headless servers (cleared on reboot). Or set a **password command** on the connection (`pass show db/prod`, `op read …`) and nothing is stored |
| Query history and other state (saved tabs, hidden columns and column order, the cached catalog) | `$TABLECLI_STATE_DIR`, else `$XDG_STATE_HOME/tablecli`, else `~/.local/state/tablecli/state.db` (SQLite) |
| What each plugin answered about itself, so plugins aren't started at every launch | `plugins.json` in the state directory |
| Debug log (only with `--log debug` or `TABLECLI_LOG=debug`) | `tablecli.log` in the state directory. It holds timings, row counts and errors, never secrets, connection settings or cell values |
| Crash reports | `crash-<time>.txt` in the state directory; the message after a crash says which file |

Saving or deleting a connection changes that one connection in
`connections.toml` as the file is at that moment: connections another
tablecli, or you in an editor, added or changed since the start are kept,
also when two instances save at once. A file that no longer parses is not
overwritten: the save fails and says so.

On Unix, `connections.toml`, the state directory and everything tablecli
writes in it (`state.db` with its `-wal` and `-shm` files, the log, crash
reports) are readable by your user only (`0600`, the directory `0700`);
files an older version created with wider permissions are corrected when
opened. The temporary file `Alt+e` hands to `$EDITOR` is created new, also
`0600`, and deleted afterwards.

**Settings** live in `settings.toml` next to `connections.toml`:

```toml
theme = "auto"       # "auto" (default), "dark", "light", or a preset (below); --theme overrides
query_timeout = 30   # seconds; 0 or absent = no limit; --timeout overrides
key_preset = "default"  # or "modeless" (see "Modeless keys"); --keys overrides
tab_width = 4        # spaces per indent level and per Tab in the editor
status_reports = true  # tell the terminal what tablecli is doing (below); false turns it off

[keys]               # your own keys, see "Your own keys" above
format_sql = "="
accept_completion = "tab"   # keys that take a suggestion (default Tab and Enter)

[colors]             # change any colour of the theme, see "Themes" below
keyword = "#c678dd"
tab_active = "16 on 117"
```

`auto` asks the terminal for its background colour, so light terminals get
the light theme. A statement running past `query_timeout` is cancelled like
`Esc` does (on the server where the adapter can) and the run stops there.

### Status reports to the terminal

tablecli tells its terminal what it is doing with the Program Status
Protocol (OSC 7501), so that a terminal or multiplexer that reads it can
show it for the pane, for instance a query that finished in a pane you
have left:

| State | When |
|---|---|
| `idle` | At start, and at the first key or click after `done` or `error` |
| `working` | A statement you ran has been running for two seconds (a quicker one reports nothing) |
| `done` | It ended well: the tab, the rows and the time (`Query 1: 1234 rows in 3.52 s`) |
| `error` | It failed: the tab and the time (`Query 1: failed after 3.52 s`), not the error, which some servers quote the statement in. Cancelled with `Esc` or `Ctrl+C`, it is `idle` instead |
| `blocked` | A confirmation a run waits for is open (`kind=permission`), or a password is asked for (`kind=auth`) |
| `clear` | tablecli leaves, however it leaves: nothing stays in the pane |

The message names the tab, never the statement, which may hold a
secret, nor any text from the database. What tablecli does by itself
(loading the catalog, counting rows, the dashboard's refresh) reports
nothing. A terminal that does not know the sequence ignores it; one that
prints it instead takes `status_reports = false` in `settings.toml`,
which turns the reports off. Nothing is written either when `TERM` is
unset, empty or `dumb` (an Emacs shell buffer, a log capturer), a
terminal that would show the sequence.

A run without the interface (`-e`, `-f`, SQL piped in) follows the same
two-second rule: once it has run for two seconds it reports `working`
(`Running migrate.sql`, or `Running SQL`) and, right before it leaves,
`done` (`Ran migrate.sql in 1.20 s`) or `error` (`migrate.sql failed
after 1.20 s`, not the error itself); stopped with `Ctrl+C`, it reports
`idle`, and by `SIGTERM` or `SIGHUP` an `error` that says which. A
quicker run, failing or not, reports nothing, so a quick command leaves
nothing on the pane. Its reports go to standard error only when that is
a terminal (and `TERM` is not unset, empty or `dumb`), never into a file
or a pipe.

### Rex: connections in the palette and in a pane

For the [Rex](https://www.superlogical.com/rex) terminal multiplexer,
[`contrib/rex`](../contrib/rex) holds two Lua files that open your saved
connections without typing a command. Keep them together and load the
first from your Rex config (`~/.config/rex/init.lua`), then run
`rex config reload`:

```lua
dofile("/path/to/tablecli/contrib/rex/tablecli.lua")
```

It adds two actions to Rex's command palette:

| Action | What it does |
|---|---|
| tablecli: Open Database… | A picker of your saved connections, which also takes a file or a URL typed in its place; the choice opens in a new tab (`shift+cmd+b`) |
| tablecli: Connections Pane | Shows or hides a pane beside the focused block that lists your saved connections with their adapter and environment |

In the pane, `j`/`k` or the arrows move, `enter` opens the connection in
a new tab, `o` asks for a file or a URL, `r` reads the list again and `q`
closes the pane; a click selects a row and a click on the selected row
opens it. The pane is also a block other tools can drive:
`rex block call -b tablecli-connections open '{"target":"local pg"}'`.

To use another program path or no key, set this before the `dofile`:

```lua
tablecli_rex = { program = "/opt/homebrew/bin/tablecli", key = false }
```

Both read the list from `tablecli --connections` (above), so they see
names, adapters and environments, never a host or a password; tablecli
asks for what it needs once it has opened. The palette action works on
Rex Server 1.0; the pane needs Rex Server 1.1, whose Lua block API Rex
calls experimental, so the pane may need changes when Rex changes it.
With the status reports above, Rex's sidebar also shows what each
tablecli tab is doing.

### Themes

`theme` can be `dark`, `light` or a preset: `nord`, `gruvbox`, `dracula`,
`solarized-light`. `:theme` lists them and previews the highlighted one
(Enter keeps it for the session, Esc goes back); `:theme nord` switches
directly.

`[colors]` changes colours by name on top of the theme. A value is a hex
colour (`#88c0d0`), a 256-colour number (`110`), a colour name (`cyan`,
`darkgray`, `reset`), or `fg on bg`. Text colours: `keyword` `type`
`function` `string` `syntax_number` `comment` `parameter`
`quoted_identifier` `operator` `border` `border_focused` `title` `header`
`dim` `null` `number` `boolean` `error` `success` `accent` `key`
`top_bar_title` `top_bar_connected`, and a chart's colours, one per
column drawn up: `chart_1` … `chart_6`. Backgrounds (a single value sets the
background): `cursor_line` `list_selected` `cursor_cell` `selection`
`top_bar` `button` `popup` `tab` `tab_active` `badge_normal`
`badge_insert`. Unknown names and unreadable colours are reported in the
status bar.

Hex colours are sent as 24-bit colour when `COLORTERM` is `truecolor` or
`24bit`; otherwise the nearest of the terminal's 256 colours is used
(Terminal.app, for instance, doesn't take 24-bit colour).

`tablecli --paths` prints these locations; `tablecli --version` adds the
version and compiled adapters.

## MongoDB

tablecli reads MongoDB 6.0 and later: browse a collection with a filter,
a sort and a count, read documents in the grid and as JSON trees, run
shell statements (`db.orders.find({…})`) in the editor with completion,
see a collection's fields and indexes, read a query's plan as a tree,
and export. **tablecli's own features only read in this version**: no
document is edited, added or removed from the grid, and the shell's
methods that write (`insertOne`, `updateMany`, `drop`, …) are refused.
Two statements typed in the editor can still write, as a SQL statement
can: a server command (`db.runCommand({insert: …})`) and an `aggregate`
ending in `$out` or `$merge`. `--read-only` refuses those too (see
[Read-only, for now](#read-only-for-now)).

MongoDB comes as a plugin, `tablecli-mongodb`, which the releases,
the installers, Homebrew and Nix put next to `tablecli`. `tablecli
--adapters` should list it:

```
mongodb    MongoDB      plugin: …/tablecli-mongodb
```

(with the folder it is installed in).

If it doesn't, a MongoDB URL says so and where the plugin goes (next to
`tablecli`, see [Plugins](plugins.md#installing)).

### A server to try it on

Any MongoDB you can reach will do. For a throwaway one, with Docker:

```sh
docker run -d --name mongo -p 27017:27017 \
  -e MONGO_INITDB_ROOT_USERNAME=me -e MONGO_INITDB_ROOT_PASSWORD=secret mongo:8
```

and, once it has started (a few seconds), a few documents to look at,
written with `mongosh` in the container (tablecli doesn't write yet):

```sh
docker exec -i mongo mongosh --quiet -u me -p secret <<'EOF'
use shop
db.orders.insertMany([
  {_id: 1, status: "open", total: 120.5, customer: {name: "Ada", city: "Oslo"},
   created: ISODate("2026-11-02T09:15:00Z")},
  {_id: 2, status: "shipped", total: 40, customer: {name: "Grace", city: "Lima"},
   created: ISODate("2026-11-03T14:02:00Z"), tags: ["gift"]},
  {_id: 3, status: "open", total: 310, customer: {name: "Linus", city: "Oslo"},
   created: ISODate("2026-11-05T08:40:00Z"), coupon: null},
  {_id: 4, status: "returned", total: 15.25, customer: {name: "Ada", city: "Oslo"},
   created: ISODate("2026-11-06T17:30:00Z"), coupon: "WELCOME"}
])
db.orders.createIndex({status: 1})
EOF
```

The examples below use this collection.

### Connecting

```sh
tablecli "mongodb://me@localhost/shop?authSource=admin"
```

tablecli asks for the password, then opens with the server in the
catalog. The URL is the connection string MongoDB's own tools take
(quote it: `?` and `&` mean something to the shell):

- `mongodb://user@host:port/database?options`; several hosts as
  `host1,host2:27018`, with `replicaSet=name`.
- `mongodb+srv://user@cluster.example.net/database` for a DNS seed list,
  as Atlas gives; TLS is then on by default.
- The database (here `shop`) is where statements run until `use` says
  otherwise. It is also where the user is looked up unless
  `authSource` names another, as in every MongoDB client: a user created
  with `MONGO_INITDB_ROOT_USERNAME`, or by an administrator in `admin`,
  needs `?authSource=admin`. Without it the connection fails with
  `SCRAM failure: Authentication failed. (user me, authentication
  database shop)`.
- `tls=true` encrypts and verifies the server's certificate,
  `tlsInsecure=true` encrypts without verifying, `tls=false` doesn't
  encrypt. Any other option of the connection string (`authMechanism`,
  `tlsCAFile`, `readPreference`, …) is passed on as written. After
  connecting to a server on another machine, tablecli says once when the
  connection isn't encrypted or verified ([Encryption](#encryption)).
- A password in the URL (`me:secret@`) works but stays in your shell's
  history; leave it out and tablecli asks.

`n` (or the connections list, `c`) makes a saved connection: pick
**MongoDB** as the database and fill in the host, port, database, user,
authentication database, replica set, TLS and other options. Its
password is kept in the system keychain, never in `connections.toml`; a
connection opened from a URL can be saved with `S` from the catalog. A
saved connection with one host can go through an SSH tunnel (its **SSH
tunnel** field, or `--ssh` with a URL), as for Postgres
([SSH tunnels](#ssh-tunnels)); the tunnel reaches that one server
directly.

### The catalog

Under the connection: its databases, then each database's collections
(`coll`) and views (`view`; time-series collections are marked too;
`system.` collections are left out). A collection expands to its fields
with their type, read from a sample of its documents, and to its
**Indexes**; a field holding documents expands to theirs:

```
▼ shop  db
 ▼ orders  coll
   _id  int
   coupon  string
   created  date
   ▶ customer  object
   status  string
   tags  array
   total  mixed
   ▶ Indexes
```

`total` is `mixed` because some documents hold an integer there and
others a double. `r` reads the collection's fields again.

### Opening a collection

`Enter` on a collection opens it in a tab: the editor shows the
statement, and the results its documents, the first 1,000:

```
db.orders.find({}).limit(1001);
```

(One more document than shown tells tablecli there are more; scrolling
past the last row loads more.)

```
_id status   total customer                          created                tags     coupon
PK… IX stri… double object                           date                   array    string
  1 open     120.5 {"name": "Ada", "city": "Oslo"}   2026-11-02 09:15:00+00 ·        ·
  2 shipped     40 {"name": "Grace", "city": "Lima"} 2026-11-03 14:02:00+00 ["gift"] ·
  3 open       310 {"name": "Linus", "city": "Oslo"} 2026-11-05 08:40:00+00 ·        NULL
  4 returned 15.25 {"name": "Ada", "city": "Oslo"}   2026-11-06 17:30:00+00 ·        WELCOME
```

- The columns are the documents' top-level fields, `_id` first. A field
  that appears only in later documents becomes a column when they
  arrive.
- **Absent and null differ.** `·` (dimmed) means the document has no such
  field; `NULL` means the field is there and null (`coupon` of order 3).
- Under each name, its type (from the first document) and its marks:
  `PK` on `_id`, `IX` on a field an index starts with, the ones a filter
  or a sort is quick on.
- A nested document or an array is shown as JSON; `Enter` on it opens
  the JSON tree (`y` copies a value, `p` its path):

```
▼ { 2 }
  name: "Linus"
  city: "Oslo"
```

- Types keep their meaning: an ObjectId shows its 24 hex digits, a date
  is a timestamp, a `NumberLong` and a `NumberDecimal` keep every digit.
- `r` shows one document, field by field (absent fields left out).

### Filter, sort, count

`/` filters the collection on the server, as it filters a table. What
you type becomes `find`'s filter, shown in the editor and in the
results' title (`filter / status = open`):

| Typed in the bar | The statement run |
|---|---|
| `status = open` | `db.orders.find({status: "open"})` |
| `total > 100` | `db.orders.find({total: {$gt: 100}})` |
| `created >= 2026-11-04` | `db.orders.find({created: {$gte: ISODate("2026-11-04")}})` |
| `customer.city ~ os` | `db.orders.find({"customer.city": /os/i})` |
| `coupon is null` | `db.orders.find({coupon: null})` |
| `gift` | `db.orders.find({$or: [{status: /gift/i}, {tags: /gift/i}]})` |
| `{tags: {$exists: true}}` | `db.orders.find({tags: {$exists: true}})` |

(each followed by `.limit(1001)`).

- `=`, `!=` (or `<>`), `<`, `<=`, `>`, `>=`; `~` for "contains" (any
  case); `is null`, `is not null`; a bare word searches every text field
  (the fields of the documents loaded).
- A value is written as the type the field has in the documents shown:
  a number for `total`, a date for `created`, an ObjectId, a
  `NumberLong`, else text. A field whose type differs in documents not
  loaded is matched as typed (`{…}`, below, says exactly what you mean).
- A dotted name is a path into nested documents (`customer.city`).
- `is null` matches documents where the field is null *or absent*, as
  in MongoDB itself; `{coupon: {$exists: false}}` gives only the
  absent ones.
- Text starting with `{` is the filter document itself, in the shell's
  syntax, as in Compass. A mistake in it is shown with a caret under
  its place.

`s` on a column sorts by it, again for descending, a third time for no
sort (`.sort({created: -1})`). `#` counts the documents that match with
`countDocuments`; the count shown at first is the collection's own
estimate (`estimatedDocumentCount`).

### Statements in the editor

The editor takes MongoDB's shell syntax. `Alt+Enter` (or `Ctrl+Enter`,
`F5`) runs the statement under the cursor; statements are separated by
`;` or by line breaks, and one may run over several lines as long as
its brackets are open. What is read:

- `db.<collection>.find(filter, projection)`, `findOne`, `aggregate([…])`,
  `countDocuments`, `estimatedDocumentCount`, `distinct`, `getIndexes`,
  `stats`; after `find(…)`: `sort`, `limit`, `skip`, `projection`,
  `hint`, `collation`, `maxTimeMS`, `count`, `explain` and a few more
  (the error lists them all); `.toArray()` and `.pretty()` are accepted
  and change nothing.
- `db.getCollection("order items")` for a name that isn't a plain word,
  `db.getSiblingDB("other").orders.find()` for another database.
- `db.runCommand({…})`, `db.adminCommand({…})`, or a command document by
  itself (`{count: "orders", query: {status: "open"}}`): the server's own
  commands.
- `show dbs`, `show collections`, `use <database>`.
- Values: JSON with the shell's freedoms (unquoted keys, single quotes,
  trailing commas, `//` and `/* */` comments), `ObjectId("…")`,
  `ISODate("…")`, `new Date(…)`, `NumberLong`, `NumberInt`,
  `NumberDecimal`, `UUID`, `BinData`, `Timestamp`, `MinKey`, `MaxKey`,
  regular expressions (`/^a/i`) and Extended JSON (`{"$oid": "…"}`).

Run with `-e`, each statement prints its documents as a table (or CSV,
JSON, JSON Lines with `--format`); `--password-stdin` reads the password
for a script:

```sh
$ echo secret | tablecli "mongodb://me@localhost/shop?authSource=admin" --password-stdin \
    --format table -e 'db.orders.find({status: "open"}, {customer: 1, total: 1})'
_id  total  customer
───  ─────  ─────────────────────────────────
  1  120.5  {"name": "Ada", "city": "Oslo"}
  3    310  {"name": "Linus", "city": "Oslo"}
(2 rows)
```

```
$ … -e 'db.orders.aggregate([{$group: {_id: "$customer.city", orders: {$sum: 1}, spent: {$sum: "$total"}}}, {$sort: {spent: -1}}])'
_id   orders  spent
────  ──────  ──────
Oslo       3  445.75
Lima       1      40
(2 rows)

$ … -e 'db.orders.find({coupon: {$exists: true}})'
_id  status    total  customer                           created                 coupon
───  ────────  ─────  ─────────────────────────────────  ──────────────────────  ───────
  3  open        310  {"name": "Linus", "city": "Oslo"}  2026-11-05 08:40:00+00  NULL
  4  returned  15.25  {"name": "Ada", "city": "Oslo"}    2026-11-06 17:30:00+00  WELCOME
(2 rows)

$ … -e '{count: "orders", query: {status: "open"}}'
n  ok
─  ──
2   1
(1 row)
```

A command's reply is one row. `use admin` answers `switched to db
admin` and applies to every tab on the connection until it reconnects.

**What is refused, and why.** tablecli reads the statement itself, it
doesn't run JavaScript, so anything else stops at the place it starts,
before anything is sent:

```
$ … -e 'db.orders.find().forEach(printjson)'
tablecli: line 1, column 18: `forEach` isn't read after find(…) here (sort, limit, skip, projection, hint, collation, maxTimeMS, batchSize, comment, allowDiskUse, min, max, returnKey, showRecordId, noCursorTimeout, readConcern, explain, toArray, pretty, count are); JavaScript runs in mongosh
```

Variables, functions and loops are for `mongosh`. A method that writes
is refused on every connection in this version:

```
$ … -e 'db.orders.insertOne({_id: 5})'
tablecli: not run: this version of tablecli reads MongoDB only, and `insertOne` writes
```

A command that writes (`db.runCommand({insert: …})`, `{drop: "orders"}`)
and an `aggregate` ending in `$out` or `$merge` are sent to the server,
behind the same guards as SQL: refused in
[read-only mode](#read-only-mode), confirmed first on a connection marked
[production](#production-connections), and run without a question on
any other connection.

**Completion.** As you type, the editor offers what fits where the
cursor is: after `db.` the database's collections (an odd name as
`getCollection("…")`) and `getCollection(`, `getSiblingDB(`,
`runCommand(`, `adminCommand(`; after a collection's `.` the methods
above, and after `find(…).` what may follow it; inside a filter, at a
key, the collection's fields (nested ones as their path in quotes) and
the query operators (`$gt`, `$in`, `$exists`, `$regex`, `$elemMatch`, …);
in a pipeline the stages (`$match`, `$group`, `$lookup`, …) and, in
`$group`, the accumulators (`$sum`, `$avg`, `$push`, …); after `show ` and
`use ` the words and databases that go there. `Tab` or `Enter` takes the
highlighted one:

```
db.orders.find({cu
                customer        field
                "customer.city" field
                "customer.name" field
```

### Export

`E` saves the result as CSV, TSV, JSON or JSON Lines (as `-e …
--format` prints it), and `C` copies cells as TSV, CSV, Markdown or
JSON. JSON and
JSON Lines write MongoDB's Extended JSON wherever plain JSON would lose
the type (a date, an ObjectId, a `NumberLong`, a `NumberDecimal`), and
leave absent fields out of each document, so `mongoimport` reads a
file back as the same documents:

```sh
$ echo secret | tablecli "mongodb://me@localhost/shop?authSource=admin" --password-stdin \
    --format jsonl -e 'db.orders.find()' > orders.jsonl
$ head -1 orders.jsonl
{"_id":1,"status":"open","total":120.5,"customer":{"name": "Ada", "city": "Oslo"},"created":{"$date": "2026-11-02T09:15:00Z"}}
$ docker exec -i mongo mongoimport -u me -p secret --authenticationDatabase admin \
    --db shop --collection orders_copy < orders.jsonl
… 4 document(s) imported successfully. 0 document(s) failed to import.
```

A document's fields come in the order of the result's columns, which
may differ from the order in the document itself. An export of the
whole result runs the statement again without the row limit.

### Structure

`I` on a collection in the catalog shows its fields from a sample of up
to 1,000 documents picked at random by the server (each field's share
of the documents and the types seen there), its indexes (keys, size,
uses since the server started, unique, sparse, partial, TTL, hidden),
its validation rule and its options:

```
Fields (from 4 documents, picked at random)
 _id            100%  int
 coupon          50%  null 50%, string 50%
 created        100%  date
 customer       100%  object
 customer.city  100%  string
 customer.name  100%  string
 status         100%  string
 tags            25%  array of string
 total          100%  double 50%, int 50%
Indexes (2, uses since 2026-12-09 01:39 UTC)
 _id_      {_id: 1}     20 KiB  1 use   primary key
 status_1  {status: 1}  20 KiB  9 uses
```

`s` shows the statements that would create the collection again, with
its options and indexes (shown, not run):

```
use shop
db.createCollection("orders")
db.orders.createIndex({status: 1}, {name: "status_1"})
```

### Plans

`:explain` (or `X` in the editor, in NORMAL mode) shows how the server
would run the statement under the cursor, as a tree, each step in words
with the server's name for it. `:explain analyze` runs it
(`explain("executionStats")`, for statements that read) and adds, for
each step, the documents it returned, the documents and keys it
examined and its time; the step doing the most work is marked. On the
collection filtered by `status = open` and sorted by `created`:

```
sorts in memory (SORT)  (0 ms · 2 returned · by {created: -1} · limit 1001)
└─ fetches the documents (FETCH)  (0 ms · 2 returned · 2 documents examined)  ◀ most work
   └─ index scan (IXSCAN) on status_1  ◀ most work
        (0 ms · 2 returned · 2 keys examined · keys {status: 1} · bounds status ["open", "open"])
Execution time: 1 ms
Engine: classic
```

The index on `status` answers the filter. Filtered on a field without an
index, the same plan reads every document instead:

```
sorts in memory (SORT)  (0 ms · 3 returned · by {total: -1})
└─ reads every document (COLLSCAN)  (0 ms · 3 returned · 4 documents examined ·
     filter {"customer.city": {$eq: "Oslo"}})  ◀ most work
```

**The line above the tree.** When a collection scan examines at least
1,000 documents to return a tenth of them or fewer, a line above the
tree says so, and names the index that would help when the filter is
one an index can answer and the server had no other plan. On a
collection of 5,000 documents, 100 of them errors:

```sh
docker exec mongo mongosh --quiet -u me -p secret --eval 'db.getSiblingDB("shop").events.insertMany(
  Array.from({length: 5000}, (_, i) => ({_id: i, kind: i % 50 == 0 ? "error" : "info"})))'
```

`db.events.find({kind: "error"})` with `:explain analyze`:

```
Reads 5,000 documents to return 100: an index on `kind` would help

reads every document (COLLSCAN)  (0 ms · 100 returned · 5000 documents examined ·
  filter {kind: {$eq: "error"}})  ◀ most work

Execution time: 4 ms
Engine: classic
```

The server gives times in whole milliseconds, so on small collections
the mark follows the documents and keys examined, and steps that
examined as many are all marked. Below the tree: the statement's time,
the engine (`classic` or `slot-based`) and, when the server weighed
other plans, `Rejected: 2 other plans (not drawn)`. A plan is shown for
`find`, `findOne`, `aggregate`, the counts and `distinct`; another
statement says so. `:explain analyze` refuses an `aggregate` that ends
in `$out` or `$merge`, since running it would write; `:explain` draws
its plan and writes nothing.

### Read-only, for now

tablecli's own features write nothing to MongoDB in this version: `e`,
`a` and `d` on a document say so, and a method that writes is refused
before anything is sent (above). What you type yourself can still write
in two ways: a server command (`db.runCommand({insert: …})`,
`{drop: "orders"}`) and an `aggregate` ending in `$out` or `$merge` go to
the server, behind the usual guards. To be sure nothing is written,
open the connection with `--read-only` or tick its **Read only** box:
both refuse these too ([Read-only mode](#read-only-mode)).

### What isn't there yet

- **Writing**: editing a document in the grid, adding and removing
  documents, the methods that write, indexes, import (milestone 35).
- **The dashboard** and maintenance actions (milestone 36).
- **Sharded clusters' plans** are shown as text, not as a tree.
- **JavaScript**: variables, functions, loops; use `mongosh` for those.
- MongoDB containers aren't listed among the Docker containers (`c`).

## Building from source

Rust 1.95 or newer:

```sh
cargo install --locked --git https://github.com/tablecli/tablecli tablecli
# or, from a clone:
git clone https://github.com/tablecli/tablecli && cd tablecli
cargo build --release --locked  # binary at target/release/tablecli
```

`--locked` builds with the exact dependency versions in `Cargo.lock`, the
ones that are tested.

This builds three binaries: `tablecli` (about 15 MB), the DuckDB plugin
`tablecli-duckdb` (about 47 MB, since it compiles DuckDB from source; its
C++ is built at `-O2`, a little smaller than `-O3` for at most 15% slower
queries) and the MongoDB plugin `tablecli-mongodb` (about 5 MB). Keep them
in the same directory. Without a plugin, everything but its databases
works: without `tablecli-duckdb`, DuckDB databases, data files, folders
and buckets; without `tablecli-mongodb`, MongoDB. Adapters are Cargo
features:

```sh
# without DuckDB and MongoDB (no plugin binaries)
cargo build --release --locked --no-default-features --features sqlite,postgres,mysql,clickhouse,dynamodb,sqlserver
# DuckDB or MongoDB inside one self-contained binary instead of a plugin
cargo build --release --locked --features duckdb
cargo build --release --locked --features mongodb
```

## ODBC

The ODBC plugin reaches any database with an ODBC driver: SQL Server,
Oracle, Db2, Snowflake, Databricks, and so on. It is **not in the release
archives**, Homebrew or Nix, because it links unixODBC, which most people
don't have. Build it yourself:

```sh
brew install unixodbc            # macOS
sudo apt install unixodbc-dev    # Debian, Ubuntu (Windows has ODBC built in)
cargo build --release --locked --features odbc-plugin
```

Put `target/release/tablecli-odbc` next to `tablecli`, or in any
[plugin directory](plugins.md#installing), then install your database's ODBC
driver. Connect with a DSN or a connection string:

```sh
tablecli "odbc:DSN=warehouse"
tablecli "odbc:Driver={ODBC Driver 18 for SQL Server};Server=db;Database=app;UID=me"
```

Put the password in the form's Password field (stored in the keychain) or
type it when asked, never in the connection string: tablecli refuses
connection strings that contain `PWD=`.

tablecli can't know which database is behind an ODBC driver, and databases
disagree on whether a backslash in a string is an escape. So a filter, an
edit or an import whose text contains a backslash isn't run on an ODBC
connection (the message says so): write the statement yourself in the
editor, in your database's syntax.
