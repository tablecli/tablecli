# Adding an adapter

An adapter teaches tablecli to talk to one kind of database. It is a small crate
that implements two traits from `tablecli-core`. The SQLite adapter
(`crates/adapters/tablecli-sqlite`) is the reference implementation — copy it.

## 1. Create the crate

```
crates/adapters/tablecli-<name>/
  Cargo.toml        # depends on tablecli-core + the driver, nothing else
  src/lib.rs
  tests/<name>.rs   # integration tests
```

Add the crate to `[workspace.dependencies]` in the root `Cargo.toml`. The
workspace picks up members under `crates/adapters/*` automatically.

## 2. Describe the adapter

```rust
#[derive(Debug, Clone, Copy, Default)]
pub struct MyAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "mydb",                       // used in profiles and on the CLI
    name: "MyDB",
    dialect: Dialect::Ansi,           // quoting + statement splitting
    capabilities: Capabilities { cancel: true, ddl: false, ..Capabilities::default() },
    url_schemes: &["mydb"],
    file_extensions: &[],
};

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new("host", "Host", OptionKind::Text).default("localhost"),
    OptionSpec::new("port", "Port", OptionKind::Port).default("1234"),
    OptionSpec::new("user", "User", OptionKind::Text).required(),
    OptionSpec::new("password", "Password", OptionKind::Secret),
];
```

Options drive the connection form, validation and secret storage. Anything
marked `OptionKind::Secret` goes to the OS keychain and is never written to disk.

A server reached over TCP should name its options `host` and `port`
(`OptionKind::Port`): the app then offers an SSH tunnel and a
before-connect command for it, and connects the adapter to `127.0.0.1`
and the forwarded port. A driver that would otherwise follow the server
to other hosts (a replica set's members) should connect to the one host
it is given in that case.

## 3. Implement `Adapter`

```rust
#[async_trait]
impl Adapter for MyAdapter {
    fn info(&self) -> &'static AdapterInfo { &INFO }
    fn options(&self) -> &'static [OptionSpec] { OPTIONS }

    // Optional: accept URLs / paths on the command line.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> { ... }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let host = config.require("host")?;
        let port: u16 = config.parse("port")?.unwrap_or(1234);
        let password = config.secret_str("password");
        ...
    }
}
```

`ConnectConfig::new` has already applied defaults and validated values against
your specs before `connect` runs.

## 4. Implement the connection

Pick one:

- **Async driver** (tokio-based): implement `Connection` directly.
- **Blocking driver**: implement `BlockingConnection` (plain `&mut self`
  synchronous methods) and return
  `spawn_blocking_connection("mydb", move || MyConn::open(..)).await`.
  The connection lives on its own thread and need not be `Send`.

### `execute(sql, sink)`

`sql` is always a single statement (the UI splits the buffer).

```rust
sink.set_columns(columns);           // only if the statement returns rows
for row in driver_rows {
    if sink.push(values).await.is_break() {   // limit reached / user went away
        break;                                // stop fetching!
    }
}
Ok(sink.finish(rows_affected).await)  // the only way to build ExecSummary
```

Decide "returns rows" from the driver's column metadata, never by parsing the
SQL. A source whose rows differ (documents, items) declares the fields it
has seen so far, adds the ones a later row brings with
`sink.add_columns(…).await` before pushing that row, and gives a field a
row doesn't have as `Value::Absent`, not `Value::Null`. Map driver errors with `Error::query(e)` and cancellation to
`Error::Cancelled`.

Messages the server sends while the statement runs (notices, warnings, the
lines of a verbose command) go to `sink.message(Message::new(severity,
text)).await`, in the order they came between the rows; the severity is
the database's own word for it. The sink keeps the first 1,000 of a
statement (`MAX_MESSAGES`, at most `MAX_MESSAGE_BYTES` of text) and counts
the rest in `ExecSummary::messages_dropped`; an adapter that has to buffer
them itself bounds its buffer the same way (`MessageBudget`, which also
cuts a message too long for what is left) and adds what it dropped with
`sink.messages_dropped(n)`. Messages are shown to the user, never parsed.

### Values

Convert driver values to `tablecli_core::Value`. Use the most specific variant:
`Int`/`UInt`/`Float` for numbers, `Decimal` for exact numerics (formatted),
`Date`/`Time`/`Timestamp`/`TimestampTz` as ISO strings, `Json`, `Uuid`, `Bytes`,
`List`. Fall back to `Other(String)` rather than failing, holding the
database's own text form of the value (have the server write it if the
driver only gives bytes); bytes that aren't text are never shown as text,
and only a binary type is `Bytes`.

### `children(path)`

Return the catalog children of `path`. Match on the segments:

```rust
match parent.segments() {
    [] => list_databases_or_schemas(),
    [db] if db.kind == ObjectKind::Database => list_relations(&db.name),
    [db, rel] if rel.kind.is_relation() => list_columns(&db.name, &rel.name),
    _ => Ok(vec![]),
}
```

Use `CatalogEntry::branch` for expandable nodes and `CatalogEntry::leaf` for
leaves, with `.with_detail(..)` for dimmed extras like column types. Use
`ObjectKind::Folder` to group (e.g. "Indexes"). Always bind names as query
parameters or quote them with `Dialect::quote_ident` — never interpolate raw.

### Optional

- `ddl(path)`: definition text; set `capabilities.ddl = true`.
- Set `capabilities.diagram = true` when the catalog's tables have keys
  that `structure::table_info` reads in your dialect (the structure page
  shows them): the app then adds a Diagram row under the connection
  (after Dashboard), a diagram entry in the actions menus and `:erd`.
  Leave it off for sources whose objects aren't tables with keys
  (key-value stores, data files); don't return a first-level
  `ObjectKind::Other` entry named `Diagram`.
