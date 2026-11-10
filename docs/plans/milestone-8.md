# Milestone 8 — feature parity, part 2

Goal: roadmap items 6–10 in [README.md](README.md): safety for production
databases, transactions, formatting, catalog actions, then configurable
keys.

| # | Task | Status |
|---|---|---|
| 8.1 | `--read-only`: per run or per saved connection; enforced by the database where it can be, and by tablecli before a statement is sent | Done |
| 8.2 | Query timeout (`--timeout`, `query_timeout` in settings.toml) | Done |
| 8.3 | SQL formatting (`F` or `:fmt` in NORMAL mode, formats the selection or the buffer) | Done |
| 8.4 | Catalog actions menu (`m` / right-click): copy name, count rows, describe, drop (confirmed) | Done |
| 8.5 | Transactions: Auto/Manual mode, commit, rollback, indicator | Done |
| 8.6 | Configurable keymaps (`[keys]` in settings.toml) | Done |
| 8.7 | Modeless keys preset (opt-in: `key_preset = "modeless"`, `--keys modeless`) | Done |
| 8.8 | SSH tunnels (through the system `ssh`): a field on saved connections, `--ssh` for URLs | Done |

**Order.** Keymaps were item 6 on the roadmap; they move after the features
that add keys (8.3–8.5), so each key is defined once in the registry rather
than migrated twice.

## 8.1 Read-only

`--read-only` applies to every connection of the run; `read_only = true` on
a saved connection (a checkbox in the form) applies to that one. Two layers:

- **The database**, where it can enforce it: SQLite and DuckDB open the file
  read-only; Postgres and MySQL set the session's transactions read-only.
- **tablecli**, before sending a statement: only reads are allowed
  (`SELECT`, `WITH` without data-modifying parts, `EXPLAIN` without
  `ANALYZE` of a write, `SHOW`, `DESCRIBE`, `VALUES`, `TABLE`, `PRAGMA` on
  read-only SQLite, `SET` that doesn't touch transaction modes). This closes
  the session-level escape hatches (`BEGIN READ WRITE`,
  `SET TRANSACTION READ WRITE`) and covers adapters without a server-side
  mode (DynamoDB).

A badge in the top bar shows it. Export never needs writes.

## 8.2 Query timeout

After the timeout a running statement is cancelled like `Esc` does (server
side where the adapter can, otherwise the task is dropped) and the status
says why. `0` disables it (the default).

## 8.3 SQL formatting

Keyword case, one clause per line, indented lists, using the existing
tokenizer (`tablecli-core::tokens`), so comments and string literals are
never changed. One undoable edit.

## 8.4 Catalog actions

A menu on the selected catalog entry, built from what it is: copy name
(qualified), insert `SELECT … LIMIT`, count rows, show DDL, and drop table
or view (confirmed, refused in read-only mode). Each action is SQL from the
adapter's dialect, run like any query, so it is visible in history.

## 8.5 Transactions

A per-connection mode, Auto (default) or Manual. In Manual mode tablecli
opens a transaction before the first statement and keeps it open; commit
and rollback are actions (and buttons in the status bar), and the status
bar shows "transaction open". Closing a tab or the app with an open
transaction asks first. An adapter capability (`transactions`), since
DynamoDB has none.

## 8.6–8.7 Keys

`[keys]` in settings.toml maps action names (from the `actions.rs`
registry) to keys, per pane. The modeless preset (key list in
[research/modeless-keymap.md](../research/modeless-keymap.md)) is one
setting, off by default.

## 8.8 SSH tunnels

`ssh = "user@bastion"` on a saved connection starts `ssh -N -L` for the
connection's host and port, so the user's own SSH config, keys and agent
apply; no SSH library in the binary.
