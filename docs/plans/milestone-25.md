# Milestone 25 — what the review before publishing found

Goal: fix what a second full review found before the repository is made
public (2026-11-22: six readers, one per area, and every serious finding
reproduced before it was put here). Wrong results, lost data, and safety
promises that didn't hold come first; then what a first-time reader or
contributor would trip over.

Each task is one commit: the fix, a test that fails without it, and the
CHANGELOG entry. "Seen" is how the defect was reproduced, so the fix can
be checked the same way.

| # | Task | Status |
|---|---|---|
| 25.1 | MySQL: `--` starts a comment only before whitespace | Open |
| 25.2 | Read-only: T-SQL statements that follow without `;` | Open |
| 25.3 | Headless: a saved connection's read-only setting is enforced | Open |
| 25.4 | `ROLLBACK … TO SAVEPOINT` in all its forms keeps the transaction open | Open |
| 25.5 | `--read-only` with a data file; a byte-order mark in a `-f` file | Open |
| 25.6 | Table format: control characters in column names | Open |
| 25.7 | Headless: a project connection's relative path | Open |
| 25.8 | `--help` names `--paths` | Open |
| 25.9 | Edits go to the connection the rows came from | Open |
| 25.10 | A typed number is kept exactly; a BLOB cell isn't replaced by its display text | Open |
| 25.11 | An apply that changes no row, or more than one, says so | Open |
| 25.12 | Sort or filter with unapplied edits: declining leaves the tab as it was | Open |
| 25.13 | ER diagram: control characters never reach the terminal | Open |
| 25.14 | Sorting a column that holds NaN | Open |
| 25.15 | Editor: lines and rows past 65,535 | Open |
| 25.16 | Results: many wide columns | Open |
| 25.17 | Popups on short terminals | Open |
| 25.18 | Postgres: a session lost inside a transaction is reported | Open |
| 25.19 | Postgres: types without a decoder are shown as Postgres writes them | Open |
| 25.20 | DuckDB: NULL-typed parts of lists and structs, `TIME_NS` | Open |
| 25.21 | DuckDB: a result is told from a row count by the statement, not a column name | Open |
| 25.22 | ClickHouse: bytes that aren't UTF-8; integers wider than 64 bits | Open |
| 25.23 | DynamoDB: a first page without items | Open |
| 25.24 | SQLite: rows affected doesn't count what triggers did | Open |
| 25.25 | Export: columns of the same name and invalid JSON in JSON; lists in CSV | Open |
| 25.26 | Import: text stays as written; `:import file schema.table` | Open |
| 25.27 | `state.db`: two processes opening it at the same moment | Open |
| 25.28 | First day: contributing without unixODBC, the adapter example, workflow permissions, a Unix-only test | Open |

## Guard, lexing and headless mode

### 25.1 MySQL: `--` starts a comment only before whitespace

In MySQL and MariaDB `--` is a comment only when a space or control
character follows; `5--3` is 5 minus minus 3. The splitter, the tokenizer
and the formatter took every `--` for a comment to the end of the line.

Seen, on MySQL 8.4:

- `select 5--3; select 2` printed 5 (the server says 8), and `select 2`
  never ran.
- With `--read-only`, `select 1 --1; set session transaction read write;
  delete from r2.t where 1` followed by a new line and ` or 1` was one
  statement to tablecli, passed the read-only check, and emptied the
  table: the driver sends it whole and the server runs all three.

Fix: for the MySQL dialect, `--` is a comment only before whitespace, a
control character or the end of the text, in every place that lexes SQL.
Then look at whether the MySQL driver can be told not to accept several
statements in one text (tablecli sends one at a time): if it can, turn it
off, as a second line of defence; if not, say so in the commit.

Tests: unit tests for the split, the tokens and the guard (both
statements above, and `SET @a = 1 --1, transaction_read_only = 0`); on a
server (MySQL and MariaDB), `select 5--3` is 8, both statements of
`select 5--3; select 2` run, and the read-only statement above is refused
with the table untouched.

### 25.2 Read-only: T-SQL statements that follow without `;`

T-SQL lets statements follow each other in one batch without `;`. The
guard looks at the first word and then for a list of words that write;
`KILL`, `SHUTDOWN`, `BACKUP`, `RESTORE`, `DBCC`, `DISABLE`/`ENABLE
TRIGGER`, `DENY` and `RECONFIGURE` are not in it. On SQL Server (outside
a readable secondary), ODBC and plugins the guard is the only protection.

Seen, on SQL Server 2022 with `--read-only`: `select 1 dbcc
checkident('dbo.r2', reseed, 500)` ran, and the table's next identity
value was 501.

