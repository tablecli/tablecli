# Changelog

Every change and every decision is recorded here, newest first, with the reason
behind it. Larger decisions link to a record in [`docs/decisions/`](docs/decisions/).
Format loosely follows [Keep a Changelog](https://keepachangelog.com); versions
follow [SemVer](https://semver.org) once releases start.

## [Unreleased]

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
- **Small `Capabilities` struct** (`cancel`, `ddl`) instead of another terminal SQL IDE's long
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
  allocation; one declaration feeds forms, validation and secret routing
  (another terminal SQL IDE/other tools idea).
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
- **Cursor → statement rule** copied from another terminal SQL IDE: the statement whose
  terminator is at or after the cursor, else the last one.

### 2026-11-09 — Project start

- **Studied another terminal SQL IDE, other tools and simple browsers** before writing code; findings and
  what we copy/avoid are in `docs/research/reference-projects.md`.
  *Why:* the goal is to combine their best ideas, so their designs are the input.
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
