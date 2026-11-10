# Feature checklist

Features that complete terminal SQL tools offer, and where tablecli stands
(November 2026). The prioritised list is in the roadmap in
[plans/README.md](../plans/README.md); the planned modeless key preset is in
[modeless-keymap.md](modeless-keymap.md). Status: **has**, **partial**,
**missing**.

## Editor

| Feature | tablecli | Notes |
|---|---|---|
| Syntax highlighting | has | |
| Autocomplete | partial | Wanted: fuzzy, knows CTEs, aliases and columns of the query, schema/table members without expanding the catalog. tablecli: keywords, tables, `table.` columns |
| Several buffers | has | tablecli tabs also keep their results and are restored per connection |
| Run selection / statement under cursor / all | has | |
| Format query | missing | |
| Open / save `.sql` files | missing | |
| Edit in `$EDITOR` | missing | |
| Find, find next, go to line | missing | |
| Toggle comment, indent/dedent, delete line | missing | |
| Shift+arrow selection, clipboard cut/copy/paste | partial | not verified in tablecli |
| Autosave, restore after a crash | has | |

## Results

| Feature | tablecli | Notes |
|---|---|---|
| One result tab per statement | missing | tablecli shows the last result set |
| Range selection, select all, copy as TSV | missing | tablecli copies a cell or a row |
| Cell viewer | has | tablecli pretty-prints JSON |
| Jump to column by fuzzy name | missing | |
| Full screen one pane | partial | tablecli hides the catalog and resizes panes, no zoom |
| Row limit control in the UI | partial | tablecli: `--limit`, plus a memory cap |
| Streaming, virtualised grid | has | many tools fetch everything first |
| Readable DuckDB geometry | missing | unverified |

## Catalog

| Feature | tablecli | Notes |
|---|---|---|
| Lazy tree, type labels | has | |
| Actions menu defined by each adapter | partial | tablecli: fixed keys (preview, DDL, insert name) |
| Insert name / copy name | has / missing | |
| Files tab, S3 tab | missing | |
| Refresh | has | |
| Tooltips on truncated names | missing | |
| On-disk catalog cache | missing | |

## Adapters

| Feature | tablecli | Notes |
|---|---|---|
| DuckDB, SQLite, Postgres, MySQL, ODBC | has | tablecli adds DynamoDB |
| Redshift, Snowflake, BigQuery, Trino, Databricks, ADBC, chDB, RisingWave, Cassandra, NebulaGraph, Exasol, H2, Wherobots | missing | some reachable through ODBC |
| Adapters as plugins | has | tablecli plugins are processes, any language |
| Several database files at once | partial | one target per launch; more from the app |

## Export, history, configuration

| Feature | tablecli | Notes |
|---|---|---|
| Export: CSV, TSV, Parquet, JSON, JSONL, ORC, Feather, with options | missing | |
| `-o` default export path | missing | |
| History viewer, opens query in a new buffer | has | tablecli inserts into the current tab |
| History filters | has | |
| `--no-write-history` | missing | |
| TOML profiles with every option, env-var interpolation, config wizard | partial | tablecli: `connections.toml` and the form |
| Many built-in themes | partial | tablecli: auto/dark/light |
| Keymaps (TOML, plugins), keys editor app | missing | |
| Command palette | partial | tablecli's `?` menu is filterable and runs actions |
| Keys panel, help, debug info | partial | `?`, `--paths`, `--version`, debug log |
| Number formatting locale (`--locale`) | missing | |

## CLI flags

Missing: `--read-only`, `--timeout`, `--ssh-host` (and its forwarding,
batch-mode, reuse, timeout flags), `--keymap-name`, `--viewer-max-rows`,
`--show-files`, `--show-s3`, `--locale`, `--no-write-history`, `-o`.
Partial: `--adapter` (tablecli infers it). Present: open a profile by name,
`--limit`, `--theme`.

## Transactions

Missing: Auto/Manual transaction mode with commit and rollback. Unverified:
whether `BEGIN … COMMIT` typed as SQL holds across runs in tablecli.

## Other

- A headless CLI (output formats, exit codes, sessions, catalog and
  history commands): missing.
- Crash reports, mouse support: has. Secrets: tablecli uses the
  OS keychain or a password command.