Fix: for the SQL Server and ANSI dialects (ODBC may be SQL Server),
refuse a statement in which such a word starts a further statement. A
read that only names a column or a quoted identifier like one of them
should still pass where that can be told; where it can't, refusing is the
right side to err on. `docs/usage.md` says what the guard covers: bring
it up to date.

Tests: unit tests for each statement of the list after `select 1` and
after `set nocount on`, and for reads that must still pass; on a server,
the statement above is refused and the identity value unchanged.

### 25.3 Headless: a saved connection's read-only setting is enforced

Seen: with a saved SQLite connection that has `read_only = "true"`,
`tablecli ro -e "create temp table z(a); insert into z values (1);
select * from z"` ran and exited 0. Only `--read-only` set the check; the
TUI checks the flag or the connection's setting.

Fix: headless mode applies tablecli's check when either is set.

Test: the command above is refused with exit status 1, by tablecli's
message, not the database's.

### 25.4 `ROLLBACK … TO SAVEPOINT` in all its forms keeps the transaction open

`transaction_effect` knew `ROLLBACK TO` and took `ROLLBACK TRANSACTION TO
SAVEPOINT a`, `ROLLBACK WORK TO SAVEPOINT a`, `COMMIT AND CHAIN` and
`ROLLBACK AND CHAIN` for the end of the transaction. On Postgres the
next row-limited `SELECT` then ran in the form for "no transaction
open", whose closing `COMMIT` commits the user's transaction.

Seen, on Postgres 17 with `--limit 5`: `BEGIN; INSERT INTO t2 VALUES
(1); SAVEPOINT a; INSERT INTO t2 VALUES (2); ROLLBACK TRANSACTION TO
SAVEPOINT a; SELECT * FROM t2; ROLLBACK` left row 1 in the table. With
`ROLLBACK TO SAVEPOINT a` it left none.

Fix: skip an optional `WORK` or `TRANSACTION` before looking for `TO`;
`AND CHAIN` (not `AND NO CHAIN`) leaves a transaction open. For SQL
Server, `ROLLBACK TRANSACTION name` may name a savepoint and can't be
told from text: say in the commit what was chosen and why.

Tests: unit tests for each form; on Postgres, the sequence above leaves
no row.

### 25.5 `--read-only` with a data file; a byte-order mark in a `-f` file

Seen: `tablecli --read-only s.csv -e "select * from s"` is refused
(`CREATE isn't allowed`): the view tablecli itself creates to open the
file goes through the check. And a `-f` file that starts with a UTF-8
byte-order mark is refused under `--read-only` (`﻿SELECT isn't allowed`).

Fix: the view tablecli creates on an in-memory database to open a file is
not the user's statement and isn't checked. A leading byte-order mark is
dropped from a file's text before it is split.

Tests: both commands print the rows and exit 0.

### 25.6 Table format: control characters in column names

Seen: `--format table -e "select 1 as \"a<ESC>[31mRED\""` writes the
escape character to the terminal in the header; cells are escaped
(`x\x1b[31mRED`).

Fix: the header goes through what the cells go through.

Test: the output of that command holds no control character but the
line ends.

### 25.7 Headless: a project connection's relative path

Known since milestone 20: `-e`/`-f` resolve a project connection's
relative SQLite or DuckDB `path` against the working directory, the TUI
against the project's root. From a subfolder that has a file of the same
name, headless mode reads or writes the wrong database without a word.

Fix: one place resolves it, for both.

Test: from a subfolder of a trusted project, with a decoy file of the
same name there, `-e` reads the project's database.

### 25.8 `--help` names `--paths`

The text for `--log` says "see `tablecli paths`"; there is no such
command, the flag is `--paths`.

## Editing

### 25.9 Edits go to the connection the rows came from

A tab opened from a table remembers the table and the connection, and
takes the shown result for that table's rows when the result's SQL text
is the same. Statements run on the connection selected in the catalog.
So: open `t` on connection A, move the catalog cursor to connection B
(same schema: staging and production), run the tab again. The grid shows
B's rows; an edit is reviewed and applied on A. The review doesn't name
the connection, the read-only check and the production prompt are made
for A.

Seen: with two SQLite files, the grid showed `1|b-one`, the review said
`UPDATE "main"."t" SET "name" = 'EDITED' WHERE "id" = 1`, and afterwards
the first file had `1|EDITED` and the second was unchanged. Following a
key, the rows that reference a row, compare and the remembered column
layout hang on the same link.

Fix: a result knows the connection it came from, and is a table's rows
only when that is the table's connection. The review of changes names
the connection. Applying edits asks what running a write asks (the
production prompt).

