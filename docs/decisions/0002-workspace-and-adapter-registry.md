# 0002 — Cargo workspace, one crate per adapter, compile-time registry

- **Status:** Accepted (2026-11-09)

## Context
Writing a new adapter must be easy, and supporting many databases must not make
every build pull in every driver. another terminal SQL IDE discovers adapters at runtime via
Python entry points; other tools imports provider packages and installs drivers on demand.

## Decision
- `tablecli-core` holds the traits and domain types and has no driver or UI deps.
- Each adapter is its own crate under `crates/adapters/`, depending only on core
  and its driver.
- The binary enables adapters with Cargo features and registers them in a static
  list. Default features: `sqlite`, `postgres`, `duckdb`, `mysql`.
- Embedded engines are compiled in (`rusqlite/bundled`, `duckdb/bundled`) so the
  binary does not depend on system libraries.

## Alternatives
- **Dynamic plugins (`.so`/`.dylib`, `abi_stable`):** no stable Rust ABI, fragile
  across compiler versions, complicates distribution and code signing. Revisit only
  if third parties need out-of-tree adapters.
- **One crate with feature-gated modules:** simpler to start with, but adapter
  dependencies and compile times bleed into each other, and the "copy this crate"
  template for new adapters is less clear.
- **ODBC/ADBC as the only driver layer:** broad coverage but requires native driver
  managers to be installed, which defeats portability. It may become *one* adapter.

## Consequences
- Users can build a slimmer binary: `--no-default-features --features sqlite`.
- DuckDB's bundled build adds minutes to a clean build and tens of MB to the
  binary; it stays a default feature because it is a headline use case, but can be
  disabled.
