# Milestone 11 — what users keep asking for

Goal: fix what breaks in everyday use (a restarted server, reserved-word
names, copying in Terminal.app) and add the features most requested of
terminal SQL tools: ClickHouse, custom themes, opening data files directly,
reopening closed tabs, and browsing big tables page by page on the server. macOS
first; tested locally (servers in containers).

| # | Task | Status |
|---|---|---|
| 11.1 | Postgres reconnects after the connection drops (server restart, network) | Done |
| 11.2 | Completion and "insert name" quote reserved words (`order`, `user`) | Done |
| 11.3 | Copy works in Terminal.app (pbcopy locally, OSC 52 over SSH) | Done |
| 11.4 | `tablecli data.csv` / `.parquet` / `.json` opens the file through DuckDB | Done |
| 11.5 | ClickHouse adapter | Done |
| 11.6 | Custom themes in settings.toml | Done |
| 11.7 | Configurable tab width and completion accept keys | Done |
| 11.8 | Reopen a closed tab | Done |
| 11.9 | Browse big tables: pages, filter and sort on the server, honest row counts | Done |
| 11.10 | Fixes: active tab hidden when tabs overflow; paste ignored outside the editor; control characters in headless table output | Done |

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

Bundled presets (nord, gruvbox, dracula, solarized-light) chosen with
`theme = "nord"`, a `:theme` picker that previews them, and `[colors]` in
settings.toml to override any colour by name (`keyword = "#c678dd"`,
`selection = "238"`). Unknown names are reported, not fatal.

## 11.7 Tab width and completion keys

`tab_width = 2` in settings.toml (default 4) for indent and the Tab key.
`[keys]` gains `accept_completion` (default Tab and Enter), so Enter can
insert a newline while the popup is open.

## 11.8 Reopen a closed tab

Closed tabs (query text, name, connection, file) are kept for the session,
up to 20; `U` (or `:reopen`) reopens the last one closed.

## 11.9 Browse big tables

Opening a table loaded its first 1000 rows, and `/` and `s` only saw
those. A tab opened on a table (preview, open) now browses it on the
server: `/` becomes a `WHERE` on Enter (same syntax: text anywhere,
`col = 5`, `col > 5`, `col ~ text`, `col is null`), `s` an `ORDER BY`, and
moving past the last loaded row runs the query again with twice the limit,
keeping the cursor. Each query asks for one row more than it shows, which
says whether there are more. The title says `1000+`, `of ~4.3M` (the
catalog's estimate on Postgres and MySQL) or an exact count after `#`.
Editing keeps working; the steps stay out of history; the editor shows each
query. Results of hand-written queries keep today's in-memory sort and
filter. Adapters with their own preview (DynamoDB) aren't browsed.

## 11.10 Fixes found by comparison

- The tab bar stops at the first tab that doesn't fit, so with many tabs
  the active one can be off screen: it scrolls to keep the active tab
  visible.
- Pasting works in every text box (filter, `:` prompt, rename, search,
  edit cell), and a bare `\r` line ending is normalised like `\r\n`.
- Headless table output passes ESC and other control characters from cell
  data straight to the terminal; they are shown escaped (`\x1b`). (The TUI
  grid already drops them.)
