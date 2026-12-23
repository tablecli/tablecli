# Architecture

tablecli is a terminal database browser: a **data catalog** on the left, a **query
editor** top-centre and **results** bottom-centre. This document describes how the
code is organised and why. Decisions with real trade-offs have their own record in
[`docs/decisions/`](decisions/); every change is logged in
[`CHANGELOG.md`](../CHANGELOG.md).

```
┌ Catalog ──────────┐┌ Editor ───────────────────────────────┐
│ ▼ local (sqlite)  ││ select * from users                   │
│   ▼ main          ││ where created_at > '2026-01-01';      │
│     ▸ users    t  │└───────────────────────────────────────┘
│     ▸ orders   t  │┌ Results · 2 of 2 rows · 3 ms ─────────┐
│ ▸ prod (postgres) ││ id int │ email text  │ created_at ts  │
│                   ││ 1      │ a@x.dev     │ 2026-02-01 …   │
└───────────────────┘└───────────────────────────────────────┘
 local · main                                   F1 help  ^Q quit
```

## Workspace layout

```
crates/
  tablecli-core/        # UI-free domain: adapter traits, values, catalog, splitting
  tablecli-store/       # connection profiles (TOML) + secret stores (keychain)
  tablecli-plugin/      # out-of-process adapters: protocol, host, server (ADR 0009)
  tablecli-testdb/      # test only: real servers in containers (ADR 0010)
  adapters/
    tablecli-sqlite/    # one crate per adapter, each depending only on core
    tablecli-postgres/
    tablecli-mysql/
    tablecli-duckdb/    # also the Files adapter: folders and S3 buckets
    tablecli-clickhouse/
    tablecli-sqlserver/
    tablecli-dynamodb/
    tablecli-odbc/
  tablecli/             # the binary: TUI, CLI, adapter registry (built-ins + plugins),
                        # and the `tablecli-duckdb` and `tablecli-odbc` plugin binaries
```

