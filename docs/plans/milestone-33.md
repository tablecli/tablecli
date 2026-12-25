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
| 33.3 | Reading a snapshot: a schema of this connection, or of a saved one | Done 2026-12-23 |
| 33.4 | `:diff` and its page | Done 2026-12-23 |
| 33.5 | Documentation, a recording, the feature checklist | Planned |
| 33.6 | A folder of SQL files as a side, and a headless form | Headless `--diff` and SQL files on SQLite and DuckDB done 2026-12-25; Postgres and MySQL through a throwaway server planned |
| 33.7 | Postgres in depth: views, functions, enums, sequences, policies, grants | Planned |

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

## 33.6 SQL files as a side

The declarative way of working: the schema is kept as SQL files, and the
migration is what turns the live database into what the files say.
`:diff public ./schema/` applies the files, in name order, to a database
made for it and thrown away after, and compares with that.

- SQLite and DuckDB: an in-memory database, no other program needed.
  Done 2026-12-25, with `--diff`: a side is a path when it starts like
  one (`./`, `/`, `~/`) or, without a colon, holds a `/` or ends in
  `.sql`; nothing the files say may write a file.
- Postgres and MySQL: a server in a throwaway container, started and
  removed by tablecli (it already lists local database containers); a
  clear message when Docker is not there. Not done: such a side is
  refused with a line saying SQL files work on SQLite and DuckDB so far.
- A headless form (`tablecli <connection> --diff <side>`), the script on
  standard output and an exit code that says "they differ", for CI.
  Done 2026-12-25: 0 alike, 3 they differ, 1 an error.
- `similar` (Apache-2.0) for the changed lines of two definitions shown
  side by side, here and on the page of 33.4.
  Done 2026-12-25 for definitions of several lines (a trigger's body);
  words changed inside a one-line definition are not marked.

## 33.7 Postgres in depth

What migra compared and this diff does not yet: views and materialized
views, functions, enums and other types, sequences and identity columns,
row-level security policies, extensions, grants. migra is deprecated
(its author continues it inside a Python library); a project kept as
SQL files with policies and functions has nothing in one binary today.
This is the large task of the milestone and gets a plan of its own.

## After the milestone: a crate of its own

No maintained Rust library diffs schemas across several databases
(looked up on 2026-12-23: the mature tools are Go and Python, the Rust
crates are young, tied to their own schema files, or Postgres only).
Once the page and the files side have settled what the diff must
return, it moves to a crate of its own in this workspace, with its own
small model and no tablecli dependency, published to crates.io from
this repository.

## Left for later

- MongoDB (validation and indexes) and DynamoDB.
- Renames, from a hint the user gives.
- SQLite's CHECK constraints and triggers: `table_info` doesn't read them
  on SQLite, so a SQLite diff doesn't see them change.
- Keys bound in `[keys]` to the page's actions (`schema_diff_script` …):
  the keymap looks up only the focused pane's scope, so they don't act
  (the page's built-in keys do; the diagram's actions are the same).
- Completion of `:diff`'s arguments (schemas, connection names): the
  palette completes command names only.
- A password typed inside the flow: a connection whose password is typed
  when opened is refused with a line saying to open it once in the
  catalog (or save the password), then `:diff` again.
- The script's first line names the schemas only (`Turns "main" into
  "main"` for two DuckDB databases' `main`), though its statements name
  the database.
