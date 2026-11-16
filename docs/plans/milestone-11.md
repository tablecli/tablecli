# Milestone 11 — what users keep asking for

Goal: fix what breaks in everyday use (a restarted server, reserved-word
names, copying in Terminal.app) and add the features most requested of
terminal SQL tools: ClickHouse, custom themes, opening data files directly,
reopening closed tabs, and sorting cut-off results on the server. macOS
first; tested locally (servers in containers).

| # | Task | Status |
|---|---|---|
| 11.1 | Postgres reconnects after the connection drops (server restart, network) | Done |
| 11.2 | Completion and "insert name" quote reserved words (`order`, `user`) | Done |
| 11.3 | Copy works in Terminal.app (pbcopy locally, OSC 52 over SSH) | Done |
| 11.4 | `tablecli data.csv` / `.parquet` / `.json` opens the file through DuckDB | Done |
| 11.5 | ClickHouse adapter | Done |
| 11.6 | Custom themes in settings.toml | Planned |
| 11.7 | Configurable tab width and completion accept keys | Planned |
| 11.8 | Reopen a closed tab | Planned |
| 11.9 | Sort a cut-off result on the server (re-run with ORDER BY) | Planned |

## 11.1 Reconnect

A Postgres connection whose socket closed stays broken: every statement
fails with "connection closed" until the user disconnects and reconnects.
The adapter reconnects on the next statement when the connection is closed
(MySQL already does). A statement that failed
because the connection dropped is not re-run automatically (it may have
written); the user runs it again. Open transactions are lost, and the
transaction indicator resets.

## 11.2 Reserved words

Names are inserted bare only when they are lower-case plain identifiers
and not keywords of the dialect; otherwise they are quoted.

## 11.3 Copy on macOS

OSC 52 needs terminal support that Terminal.app lacks (and iTerm2 has off
by default). On a local macOS session copying pipes to `pbcopy` instead (falling back to OSC 52 if it fails); over
SSH OSC 52 stays the only way.

## 11.4 Data files

`tablecli sales.csv` (also `.tsv`, `.parquet`, `.json`, `.jsonl`, and globs
like `'logs/*.parquet'`) opens an in-memory DuckDB with the file as a view
named after it (lower case; a glob is named after its folder), in a tab
whose editor shows the `CREATE VIEW` and `SELECT` it ran. With `-e`/`-f`
the view exists before the user's SQL. Needs the DuckDB plugin or feature.

## 11.5 ClickHouse

Over the HTTP interface (port 8123, 8443 for TLS) with
`default_format=JSONCompactEachRowWithNamesAndTypes`, streamed line by line:
no native driver, `ureq` with rustls and ring. URL
`clickhouse://user@host:8123/db` (`ch://` too; 8443 or `?secure=true` for
HTTPS). Catalog: databases (system ones last), tables, views and
materialized views with their engine, columns with primary-key marks; DDL
from `SHOW CREATE TABLE`; cancellation with `KILL QUERY` by query id;
read-only with `readonly=2` (reads only, settings allowed). Statements run
without a session, so catalog loads aren't blocked by a running query (and
`USE`/`SET` don't carry over; no manual-commit mode). Tested against a
container.

## 11.6 Custom themes

`[theme.colors]` in settings.toml overrides any colour of the dark or light
theme by name (`keyword = "#c678dd"`, `selection = "238"`), or
`theme = "path/to/theme.toml"`. Unknown names are reported, not fatal.

## 11.7 Tab width and completion keys

`tab_width = 2` in settings.toml (default 4) for indent and the Tab key.
`[keys]` gains `accept_completion` (default Tab and Enter), so Enter can
insert a newline while the popup is open.

## 11.8 Reopen a closed tab

Closed tabs (query text, name, connection, file) are kept for the session,
up to 20; `U` (or `:reopen`) reopens the last one closed.

## 11.9 Server-side sort

When a result was cut off by the row limit, sorting by a column offers to
run the statement again as `SELECT * FROM (…) AS t ORDER BY col` so the
first rows are the right ones; reads only.
