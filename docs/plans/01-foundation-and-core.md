# 01 — Foundation and core types

**Goal:** a building Cargo workspace whose `tablecli-core` crate defines the full
adapter contract, so adapters and the UI can be written against it.

## Scope
- Workspace manifest, shared lints, release profile tuned for size.
- `tablecli-core`:
  - `Value`, `Column`, `ExecSummary`
  - `OptionSpec` / `OptionKind` / `OptionValues` / `ConnectConfig`
  - `AdapterInfo`, `Capabilities`, `Dialect`
  - `Adapter` and `Connection` traits (`async-trait`)
  - `RowSink` + `ResultEvent` channel, `limit + 1` truncation
  - `BlockingConnection` + `spawn_blocking_connection`
  - `Canceller`
  - `ObjectPath`, `ObjectKind`, `CatalogEntry`
  - `split_statements` for standard, Postgres, MySQL and SQLite dialects
  - `Error` (thiserror) with connection / query / config / cancelled variants
- Unit tests for the splitter, the sink and the blocking bridge.

## Done when
`cargo test --workspace` and `cargo clippy --workspace -- -D warnings` pass.
