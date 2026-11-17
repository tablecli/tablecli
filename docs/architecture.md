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
  adapters/
    tablecli-sqlite/    # one crate per adapter, each depending only on core
    tablecli-postgres/
    tablecli-duckdb/
    tablecli-mysql/
  tablecli/             # the binary: TUI, CLI, adapter registry (built-ins + plugins),
                        # and the `tablecli-duckdb` plugin binary
```

**Plugins** ([ADR 0009](decisions/0009-plugins-as-processes.md),
[plugins.md](plugins.md)): an adapter can also run as a separate process
(`tablecli-<name>`), speaking JSON lines over stdin/stdout. At startup the
registry adds plugins found in `$TABLECLI_PLUGIN_PATH`, `<config>/plugins` and
next to the binary. `tablecli_plugin::host::PluginAdapter` implements `Adapter`,
so the rest of the app can't tell a plugin from a built-in. DuckDB ships this
way.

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
    fn parse_url(&self, url: &str) -> Option<OptionValues> { None }
    async fn connect(&self, cfg: &ConnectConfig) -> Result<Box<dyn Connection>>;
}

#[async_trait]
pub trait Connection: Send + Sync {
    async fn execute(&self, sql: &str, sink: RowSink) -> Result<ExecSummary>;
    async fn children(&self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>>;
    fn canceller(&self) -> Option<Canceller>;
    // optional, with defaults: ddl(), plan(), preview_sql(), close()
}
```

- **`AdapterInfo`** is static metadata: `id` (`"sqlite"`), display name, URL
  schemes, whether the target is file-based, the SQL `Dialect` (quoting, statement
  splitting, `LIMIT n` or SQL Server's `TOP n`) and `Capabilities` flags (cancel, multiple databases, schemas,
  transactions, DDL lookup). The UI reads capabilities instead of probing.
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

- receives column metadata first (`set_columns`),
- buffers rows into batches (default 512) and sends them over a bounded channel,
- enforces the row limit with a `limit + 1` probe and reports truncation,
- returns `ControlFlow::Break` when the limit is hit or the consumer is gone, so
  adapters stop fetching early.

It offers both `push(row).await` (async drivers) and `push_blocking(row)` (sync
drivers on their own threads). The UI receives `ResultEvent::{Columns, Rows, Done,
Error}` messages and renders progressively.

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
    Decimal(String), Text(String), Bytes(Vec<u8>),
    Date(String), Time(String), Timestamp(String), TimestampTz(String),
    Interval(String), Uuid(String), Json(String),
    List(Vec<Value>), Other(String),
}
```

Values keep their *kind* (for alignment, styling, export and future editing)
without pulling in date/decimal crates; temporal and decimal values arrive already
formatted by the driver. See [ADR 0004](decisions/0004-value-representation.md).

### Catalog

The catalog is a lazily-loaded tree. Each node is a `CatalogEntry { name, kind,
detail, has_children }` and is addressed by an `ObjectPath` — a list of
`(ObjectKind, name)` segments such as `[Database "main", Table "users", Column
"id"]`. The UI asks `children(path)` when a node expands. Paths are stable, so
expanded state and cached nodes survive refreshes. `ObjectKind` covers relational
objects (database, schema, table, view, column, index, function, sequence...) plus
`Collection`/`Other` for non-relational stores such as DynamoDB.

### Statement splitting and tokens

`split_statements(sql, dialect)` is a small hand-written lexer that respects
quotes, identifiers, `--` and `/* */` comments, and Postgres `$tag$` bodies. It
returns byte ranges, so the editor can run "the statement under the cursor".
`tokenize(sql, dialect)` shares those rules and classifies every byte
(keyword, type, function, string, number, comment, parameter...) for syntax
highlighting.

### Other helpers

- `ServerUrl::parse` — `scheme://user:pass@host:port/db?k=v` for server adapters.
- `temporal` — date/time/interval formatting without a date-time crate.

## Store (`tablecli-store`)

- **Profiles** live in `connections.toml` in the config directory
  (`$TABLECLI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/tablecli`, else
  `~/.config/tablecli`; `%APPDATA%\tablecli` on Windows). Files are versioned and
  written atomically (temp file + rename) with `0600` permissions.
- **Secrets** go through a `SecretStore` trait. The macOS implementation uses the
  login Keychain (service `tablecli`, account `<profile id>/<option key>`). A
  memory store is the fallback. Windows/Linux stores slot in behind the same trait.
  See [ADR 0005](decisions/0005-secrets-in-os-keychain.md).
- **State** (query history now; caches and session state later) lives in
  `state.db`, a SQLite database in the state directory
  (`~/.local/state/tablecli`), versioned with `PRAGMA user_version`.
  Configuration stays in TOML. See [ADR 0008](decisions/0008-state-in-sqlite.md).

## Binary (`tablecli`)

- **Registry.** `adapters()` returns a `&'static [&'static dyn Adapter]` assembled
  from Cargo features (`sqlite`, `postgres`, `duckdb`, `mysql`). Adding an adapter
  means adding one crate, one feature and one line.
- **Runtime.** A small multi-threaded Tokio runtime. The UI loop `select!`s over
  terminal events, app messages from background tasks and a render tick; the screen
  redraws only when state changed.
- **Elm-style updates.** Components (`Catalog`, `Editor`, `Results`, overlays)
  turn key events into `Action`s; `App::update` applies them and spawns tasks;
  task results come back as `Msg`s. No component mutates another directly.
- **Sessions.** Every saved profile and ad-hoc target is a session with a
  stable id and a catalog root; it connects on first expand. Connection
  management lives in `connections.rs`, the form in `ui/form.rs`.
- **Editor highlighting** is an overlay: `ratatui-textarea` renders, then the
  visible cells' foreground colours are patched from `tokenize`.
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
- **Terminal hygiene.** Draws to stderr, restores the terminal from a panic hook,
  ignores key-release events.