Tests: the scenario above through the app's own key handling: after the
second run the tab can't be edited (or edits the connection shown: say
which was chosen and why), and neither file is changed by the attempt;
the review text names the connection.

### 25.10 A typed number is kept exactly; a BLOB cell isn't replaced by its display text

Seen: typing `123456789.123456789` into a `decimal` cell generates `SET
"d" = 123456789.12345679`: the text goes through a 64-bit float.
`12345678901234567890` becomes `12345678901234567000`. Opening a decimal
cell and pressing Enter without a change does the same, and counts as a
change. Opening a BLOB cell and pressing Enter stores the text
`\x00010203` in place of the bytes (SQLite afterwards: `typeof` is
`text`).

Fix: a number typed into a numeric column is checked to be a number and
written as typed. Text that is the original's display is no change. A
bytes cell is either not editable in the cell editor (with a message
saying how to change it) or taken back as bytes: choose, and say why.

Tests: the generated SQL for both numbers is digit for digit what was
typed; Enter without a change on a decimal and on a BLOB cell leaves no
pending edit; a BLOB is still a BLOB after an apply that touched another
column of its row.

### 25.11 An apply that changes no row, or more than one, says so

Seen: a row deleted by another connection before the apply. The
generated `UPDATE … WHERE "id" = 2` ran, changed nothing, the transaction
was committed, the pending edit was dropped and the status line stayed
empty.

Fix: each generated statement's count of affected rows is looked at.
Other than one: the transaction tablecli opened is rolled back, the
edits are kept, and the message says which statement matched how many
rows. Where an adapter can't report a count, say what is done instead.

Tests: the scenario above: the message names the statement, the edit is
still pending, nothing was committed.

### 25.12 Sort or filter with unapplied edits: declining leaves the tab as it was

Seen: edit a cell, press `s`, answer the "changes will be lost" question
with Esc. Nothing ran, but the tab's table link was already rewritten:
`w` now says "Edit a table's rows: preview or open a table first", and
the edits can be neither applied nor (by sorting) browsed away from. The
same after `s` while a statement runs in the tab.

Fix: the tab is changed when the run starts, not before the questions.

Tests: after `s` and Esc the edit is pending and `w` opens the review;
after `s` and yes the sort runs.

## The screen

### 25.13 ER diagram: control characters never reach the terminal

Seen, release build in a pseudo-terminal: a SQLite table named
`a<ESC>]0;PWNED<BEL>b`, `:erd`. The sequence that sets the window title
is in the terminal's input as it stands. The diagram writes cells with
`set_char`, which doesn't filter, and the names, columns and types are
not cleaned on the way. (A debug build panics in ratatui instead.) A
Mermaid file opened from disk takes the same path.

Fix: names, columns and types are cleaned as the grid cleans a cell,
before the layout measures them; and the diagram never writes a control
character whatever it is given.

Tests: that table's diagram holds no control character in any cell. And
one test that draws every view the UI tests know (grid, catalog, row
view, JSON tree, diagram, structure, popups) from a database whose table,
column and cell texts carry escape sequences, and looks at every cell of
the buffer: this is the test that catches the next one.

### 25.14 Sorting a column that holds NaN