**Plugins** ([ADR 0009](decisions/0009-plugins-as-processes.md),
[plugins.md](plugins.md)): an adapter can also run as a separate process
(`tablecli-<name>`), speaking JSON lines over stdin/stdout. At startup the
registry adds plugins found in `$TABLECLI_PLUGIN_PATH`, `<config>/plugins` and
next to the binary. `tablecli_plugin::host::PluginAdapter` implements `Adapter`,
so the rest of the app can't tell a plugin from a built-in. DuckDB and ODBC
are plugins: the DuckDB plugin is in the release downloads; the ODBC one is
not (it links unixODBC, which most systems lack) and is built by whoever
wants it (`--features odbc-plugin`, see [usage](usage.md#odbc)).

**Dependency rule.** `tablecli-core` depends on no driver and no UI crate.
Adapters depend on core plus their driver. Only the binary knows about ratatui.
This layering is enforced by the Cargo graph instead of a linter.

## Core concepts (`tablecli-core`)

### Adapter and Connection

```rust
#[async_trait]
pub trait Adapter: Send + Sync + 'static {
    fn info(&self) -> &'static AdapterInfo;     // id, name, dialect, capabilities
    fn options(&self) -> &'static [OptionSpec]; // declarative connection form
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> { None }
    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>>;
    // with defaults: describe(), preview_sql()
}

#[async_trait]
pub trait Connection: Send + Sync {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary>;
    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>>;
    fn canceller(&self) -> Option<Canceller>;
    // optional, with defaults: ddl(), plan(), dashboard(), transport(), close()
}
```

- **`AdapterInfo`** is static metadata: `id` (`"sqlite"`), display name, URL
  schemes, whether the target is file-based, the SQL `Dialect` (quoting, statement
  splitting, `LIMIT n` or SQL Server's `TOP n`) and `Capabilities` flags
  (cancel, DDL lookup, transactions). The UI reads capabilities instead of
  probing.
- **`OptionSpec`** declares each connection field: key, label, kind (`Text`,
  `Port`, `Path`, `Bool`, `Select`, `Secret`), required, default, placeholder and
  help. The connection form, URL parsing, validation and secret routing all derive
  from it. `Secret` fields are never written to the profile file.
- **`ConnectConfig`** is what the adapter receives: option values with secrets
  already resolved from the keychain. Adapters convert it into their own typed
  config struct immediately, so invalid input fails at the edge with a clear error.

### Streaming results: `RowSink`

`execute` pushes results into a `RowSink` rather than returning a materialised
result. The sink:

- receives column metadata first (`set_columns`); columns first seen in a
  later row (documents that differ) follow with `add_columns`, and a field
  a row doesn't have is `Value::Absent` ([ADR 0023](decisions/0023-rows-that-differ.md)),
- buffers rows into batches (default 512) and sends them over a bounded channel,
- enforces the row limit with a `limit + 1` probe and reports truncation,
- returns `ControlFlow::Break` when the limit is hit or the consumer is gone, so
  adapters stop fetching early,
- stops at a memory cap per result (`--max-result-mb`).

`RowSink::push(row).await` serves async drivers; `into_blocking()` gives a
`BlockingRowSink` with a synchronous `push` for drivers on their own
threads. The summary of a statement (rows, truncation) exists only as the
return value of `finish`, so an adapter can't forget to flush. The UI
receives `ResultEvent::{Columns, ColumnsAdded, Rows, Message}` and renders progressively;
the end of a statement, or its error, is what `execute` returns. A
`Message` is what the server said while the statement ran (a notice, a
warning), sent with `RowSink::message` after the rows pushed before it, so
it arrives in order; a statement keeps the first 1,000, and the summary
counts the rest. The app shows them under a statement's outcome, or as a
page after its rows; headless mode writes them to stderr.

### Sync drivers: `BlockingConnection`

SQLite and DuckDB have blocking, `!Sync` APIs. Rather than every adapter
reinventing thread plumbing, core provides a `BlockingConnection` trait
(`&mut self`, synchronous) and `spawn_blocking_connection(conn)`, which owns the
connection on a dedicated OS thread and exposes it as an async `Connection`
through a command channel. A sync adapter only writes ordinary blocking code.

### Values

```rust
pub enum Value {
    Null, Bool(bool), Int(i64), UInt(u64), Float(f64),
    Decimal(Box<str>), Text(Box<str>), Bytes(Box<[u8]>),
    Date(Box<str>), Time(Box<str>), Timestamp(Box<str>), TimestampTz(Box<str>),
    Interval(Box<str>), Uuid(Box<str>), Json(Box<str>),
    List(Box<[Value]>), Other(Box<str>),
}
```

Values keep their *kind* (for alignment, styling, export and future editing)
without pulling in date/decimal crates; temporal and decimal values arrive already
formatted by the driver. Boxed slices instead of `String`/`Vec` keep a value at
24 bytes, which matters with a million of them in a grid. See [ADR 0004](decisions/0004-value-representation.md).

### Catalog

The catalog is a lazily-loaded tree. Each node is a `CatalogEntry { name, kind,
detail, has_children, open }` (`open`: opened when its parent first loads,
such as the database a connection was made to) and is addressed by an `ObjectPath` — a list of
`(ObjectKind, name)` segments such as `[Database "main", Table "users", Column
"id"]`. The UI asks `children(path)` when a node expands. Paths are stable, so
expanded state and cached nodes survive refreshes. `ObjectKind` covers relational
objects (database, schema, table, view, column, index, function, sequence...) plus
`Collection`/`Other` for non-relational stores such as DynamoDB.

### Statement splitting and tokens

`split_statements(sql, dialect)` is a small hand-written lexer that respects
quotes, identifiers, `--` and `/* */` comments, Postgres `$tag$` bodies, SQL
Server `GO` batches, and the `BEGIN … END` body of a trigger, procedure or
function. It returns byte ranges, so the editor can run "the statement under
the cursor". `tokenize(sql, dialect)` classifies every byte (keyword, type,
function, string, number, comment, parameter...) for syntax highlighting. The
two are separate passes over the same helper functions; a test holds them to
the same answers on where strings, comments and statements end.

### Dialects and what core knows about SQL

`Dialect` is a closed enum (`Ansi`, `Postgres`, `MySql`, `Sqlite`, `DuckDb`,
`SqlServer`, `ClickHouse`). Besides lexing and quoting, core holds what the application
needs to ask a SQL database about itself, per dialect: the queries behind the
table structure view (`structure.rs`), and the read-only and destructive
statement checks (`guard.rs`), and the statements that browse a relation
(`browse.rs`: `Dialect::browser()` returns a `Browser` that writes the
statement to open, filter, sort, load more, count and estimate, ADR 0025;
`MongoDb` answers with shell statements, from `mongo.rs`), and the
editor's completion where a dialect has words of its own
(`complete.rs`: `Dialect::completer()` reads the text before the cursor
and says which words and which of the catalog's names go there; the SQL
dialects have none and the binary completes them with keywords and the
catalog's relations and columns). The binary
branches on the dialect for importing, editing and `EXPLAIN`. So an adapter for a database that
speaks one of these dialects is one crate, one feature and one registry line;
a new SQL dialect also means a new `Dialect` variant and its branches in
those places.

### Other helpers

- `ServerUrl::parse` — `scheme://user:pass@host:port/db?k=v` for server adapters.
- `temporal` — date/time/interval formatting without a date-time crate.

## Store (`tablecli-store`)

- **Profiles** live in `connections.toml` in the config directory
  (`$TABLECLI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/tablecli`, else
  `~/.config/tablecli`; `%APPDATA%\tablecli` on Windows). Files are versioned and
  written atomically (temp file + rename) with `0600` permissions. A save
  applies its one change to the file as it is on disk, under a lock (the
  folder on Unix), so other instances' changes are kept; a file that
  doesn't parse is never overwritten.
- **Secrets** go through a `SecretStore` trait. `OsKeyringStore` uses the
  macOS Keychain, the Windows Credential Manager, and on Linux the Secret
  Service or, on a headless machine, the kernel keyring (service `tablecli`,
  account `<profile id>/<option key>`). A memory store is the fallback. A
  profile can name a `password_command` instead, and then nothing is stored.
  See [ADR 0005](decisions/0005-secrets-in-os-keychain.md).
- **State** lives in `state.db`, a SQLite database in the state directory
  (`~/.local/state/tablecli`), versioned with `PRAGMA user_version`: query
  history and pins, recent connections, saved tabs, saved queries, hidden
  columns and column order, the cached catalog, and which projects are
  trusted. The directory and its files are readable by the user only.
  Configuration stays in TOML. See [ADR 0008](decisions/0008-state-in-sqlite.md).
- **Projects.** A `.tablecli/` folder in a repository holds connections and
  queries shared through git. Its connections can run commands, so they are
  used only once the user has trusted that folder and that exact file
  content ([ADR 0017](decisions/0017-project-trust.md)).

## Binary (`tablecli`)

- **Registry.** `adapters()` returns a `&'static [&'static dyn Adapter]` assembled
  from Cargo features (`sqlite`, `postgres`, `mysql`, `clickhouse`,
  `dynamodb`, `sqlserver`, `duckdb`), plus the plugins found at start-up.
  Adding an adapter for a dialect core already knows means adding one
  crate, one feature and one line.
- **Runtime.** A small multi-threaded Tokio runtime. The UI loop draws a
  frame, then `select!`s over terminal events, messages from background
  tasks (a burst is taken in one go), a tick while something is running, and
  a timer that saves the tabs. Every turn of the loop draws, so cost per
  frame matters more than the number of frames: the grid and the catalog
  draw only what is visible.
- **One `App`, messages from tasks.** `App` owns all state. Input goes to
  `App::on_key` and `App::on_mouse`, which handle it by pane and overlay and
  change the state directly. Everything that can be done by name (the
  command palette, the keys menu, custom keymaps, some mouse clicks) is an
  `Action` in `actions.rs`, applied by `App::perform`. Anything slow
  (connecting, queries, catalog loads, exports) runs as a task and reports
  back with a `Msg`, applied in `App::on_msg`; no task touches `App`. `App`
  is large (`app.rs` plus `impl App` blocks in the feature modules), and
  drawing takes `&mut App` because a frame records where things are for the
  mouse.
- **Sessions.** Every saved profile and ad-hoc target is a session with a
  stable id and a catalog root; it connects on first expand. Connection
  management lives in `connections.rs`, the form in `ui/form.rs`.
- **One run at a time on a session.** Tabs on one session share its
  connection. `App::turns` records what has each session's turn (a tab's
  run until its `Finished` message, an import, an export, a plan); a run
  asked for meanwhile waits in `App::queued` and starts, deciding then
  whether it opens a transaction, when the turn is given back
  (`App::release_turn`). Catalog loads don't take a turn
  ([ADR 0003](decisions/0003-async-streaming-execution.md)).
- **Editor highlighting** is an overlay: `ratatui-textarea` renders, then the
  visible cells' foreground colours are patched from `tokenize`. The tokens
  are kept and made again only when the text or the dialect changes (the
  widget is private to `Editor`; `textarea_mut` counts as a change, moving
  the cursor doesn't), and then only down to the last visible line.
- **Results grid** renders only the visible window and computes column widths from
  a sample, capped, so a million-row result costs the same per frame as ten rows.
- **Results views** (`view.rs`, [ADR 0015](decisions/0015-results-pane-views.md)).
  What the results pane shows is one `View` per tab: the grid, a message
  (`TextView`) or a diagram (`DiagramView`). A non-grid view implements
  `PaneView` (title, scope, render, scrollbars, keys, clicks) and returns
  `Handled::Do(Action)` instead of touching `App`; scrolling goes through
  the shared `Scroll`. A run's pages are the tab's result sets plus, when a
  statement fails after rows, its error; they and the main tab bar are
  drawn by one component, `ui/tabstrip.rs`. A view that can be rebuilt
  after a restart (a diagram, a browsed table) saves a `SavedView` as JSON
  in the tab's `view` column of `state.db`.
- **Files and S3** ([ADR 0016](decisions/0016-files-and-s3-sources.md)). The
  DuckDB plugin serves a second adapter, Files: a folder or an S3 bucket
  whose catalog lists folders and data files. A file is an
  `ObjectKind::File` named by its location, which `qualified_name` turns
  into a string literal, so preview, browse and structure work unchanged;
  an in-memory DuckDB reads it. S3 is listed with the AWS SDK, whose
  resolved credentials are handed to DuckDB as a secret.
- **ER diagrams.** `tablecli_core::erd` reads a database's tables into a
  `Diagram`, writes it as Mermaid, and reads Mermaid `erDiagram` text back
  (`erd::parse`); `erd/draw.rs` in the binary lays it out as boxes and lines.
- **Charts** (`chart.rs`, `ui/chart.rs`). A result set's chart is a field
  of its `Results` (each page its own), not a `View`: `chart::guess` picks
  what to draw from the columns without drawing anything, and the numbers
  are read again only when the result's version (bumped as rows arrive,
  on a sort, a filter, an edit) or the choices change. While shown, the
  chart is the pane's `PaneView` (`Tab::pane` returns it), drawn under the
  grid's title; the next run of the tab keeps it when the columns match.
- **Dashboard** (`dashboard.rs`, `ui/dashboard.rs`,
  [ADR 0020](decisions/0020-dashboard.md)). `Connection::dashboard()`
  returns pages as data (`tablecli_core::dashboard`: figures, rows,
  actions, notes); the app shows them in a tab per connection, the pages
  in the results pane's strip. A rows page's rows are a `Results` the tab
  hands out as its result set, so it is the grid. On a server the pages
  run on a second connection, opened from the session's settings as they
  were used (`tunnel::Again`: same tunnel, same secrets) and closed with
  the tab. Pages ask the server when shown or refreshed; the repeat and
  the second reading of a rate are deadlines the event loop waits for
  (`App::dashboard_due`), not tasks, so a tab behind sends nothing.
- **Transport.** A connection reports how its traffic is protected
  (`Connection::transport`), and the application warns once about a remote
  connection that isn't encrypted or verified
  ([ADR 0018](decisions/0018-transport-security-defaults.md)).
- **Terminal hygiene.** Draws to stderr, restores the terminal from a panic hook,
  ignores key-release events.
- **Processes it starts.** An `ssh` tunnel or a before-connect command
  (`tunnel.rs`) runs, on Unix, in a process group of its own and is stopped
  as a group (`SIGTERM`, then `SIGKILL`): when its connection is dropped,
  on exit, and from the panic hook, since a release build aborts on a
  panic and drops nothing.
