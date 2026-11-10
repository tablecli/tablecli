# Milestone 9 — what GUI database browsers have

Goal: the features people open a GUI browser for (sorting, editing rows,
importing a file, reading a table's structure) without giving up the
terminal. macOS first; tested locally.

| # | Task | Status |
|---|---|---|
| 9.1 | Sort and filter results | Done |
| 9.2 | Table structure: columns, keys, indexes, foreign keys (catalog queries per dialect) | Done |
| 9.3 | Follow a foreign key from a cell | Done |
| 9.4 | Edit data in the grid, review the SQL, apply | Done |
| 9.5 | Import CSV / JSON into a table | Done |
| 9.6 | Readable EXPLAIN (plan as a tree) | Done |
| 9.7 | Saved queries | Done |
| 9.8 | SQLite file tools: info, integrity check, vacuum, attach | Planned |

**Order.** Structure (9.2) comes before following keys (9.3) and editing
(9.4), which need primary and foreign keys. Not planned: an ER diagram,
too much for a terminal (a Mermaid export may come later; backlog).

## 9.1 Sort and filter

On the loaded rows, in memory: `s` on a column (or a click on its header)
sorts ascending, descending, then back to the original order; `/` filters
rows: plain text matches any cell, `col = value`, `col > 5`, `col ~ text`
(contains) and `col is null` match one column. The header shows the sort
arrow and the filter; the row count says "12 of 300". When the result was
cut off by the row limit, the status says the sort and filter only see the
loaded rows. Numbers sort as numbers, NULL last.

## 9.2 Structure

`tablecli_core::table_info(conn, dialect, path)` returns columns (type,
nullable, default, primary key), indexes (columns, unique), and foreign keys
(columns, referenced table and columns). It runs catalog queries through
`execute`, one set per dialect: SQLite pragmas, Postgres `pg_catalog`, MySQL
`information_schema`, and standard `information_schema` for DuckDB (plus
`duckdb_indexes()`) and ODBC databases. Shown with `I` on a table or from the
actions menu, as a readable page rather than DDL.

## 9.3 Follow a foreign key

When the result comes from one table (a preview, an opened table) and the
column is part of a foreign key, `o` on the cell opens the referenced row in
a new tab (`SELECT * FROM ref WHERE key = value`). Foreign key cells are
marked in the header.

## 9.4 Edit data

Only where a row can be identified: results from one table with a primary
key. `e` edits a cell (`Ctrl+N` sets NULL), `a` adds a
row, `d` marks a row for deletion; pending changes are coloured and `u`
undoes the last one. `w` shows the generated `UPDATE`/`INSERT`/`DELETE`
statements, with values quoted for the dialect; confirming runs them in one
transaction and refreshes the rows. Refused on read-only connections. No
silent writes: nothing reaches the database before the review.

## 9.5 Import

`:import data.csv [table]` (also `.tsv`, `.json` array, `.jsonl`) reads the
file, guesses column types (integer, real, boolean, text) from the values,
and shows the `CREATE TABLE` (when the table doesn't exist) and the row
count before running. Rows go in multi-row `INSERT`s inside one transaction,
streamed from the file so large CSV files don't fill memory (JSON is read
whole). Refused on
read-only connections.

## 9.6 EXPLAIN

`X` in the editor explains the statement under the cursor: Postgres
`EXPLAIN (FORMAT JSON)`, SQLite `EXPLAIN QUERY PLAN`, MySQL
`EXPLAIN FORMAT=TREE`, DuckDB `EXPLAIN`. Shown as an indented tree in a
modal with estimated cost and rows where the database gives them, the most
expensive step highlighted. `EXPLAIN ANALYZE` is offered separately since it
runs the statement (refused for writes on read-only connections).

## 9.7 Saved queries

`:save name` keeps the editor's text under a name in `state.db` (with the
connection it was written for, optional). `L` lists them with a filter, like
history; Enter opens one in a new tab, `Ctrl+D` deletes (typing filters). Different from history:
named, kept until deleted.

## 9.8 SQLite tools

The actions menu on a SQLite connection: **Database info** (file size, page
size and count, free pages, journal mode, encoding, `user_version`),
**Integrity check** (`PRAGMA integrity_check`), **Vacuum** (confirmed;
refused read-only), and `:attach path as name` to query a second file.
DuckDB gets the same where it has an equivalent.