Seen, release build: a column where every third value is `nan`, `s` on
it: the app aborts (`slice::sort`: "does not correctly implement a total
order"), with a crash report. NaN floats from Postgres or DuckDB take
the same path.

Fix: an order that is total (NaN in one place, like NULL has one), and
the texts `nan` and `inf` in a text column are text.

Tests: sorting such a column both ways ends and puts NaN together; a
property-style test over mixed values (numbers, NaN, infinities, NULL,
text) that the comparison is consistent.

### 25.15 Editor: lines and rows past 65,535

Seen: one pasted line of 70,042 characters (a dump's `INSERT` is longer),
then `#` to comment it. Positions go through 16-bit cursor moves, so the
replaced range stops at column 65,535 and the tail is doubled: 70,042
bytes became 74,552. (A debug build panics on the add.) Format, indent,
visual-line operations, `dd` on the last line, find and go-to-line past
that position share the path.

Fix: edits that replace text don't go through a 16-bit position: either
they work on the text and set it, or they are refused with a message
when a row or column is past the limit. No corrupted text either way.

Tests: comment, format and indent on a 70,000-character line, and on
row 70,000 of a long text: the result is what the same operation gives
on a short text, or the text is unchanged and a message is shown.

### 25.16 Results: many wide columns

Seen: 1,700 columns with 40-character names, `$` in the grid: a 16-bit
sum of column widths overflows (debug: panic; release: the selected
column is off screen).

Fix: the sum doesn't wrap. Look for the same sum elsewhere in the grid.

Test: such a result, `$`, `0`, and moving by column: the selected column
is on screen.

### 25.17 Popups on short terminals

Seen: a terminal of 7 rows. The completion popup (10 candidates) and the
copy-as dialog write below the last row and panic, in release too. The
export dialog, alerts, the empty connections list and the form's
drop-down write at fixed rows the same way. A width sum in the layout
overflows past 1,191 columns.

Fix: every popup stays inside its area; rows that don't fit are not
drawn.

Tests: every popup and overlay drawn at 1×1, 20×3, 80×7 and 2,000×50
without a panic (one test that goes through them all).

## Adapters

### 25.18 Postgres: a session lost inside a transaction is reported

Seen: `BEGIN`, `INSERT INTO t1 VALUES (1)`, then another session ends
this one (`pg_terminate_backend`; an idle-in-transaction timeout or a
failover does the same). The next `INSERT INTO t1 VALUES (2)` succeeded,
`COMMIT` succeeded, and the table holds row 2 only. The adapter
reconnects when it finds the session closed, without a word, and the
app's "transaction open" mark stays.

Fix: when the session is found closed while a transaction was open, the
statement is not run: it fails with a message that the session was lost
and the transaction rolled back, and the app's mark is reset. Outside a
transaction the reconnect stays as it is.

Tests: on a server, the sequence above: the second insert fails with
that message, nothing of the transaction is in the table, the next
statement runs on the new session, and the app-side state says no
transaction is open.

### 25.19 Postgres: types without a decoder are shown as Postgres writes them

Seen, on Postgres 17: `SELECT '[1,10)'::int4range, row(1,'a'),
to_tsvector('cat'), B'101', 'pg_class'::regclass,
'pg_catalog'::regnamespace, '1/2'::pg_lsn, point(1,2)`. Ranges, the text
search vector, the namespace and the log position came out as control
characters, the row, the bits and the point as hex like a `bytea`, the
class as `1259`. Results are asked for in binary, and what has no
decoder was shown as whatever the bytes happened to be.

Fix: a value of a type the adapter can't decode is shown in Postgres'
own text form (`[1,10)`, `(1,a)`, `'cat':1`, `101`, `pg_class`,
`pg_catalog`, `0/1…`, `(1,2)`). Raw bytes are never shown as text, and
only a `bytea` looks like one. The row limit and the cursor still work
for such a result.

Tests: on a server, that statement and the same values in arrays, with
and without a row limit; a `bytea` next to them still as bytes.

### 25.20 DuckDB: NULL-typed parts of lists and structs, `TIME_NS`

Seen: `select [null]`, `select {'a': null}`, and a JSON file holding
`{"a":[null],"b":{"c":null}}` end the plugin ("connection closed"): the
driver panics on a NULL-typed value below the top level, and on
`TIME_NS`. Built into the binary, that is the whole app.

Fix: types the driver can't convert, at any depth, don't reach it (cast
on the way, or another path). Look at what else in the type tree has no
conversion.

Tests: the three above and a `TIME_NS` value, added to the test that
goes through the types.

### 25.21 DuckDB: a result is told from a row count by the statement, not a column name

Seen: `select count(*) as "Count" from range(42)` prints `42 rows
affected`; `select range as "Count" from range(5)` prints nothing.

Fix: what kind of statement it was decides.

Tests: both, and an `INSERT` still reports its count.

### 25.22 ClickHouse: bytes that aren't UTF-8; integers wider than 64 bits

Seen, on ClickHouse 25.8: `SELECT number, MD5(toString(number)) FROM
numbers(3)` fails as a whole ("stream did not contain valid UTF-8").
`toInt128('170141183460469231731687303715884105727')` shows
`170141183460469230000000000000000000000`, `UInt256` likewise.

Fix: a String that isn't UTF-8 is shown (as bytes, or with the invalid
parts marked: choose, and say why), and the rest of the result with it.
Wide integers arrive in a form that keeps every digit, also inside
arrays, tuples and maps.

Tests: on a server, both statements, and the wide integers inside an
array.

### 25.23 DynamoDB: a first page without items

A filtered scan whose first page (the first megabyte read) matches
nothing comes back empty with a token for the next page. The columns
were fixed from that page, as none, and every later item was shown as an
empty row. (Traced in the code, not seen on a table.)

Fix: the columns come from the first page that has items.

Tests: a unit test on the paging with a first page that is empty; on
DynamoDB Local if a page can be made empty there.

### 25.24 SQLite: rows affected doesn't count what triggers did

Seen: a one-row `UPDATE` on a table with a trigger that inserts two rows
elsewhere prints `3 rows affected`.

Fix: the statement's own count.

Test: that case says 1; a cascade delete says the rows deleted by the
statement.

## Files and state

### 25.25 Export: columns of the same name and invalid JSON in JSON; lists in CSV

Seen: `--format jsonl -e "select 1 as id, 'a' as name, 2 as id"` writes
`{"id":1,"name":"a","id":2}` (a reader keeps one of the two). A SQLite
`json` column holding `{a: 1}` is written into the JSON output as it
stands. In CSV, `['a, b','c']` and `['a','b','c']` both export as `[a,
b, c]`, and bytes in a list are cut at 64.

Fix: names are made unique (`id`, `id_2`); what isn't valid JSON is
written as a JSON string; a list in CSV or TSV is written as a JSON
array, in full.

Tests: each of the three; every line of the JSON Lines output parses.

### 25.26 Import: text stays as written; `:import file schema.table`

A CSV cell was typed by itself, whatever the column: `+41791234567`
became a number and lost its plus, `1.10` in a text column became `1.1`,
`TRUE` became 1. (Traced in the code.) And `:import data.csv
sales.orders`, as the usage page writes it, takes the last word for part
of the file's name.

Fix: a column holds text when any of its cells is text, and then every
cell is inserted as written; a leading plus is not a number. The last
word of `:import` is the table unless it ends in a data file's
extension.

Tests: a file with such cells into a new table and into an existing text
column; the command with `schema.table`, with a file name that has a
space, and with a file alone.

### 25.27 `state.db`: two processes opening it at the same moment

Seen (by a reader, with a loop): two openers of a new state directory:
47 of 100 failed with "database is locked"; one migration behind: 11 of
60 with "table … already exists". The journal mode is set before the
busy timeout, and a migration checks the version outside its
transaction. The instance that loses runs without history, and a
headless run takes a trusted project for untrusted.

Fix: the timeout first; migrations in an immediate transaction that
reads the version inside.

Test: many threads opening a new directory, and one a migration behind,
at once: all succeed.

### 25.28 First day

- `CONTRIBUTING.md` and the commands in `CLAUDE.md`: `cargo test
  --workspace` links the ODBC plugin's tests against unixODBC. Say what
  to install, or how to leave that crate out.
- `docs/adapters.md`: the `Capabilities` example lacks a required field.
- `docs/architecture.md`: ODBC is not in the downloads; it is built by
  whoever wants it.
- `ci.yml`, `nix.yml`: a `permissions:` block (read).
- `connections.rs`: `password_command_output_and_errors` runs Unix
  commands and has no `cfg(unix)`: it would fail the first Windows run.

## Not in this milestone

Found in the same review, traced in the code and not reproduced, or
small. They go to the backlog as a list when this milestone is merged:

- Two tabs on one Postgres connection running at once can break the
  transaction an apply opens; one run per session.
- Saving connections overwrites what another instance, a hand edit or a
  `git pull` wrote to the file meanwhile.
- A `before_connect` command behind `sh -c` (more than one command) can
  outlive tablecli: only `sh` is killed. A panic in a release build
  leaves `ssh` running.
- The trust dialog doesn't list an ODBC `Driver=` given as a path, or an
  endpoint that isn't the default one.
- `:save` in a project follows a symlink planted in the repository.
- The "transaction open" mark follows the statements' text, not the
  server: after a cancel in SQLite, DDL in MySQL or a named rollback in
  SQL Server it is wrong.
- DynamoDB: attributes that first appear after the first page get no
  column; a cancel that arrives between statements cancels the next one.
- S3: the cap on a listing counts data files, not keys read.
- The plugin host keeps a plugin's whole output when the reader is slow;
  a plugin whose `describe` fails is asked again at every frame.
- Postgres' reconstructed `CREATE TABLE` drops identity and partitioning;
  MySQL shows the first result of a `CALL` only.
- Small ones: the splitter on `ALTER PROCEDURE` and MariaDB `END FOR`,
  `]]` in bracket names, a key filter that rewrites `c.` inside names,
  wide characters in the diagram, the cell viewer wrapping a whole value
  per frame, vim counts without a limit, `inf` for Infinity, a cancelled
  Parquet export's temporary file, `| head` printing "Broken pipe".
- `flake.lock` is not committed. The README's install commands use
  `releases/latest`, which exists once a release is not a pre-release.

Not code: the commits replaced by the history rewrite are still served by
the hosting site by hash, with the workflow runs of that time. Publishing
from a new repository leaves them behind.
