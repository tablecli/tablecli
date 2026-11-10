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

## Roadmap: another terminal SQL IDE parity

The aim is a lighter, faster, sturdier alternative to
a terminal SQL IDE, so feature parity matters. In priority
order (from a gap analysis against another terminal SQL IDE 2.17, 2026-11: the full table
is in [research/feature-checklist.md](../research/feature-checklist.md), its
keys in [research/modeless-keymap.md](../research/modeless-keymap.md)):

1. **One result tab per statement** when a script runs several (today only
   the last result set is shown).
2. **Export** results to CSV, TSV, JSON/JSONL, Parquet, streamed rather than
   from memory.
3. **Range selection** in results (shift+move, drag, select all) and copy as
   TSV, then CSV/Markdown.
4. **Editor basics:** find / find next, go to line, toggle comment,
   indent/dedent.
5. **Files:** open/save `.sql` files; edit the buffer in `$EDITOR`.
6. **Configurable keymaps** (TOML, named actions on top of the `actions.rs`
   registry), with an opt-in **"another terminal SQL IDE keys" preset** (off by default).
   The preset needs a modeless editor (another terminal SQL IDE has no NORMAL mode) and
   gives up some terminal editing keys (`Ctrl+W`, `Ctrl+U`, `Ctrl+A`,
   `Ctrl+K`) that tablecli's default keys deliberately leave alone.
7. **Transactions:** Auto/Manual mode indicator, commit/rollback, as an
   adapter capability.
8. **SQL formatting.**
9. **Catalog actions menu** defined by each adapter (describe, count, drop…),
   and copy name.
10. **Production safety:** `--read-only`, query timeout, SSH tunnels.

Also: zoom one pane, jump to column by name, a Files tab for DuckDB,
autocomplete that knows CTEs and aliases, a headless mode for scripts.

### Planned

- **Coloured JSON** in the cell viewer (keys, strings, numbers,
  booleans/null, punctuation in theme colours, both themes), built on the
  existing pretty-printer in `ui/json.rs` with a small tokenizer: a few dozen
  lines, so no dependency (`syntect` would add megabytes for one language).
  Then a JSON tree (fold/unfold) in the viewer.

## Backlog (not scheduled)

- **More adapters:** SQL Server, ClickHouse, Redis, MongoDB,
  libSQL/Turso, Cloudflare D1, BigQuery, Snowflake, Trino, ODBC/ADBC bridges.
- **Editor:** external `$EDITOR`, formatting.
- **Results:** sort, filter, cell viewer with JSON tree, copy as CSV/Markdown,
  export to CSV/JSON/Parquet, multiple result tabs.
- **Customisation:** more `settings.toml` keys, more themes (keymaps: see the roadmap above).
- **Connections:** Docker discovery (find databases in running containers
  and connect over their network), env-var interpolation.
- **Catalog:** on-disk cache per connection, fuzzy search, context menu actions,
  Postgres: browse other databases on the same server.
- **Postgres:** server-side cursors/bounded portals so hitting the row limit
  stops the server from sending more rows; show `timestamptz` in the session
  time zone.
- **Distribution:** Homebrew tap token, crates.io, Scoop/AUR once public.
