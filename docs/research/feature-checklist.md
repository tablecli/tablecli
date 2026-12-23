# Feature checklist

Features that complete terminal SQL tools offer, and where tablecli stands
(updated 2026-11-20, after milestone 20). The first version of this list
set the roadmap in [plans/README.md](../plans/README.md); most of it has
shipped since, and what is left is at the end. The modeless key preset is
described in [modeless-keymap.md](modeless-keymap.md). Status: **has**,
**partial**, **missing**. Keys and commands are in
[usage.md](../usage.md).

## Editor

| Feature | tablecli | Notes |
|---|---|---|
| Syntax highlighting | has | |
| Autocomplete | has | fuzzy; keywords, tables, columns, CTEs and aliases of the query, tables not loaded in the catalog yet |
| Several buffers | has | tabs keep their results and come back per connection |
| Run selection / statement under cursor / all | has | |
| Format query | has | |
| Open / save `.sql` files | has | |
| Edit in `$EDITOR` | has | |
| Find, find next, go to line | has | |
| Toggle comment, indent/dedent | has | |
| Shift+arrow selection, clipboard cut/copy/paste | has | modeless keys; vim motions in the default keys |
| Autosave, restore after a crash | has | |
| Query plan as a tree | has | `EXPLAIN`, and `EXPLAIN ANALYZE` for reads: Postgres, MariaDB, SQLite and SQL Server as a tree with the heaviest step marked; MySQL, DuckDB and ClickHouse print their own |

## Results

| Feature | tablecli | Notes |
|---|---|---|
| One result page per statement | has | a failed statement is the last page |
| Range selection, select all, copy as TSV/CSV/Markdown/JSON/`INSERT` | has | |
| Cell viewer | has | JSON as a foldable tree |
| Jump to column by fuzzy name | has | |
| Full screen one pane | has | zoom |
| Sort and filter | has | on the server for a browsed table |
| Row limit control in the UI | partial | `--limit` only; a memory cap per result |
| Streaming, virtualised grid | has | |
| Column widths fit the content and the pane | has | room left goes to cut columns; `{` `}` by hand, `F` fits one |
| Charts of a result | has | lines over time or a number, horizontal bars; first chart guessed, columns chosen by hand, a marker reads exact values |
| Readable DuckDB geometry | missing | unverified |

## Catalog

| Feature | tablecli | Notes |
|---|---|---|
| Lazy tree, type labels | has | |
| Search across connected databases | has | |
| Actions menu on each object | has | open, preview, count, copy name, DDL, drop |
| Insert name / copy name | has | |
| Files and S3 | has | roots in the one tree, not separate tabs |
| Refresh | has | |
| Tooltips on truncated names | missing | |
| On-disk catalog cache | has | |
| Entity-relationship diagram | has | a Diagram row under each connection and in a table's menu; around a table at one or two steps, jumps and back, three levels of detail; Mermaid text |
| Schema diff | has | `:diff left right`: two schemas of one or two connections, tables, columns, keys, indexes, checks, triggers; a script in the editor, never run; no views or functions yet |

## Adapters

| Feature | tablecli | Notes |
|---|---|---|
| DuckDB, SQLite, Postgres, MySQL, ODBC | has | also SQL Server, ClickHouse and DynamoDB |
| Redshift, Snowflake, BigQuery, Trino, Databricks, ADBC and others | missing | some reachable through ODBC or the Postgres protocol |
| Adapters as plugins | has | processes speaking JSON lines, any language |
| Several databases at once | has | every saved connection is a root in the catalog |

## Export, history, configuration

| Feature | tablecli | Notes |
|---|---|---|
| Export: CSV, TSV, JSON, JSON Lines, Parquet | has | streamed; Parquet through the DuckDB plugin |
| Export: ORC, Feather, per-format options | missing | |
| `-o` default export path | missing | |
| History viewer, filters, pins | has | |
| `--no-write-history` | missing | |
| TOML profiles, env-var interpolation | has | `${env:NAME}`; project files shared in git, used once trusted |
| Config wizard | missing | the connection form covers it |
| Themes | has | six presets, any colour changeable |
| Keymaps | has | `[keys]` in `settings.toml`, a modeless preset |
| Keys editor app | missing | |
| Command palette | has | |
| Keys panel, help, debug info | has | `?`, `--paths`, `--version`, debug log |
| Number formatting locale (`--locale`) | missing | |

## Command line, safety, transactions

| Feature | tablecli | Notes |
|---|---|---|
| Headless runs (`-e`, `-f`, output formats, exit codes) | has | |
| `--read-only`, `--timeout`, `--ssh` | has | |
| Open a profile by name, `--limit`, `--theme` | has | |
| Auto/manual commit, `:commit`, `:rollback` | has | where the adapter has transactions |
| Write confirmation for production connections | has | |
| Crash reports, mouse support | has | |
| Secrets in the OS keychain or from a password command | has | |

## What is left

In rough order of how often it is asked for:

1. More adapters (the backlog in [plans/README.md](../plans/README.md)).
2. A row limit that can be changed from the UI.
3. `--no-write-history` and a default export path.
4. Tooltips on truncated names in the catalog.
5. ORC and Feather export, a number locale.
