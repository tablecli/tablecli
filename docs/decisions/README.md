# Decision records

Short records of decisions with real trade-offs. Each one states the context, the
decision, the alternatives we rejected and the consequences. Smaller decisions are
logged directly in [`CHANGELOG.md`](../../CHANGELOG.md).

New record: copy the format of an existing one, take the next number, link it from
the changelog entry that introduces it. Records are never rewritten after the fact;
a reversed decision gets a new record that supersedes the old one.

| # | Decision | Status |
|---|---|---|
| [0001](0001-rust-ratatui-crossterm.md) | Rust + ratatui + crossterm | Accepted |
| [0002](0002-workspace-and-adapter-registry.md) | Cargo workspace, one crate per adapter, compile-time registry | Accepted |
| [0003](0003-async-streaming-execution.md) | Tokio + streaming `RowSink`; sync drivers on dedicated threads | Accepted |
| [0004](0004-value-representation.md) | Typed `Value` enum without date/decimal crates | Accepted |
| [0005](0005-secrets-in-os-keychain.md) | Secrets only in the OS keychain, keyed by profile id | Accepted |
| [0006](0006-config-location-and-format.md) | TOML profiles in an XDG-style config dir, also on macOS | Accepted |
| [0007](0007-licensing.md) | Dual MIT / Apache-2.0 | Accepted |
| [0008](0008-state-in-sqlite.md) | Application state in SQLite (`state.db`), configuration in TOML | Accepted |
| [0009](0009-plugins-as-processes.md) | External adapters are processes speaking JSON lines; DuckDB ships as a plugin | Accepted |
| [0010](0010-integration-tests-in-containers.md) | Integration tests get real servers from testcontainers; CI is one Linux job | Accepted |
| [0011](0011-clickhouse-over-http.md) | ClickHouse over the HTTP interface, no session | Accepted |
| [0012](0012-sqlserver-driver.md) | SQL Server over TDS with tiberius and rustls; read-only by guard + ApplicationIntent; cancel reopens the session | Accepted; amended by [0019](0019-row-limit-on-the-server.md) |
| [0013](0013-postgres-server-side-cursors.md) | Postgres reads results with a row limit through a server-side cursor | Accepted |
| [0014](0014-erd-layout-engine.md) | The ER diagram is laid out by ascii-dag; MSRV 1.92 | Accepted |
| [0015](0015-results-pane-views.md) | The results pane is one container of views (`View` + `PaneView`), pages in a shared `TabStrip`, tab state in a `view` column | Accepted |
| [0016](0016-files-and-s3-sources.md) | Folders and S3 buckets as sources: listed in the plugin (AWS SDK for S3), read by DuckDB; one credential chain; `httpfs` fetched ahead | Accepted |
| [0017](0017-project-trust.md) | A project's connections are used only once the user trusts that folder with that exact `connections.toml`; recorded in `state.db` | Accepted |
| [0018](0018-transport-security-defaults.md) | Encryption follows each database's own default; connections report their transport and remote ones that aren't encrypted or verified get a warning; MySQL `prefer` falls back only when TLS fails | Accepted |
| [0019](0019-row-limit-on-the-server.md) | A row limit stops the query on MySQL (`sql_select_limit`); SQL Server keeps reading the rest, because `SET ROWCOUNT` changes answers (amends 0012) | Accepted |
| [0020](0020-dashboard.md) | The dashboard: pages as data from the adapter, a connection of its own on a server (same tunnel, same secrets), nothing polled in the background | Accepted |
| [0021](0021-mongodb-as-a-plugin.md) | MongoDB ships as a plugin: its driver adds 2.7 MB (17 %) to the release binary, past the 1.5 MB the plan set | Accepted |
| [0022](0022-mongodb-reads-and-writes.md) | MongoDB statements are reads or writes by their shape, in core's dialect; the lists are core's and the adapter checks the commands it builds against them; anything unknown writes | Accepted |
| [0023](0023-rows-that-differ.md) | Rows that differ: a cell can be absent (not null), a column can join a result after rows were sent (`ColumnsAdded`, `documents` in the plugin protocol) | Accepted |
| [0024](0024-exact-values-for-export.md) | A cell can carry its source's own JSON (`Value::Exact`): MongoDB values that plain JSON would read back as another type export as Extended JSON, shown plainly | Accepted |
| [0025](0025-the-dialect-writes-browsing-statements.md) | The statements that browse a relation (open, filter, sort, more rows, count, estimate) are written by the dialect's `Browser` in core; MongoDB's in the shell's syntax, its filter values typed from the rows shown | Accepted |
| [0026](0026-a-collections-structure.md) | A collection's structure: its fields from a sample counted on the server by an `aggregate` core writes; settings and index descriptions in `TableInfo` as Extended JSON for the page to show; what a privilege refuses is a line, not a failure | Accepted |
| [0027](0027-mongodb-plans.md) | A MongoDB plan is read in the app from the explain reply as one row, both engines' formats, into the plan model as it is; the most time of its own is marked, else the most documents and keys examined | Accepted |
| [0028](0028-movement-keys-are-translated.md) | Movement keys of `[keys]` (`move_down = "n"`) are translated into `h j k l` where keys arrive, by what keys mean there (commands, typing, literal), instead of making every movement an action | Accepted |