- `canceller()`: a `Canceller` that interrupts the running statement; set
  `capabilities.cancel = true`.
- Set `capabilities.transactions = true` when every statement of a
  connection runs on one session that understands `BEGIN`, `COMMIT` and
  `ROLLBACK`: the app then offers manual-commit mode and wraps imports and
  edits in a transaction.
- `transaction_open()`: whether a transaction is open after the last
  statement, as the session said (keep it in a `TransactionFlag` while the
  statement runs; it must not ask the server when called). The app believes
  it over the text of the statements, so a transaction the server ended on
  its own (DDL, a cancel, an error) is no longer shown as open. Leave the
  default (`None`) if the driver can't tell; the text then decides.
- `plan(sql, analyze)`: the query plan as documents in the database's own
  format, only when it can't come from one `EXPLAIN` statement (SQL Server's
  showplan XML); the app then needs a reader for that format in
  `crates/tablecli/src/explain`.
- `Adapter::preview_sql` / `describe`: override if the dialect defaults don't fit.
- `dashboard()`: the pages of the connection's dashboard
  (`tablecli_core::dashboard`, [ADR 0020](decisions/0020-dashboard.md)),
  written for the server it reaches: look at its version and at what is
  installed, and return a `Page::note` saying how to get what a page
  needs rather than a query that fails. A page is figures read from one
  row (`Page::figures`, each `Figure` with a unit, an optional column
  holding its maximum, `.counter()` for a value shown as a rate), rows
  for the grid (`Page::rows`, with `.action(label, about, statement,
  writes)`: `{column}` in the statement takes the row's value as a
  literal), maintenance actions (`Page::actions` with `Maintenance::new(name,
  about, locks, statement)`: say what it does and what it locks in plain
  words, use the verbose form so the server says what it did, mark one
  that can't run in a transaction `.outside_transaction()`; `.for_table()`,
  `.for_materialized_view()` or `.for_dictionary()` puts it in that
  object's catalog menu with `{object}` replaced by its quoted name
  (`{object_text}`, `{name_text}`, `{database_text}`: string literals of
  that name, its own name and its database's), `.only_if(sql)` offers it
  only when a query says so, `.choices(sql)` once for each row of a query
  (`{choice}` in the statement takes the row's first value as a literal,
  its last is shown after the name: a partition to drop); the database's
  own are listed on the page, which
  should name the database), or a note. Every query must pass
  `read_only_violation` as it is (test it). Set `capabilities.dashboard`
  to `DashboardSupport::OwnConnection` for a server (the app opens a
  second connection, so the dashboard answers during a long query) or
  `SameConnection` for a file database. The app adds a Dashboard row
  first under the connection in the catalog; don't return a first-level
  `ObjectKind::Other` entry named `Dashboard`.

  Learned from MySQL, SQLite and DuckDB: ask what `dashboard()` needs on
  a session that doesn't run the user's statements (with the tab's
  connection as the fallback, it may be theirs), and probe a privilege by
  reading what needs it (a `SELECT … LIMIT 1` of the table; `LIMIT 0` can
  skip the check) rather than parsing grants, which roles complicate. A
  blocking driver answers in `BlockingConnection::dashboard`, on its
  worker thread. Mark `.outside_transaction()` also an action the
  database accepts in a transaction but commits it first (MySQL's table
  maintenance), and check each mark by running the statement in one.

## 5. Register it

In `crates/tablecli/Cargo.toml` add an optional dependency and a feature, and add
the feature to `default` if it should ship by default:

```toml
[features]
mydb = ["dep:tablecli-mydb"]
```

In `crates/tablecli/src/registry.rs` add one line:

```rust
#[cfg(feature = "mydb")]
&tablecli_mydb::MyAdapter,
```

and, if it has URL schemes or file extensions, its entry in `KNOWN` in
the same file, so that a build without it says which adapter a target
needs.

### …or ship it as a plugin

Heavy or unusual drivers (big native libraries, system dependencies) are
better shipped as a plugin, so the main binary stays small. Add a binary that
serves the adapter (see `crates/tablecli/src/bin/tablecli-duckdb.rs`):

```rust
fn main() -> std::process::ExitCode {
    tablecli_plugin::server::main(&tablecli_mydb::MyAdapter)
}
```

Name it `tablecli-mydb` and install it next to `tablecli`. Adapters in other
languages implement the protocol directly: see [plugins.md](plugins.md).

Two adapters ship this way: DuckDB (`tablecli-duckdb`, which also serves
Files; the engine is about 45 MB of C++) and MongoDB (`tablecli-mongodb`,
reads only for now; the driver would add 2.7 MB to `tablecli`, ADR 0021).
Each has two features: `<name>-plugin`, in `default`, builds the plugin
binary (with `required-features` on its `[[bin]]`), and `<name>` builds the
adapter into `tablecli` instead. To put a plugin in the release archives,
the installers and the Homebrew formula, add its binary to
`[package.metadata.dist] binaries` in the same `Cargo.toml`; `dist plan`
lists what each archive holds.

## 6. Test it

- Unit tests for target parsing and value conversion.
- Integration tests for execute (types, truncation, DML), catalog, DDL and
  cancellation. Embedded databases run in memory; servers come from
  `tablecli-testdb` (a container when Docker is running, or a
  `TABLECLI_TEST_<NAME>_URL` env var); add a function there for a new server.
- Never commit real hostnames or credentials (the repository is public).

## 7. Document it

Add a CHANGELOG entry explaining the driver choice and any non-obvious mapping
decisions; add an ADR if there was a real trade-off.
