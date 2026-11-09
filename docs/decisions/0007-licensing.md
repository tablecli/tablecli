# 0007 — Dual MIT / Apache-2.0

- **Status:** Accepted (2026-11-09)

## Context
The repository starts private but is meant to become public.

## Decision
Dual-license under MIT or Apache-2.0 at the user's option, the Rust ecosystem
convention. Contributions are accepted under the same terms.

## Consequences
- Compatible with the licenses of our dependencies (MIT/Apache/BSD/Zlib). simple browsers
  is GPLv3, so no code is copied from it — only ideas.
- Bundled engines: SQLite is public domain, DuckDB is MIT.
