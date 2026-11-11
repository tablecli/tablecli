# Milestone 10 — everyday speed

Goal: close what milestone 9 left loose, then the things used every day:
scripting tablecli from a shell, finding a table by name, completion that
understands the query, and room to read wide results. macOS first; tested
locally (servers in containers, see ADR 10).

| # | Task | Status |
|---|---|---|
| 10.1 | MySQL checked end to end: structure, editing, import, EXPLAIN, read-only | Done |
| 10.2 | Running another query asks before dropping unapplied edits | Done |
| 10.3 | Copy and export show edited, unapplied values | Done |
| 10.4 | Headless mode: `tablecli -e "select …" --format csv` | Done |
| 10.5 | Find a table by name in the catalog (fuzzy) | Done |
| 10.6 | Autocomplete that knows CTEs and table aliases | Done |
| 10.7 | Zoom one pane; jump to a column by name | Done |

## 10.1 MySQL end to end

Milestone 9 was verified on SQLite, Postgres and DuckDB only. App-level
tests against a MySQL container (and MariaDB with
`TABLECLI_TEST_MYSQL_IMAGE=mariadb:11`): `table_info` (columns, keys,
indexes, foreign keys), applying grid edits, importing a CSV, EXPLAIN as a
tree, and a read-only connection refusing writes. Fix what they find.

## 10.2 Protect unapplied edits

Running a statement replaces the tab's result. With edits not yet applied
(`w`), tablecli asks first: "3 unapplied changes will be lost. Run anyway?"
Closing the tab and quitting ask the same.

## 10.3 Edited values everywhere

Copying cells, a selection, or exporting a grid with unapplied edits uses
the values as edited (deleted rows left out), matching what is on screen.
An edited grid is exported from memory even when it was cut off by the row
limit (re-reading the database would lose the edits).

## 10.4 Headless mode

`tablecli TARGET -e "SQL"` (or `-f file.sql`, or SQL on stdin with `-e -`)
runs the statements without the TUI and prints every result set to stdout:
`--format` table (default on a terminal), csv (default when piped), tsv,
json or jsonl. TARGET can be a saved connection's name, so secrets come
from the keychain. Errors go to stderr with exit code 1; `--read-only`,
`--timeout`, `--limit` and `--ssh` apply as in the TUI. CSV, TSV and JSON
(Lines) stream with no default limit; the table format keeps 10000 rows.

## 10.5 Catalog search

`/` in the catalog (`Ctrl+F` with modeless keys) opens a search box: typing
matches tables, views, schemas and other objects (not columns) of every
connected session by subsequence, best first (exact, prefix, word starts and
runs score higher; relations win ties); Enter jumps to the object, expanding
its parents. Opening it loads the schemas not loaded yet (system schemas
excepted), and the list grows as they arrive. The cache is the loaded
catalog, for the session; an on-disk cache stays in the backlog.

## 10.6 Smarter autocomplete

Aliases already completed (`from orders o … o.`); this adds the tables a
statement defines itself. `WITH x AS (…)` names and `(SELECT …) AS x`
subqueries complete as tables (labelled `cte`), and `x.` completes their
columns: the explicit column list, else the names in the select list (the
last identifier of each item, so `sum(n) AS total` gives `total`); `SELECT *
FROM t` takes `t`'s loaded columns. Aliases of those work too, and a table
used twice (`users a JOIN users b`) keeps both aliases.

## 10.7 Zoom and jump to column

`z` (`Alt+Z` with modeless keys) zooms the focused pane to the whole window
and back; switching panes while zoomed shows the new pane zoomed, and the
top bar says "zoomed (z)". In results, `f` then a name, or `:col name`, moves the
cursor to the best-matching column as you type (fuzzy, like 10.5),
scrolling it into view; Esc goes back to where it was.
