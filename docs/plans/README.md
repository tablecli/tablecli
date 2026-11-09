# Plans

Each milestone has a plan with a goal, scope, steps and a definition of done.
Plans are executed in order; a plan's status is updated when it ships. Work
outside the current plan goes into the backlog below, not into the code.

| # | Plan | Status |
|---|---|---|
| [01](01-foundation-and-core.md) | Foundation: workspace, core types, adapter API | Done |
| [02](02-sqlite-adapter.md) | SQLite adapter (reference implementation) | Done |
| [03](03-tui-shell.md) | TUI shell: layout, focus, editor, results grid | Done |
| [04](04-catalog.md) | Data catalog: lazy tree, preview, DDL | Done |
| [05](05-postgres-adapter.md) | Postgres adapter | Done |
| [06](06-duckdb-adapter.md) | DuckDB adapter | Done |
| [07](07-mysql-adapter.md) | MySQL / MariaDB adapter | Done |
| [08](08-saved-connections.md) | Saved connections, connection form, macOS Keychain | Done |
| [09](09-execution-polish.md) | Cancellation, multiple statements, history, release build | Done |

## Milestone 2

Keyboard-first UX, tabs that survive restarts, more platforms and adapters:
see [milestone-2.md](milestone-2.md) for the task list and status.

## Milestone 3

Feedback round — terminal-safe keys, mouse in results, scrollbars, resizable
panes, form dropdowns, smarter autocomplete, headless Linux secrets, memory
caps: see [milestone-3.md](milestone-3.md).

## Milestone 4

Distribution: release binaries, installers, Homebrew tap, crates.io: see
[milestone-4.md](milestone-4.md).

## Milestone 5

Robustness and polish before going public: crash reports, logging, paths,
light terminals, release checklist: see [milestone-5.md](milestone-5.md).

## Milestone 6

Plugins: external adapters as processes, DuckDB shipped as a plugin, ODBC:
see [milestone-6.md](milestone-6.md).

## Backlog (not scheduled)

- **More adapters:** SQL Server, ClickHouse, Redis, MongoDB,
  libSQL/Turso, Cloudflare D1, BigQuery, Snowflake, Trino, ODBC/ADBC bridges.
- **Editor:** external `$EDITOR`, formatting.
- **Results:** sort, filter, cell viewer with JSON tree, copy as CSV/Markdown,
  export to CSV/JSON/Parquet, multiple result tabs.
- **Customisation:** `settings.toml`, keymaps (named actions), themes.
- **Connections:** SSH tunnels, `password_command`, URL-only connections, Docker
  discovery, env-var interpolation.
- **Catalog:** on-disk cache per connection, fuzzy search, context menu actions,
  Postgres: browse other databases on the same server.
- **Postgres:** server-side cursors/bounded portals so hitting the row limit
  stops the server from sending more rows; show `timestamptz` in the session
  time zone.
- **Distribution:** CI (macOS/Linux/Windows), release binaries, Homebrew tap,
  `cargo install`.
