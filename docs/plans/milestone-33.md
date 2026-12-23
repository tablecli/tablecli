# Milestone 33 — Schema diff

Goal: two schemas or databases, on one connection or two, are compared
table by table from what the structure page already reads, and a script
that turns one into the other is put in the editor. The diff never runs
anything that writes.

Why now: it is the first thing asked of a database tool once two
environments exist (dev against staging, a branch against main), and
nothing in a terminal does it across the databases tablecli opens.

| # | Task | Status |
|---|---|---|
| 33.1 | The diff itself, in core: two snapshots in, what was added, removed and changed out | Done 2026-12-23 |
| 33.2 | The script, in core: a diff and a dialect in, statements out | Done 2026-12-23 |
| 33.3 | Reading a snapshot: a schema of this connection, or of a saved one | Planned |
| 33.4 | `:diff` and its page | Planned |
| 33.5 | Documentation, a recording, the feature checklist | Planned |

## 33.1 The diff

A new module in `tablecli-core` (no UI, no driver). A snapshot is a
schema's name and its tables, each a name and a `TableInfo`. The diff
lists tables added, removed and changed; a changed table lists its
columns (added, removed, changed: type, nullability, default, primary
key), indexes, foreign keys, checks and triggers the same way.

- Things are matched by name. A renamed column is a removal and an
  addition: guessing a rename from types is wrong often enough to lose
  data, so the diff does not guess.
- Things without a name (some foreign keys) are matched by what they
  say: columns, the table and columns they point to.
- What says nothing about the schema is left out: index sizes and uses,
  the sample, `unread`.
- Column order is not a change by itself; type names are compared as the
  adapter gave them (two databases of one kind spell them alike).

## 33.2 The script

From a diff and a `Dialect`, the statements that turn the left side into
the right one, in an order that works (tables before the keys that point
to them, drops of keys before drops of tables).

- A step that loses data (a table or column dropped, a type changed, a
  column made `NOT NULL`) is written as a comment with one line saying
  why, for the reader to uncomment.
- What the dialect cannot do in place (SQLite: most `ALTER TABLE`) is a
  comment saying so, not a wrong statement.
- A new table needs its `CREATE TABLE` built from `TableInfo`; triggers
  and checks carry their definitions as read.
- Postgres, MySQL, SQLite and DuckDB first; other dialects get the diff
  and a line saying no script is written for them.

## 33.3 Reading a snapshot

The catalog's tables of a schema, then `table_info` for each, off the UI
thread, with a count shown and a cancel. The other side may be a saved
connection, opened read-only for the reading and closed after; one that
needs a typed password asks for it as opening it does.

## 33.4 `:diff` and its page

`:diff <left> <right>`, each side a schema of this connection
(`public`) or of a saved one (`staging:public`); one argument compares
it with the schema in view. The page is a tab: tables on the left with a
mark (added, removed, changed) and counts, the selected table's
differences on the right with both definitions side by side. A key puts
the script in a new editor tab; nothing runs it.

## 33.5 Documentation

`docs/usage.md`, the README's feature list, the feature checklist, a
recording for the site.

## Left for later

- A headless form (`--diff a b`, an exit code for "they differ") for CI.
- Views, functions, sequences, types and grants.
- MongoDB (validation and indexes) and DynamoDB.
- Renames, from a hint the user gives.
