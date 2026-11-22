# Milestone 20 — hardening before going public

Goal: the faults a review of the whole tree found are fixed before the
repository is public (milestone 19). A project file can't run anything
until the user trusts it, read-only mode holds against the statements that
slipped past it, connections say when they aren't encrypted or verified, a
failed edit loses nothing, trigger and procedure bodies run, and the files
tablecli writes are private. Every fix comes with a test that fails
without it.

| # | Task | Status |
|---|---|---|
| 20.1 | Project trust: a project's `.tablecli/connections.toml` is used only after the user trusts it, and again after it changes (ADR 0017) | Done |
| 20.2 | Read-only guard: no statement passes because its first word is followed by `(`; functions and comments that lift the mode are refused | Done |
| 20.3 | Transport security: a warning when a connection to another machine is not encrypted or its certificate not checked; MySQL falls back to plain text only when the server has no TLS; the README claims what is true (ADR 0018) | Done |
| 20.4 | A failed edit apply rolls back and keeps the edits | Done |
| 20.5 | The statement splitter keeps trigger, procedure and function bodies whole, and agrees with the highlighter on MySQL strings and `$` in names | Done |
| 20.6 | Private state files: the state directory, `state.db`, the log, crash reports and the `$EDITOR` temporary file are readable by the user only | Done |
| 20.7 | README: adapters marked stable or experimental | Done |
| 20.8 | Documents that drifted from the code: the architecture, the feature checklist, the roadmap | Done |
| 20.9 | MySQL over TLS: the adapter chooses its TLS provider, so a server that offers TLS no longer crashes the app | Done |
| 20.10 | `cargo deny`: a `deny.toml` that checks every dependency for known vulnerabilities, a permissive licence and its source | Done |
| 20.11 | A measured comparison with other terminal database tools: `scripts/bench-compare.py` and `docs/comparison.md`, linked from the README; benchmarks re-run | Done |

## 20.1 Project trust

Today a `.tablecli/connections.toml` found by walking up from the current
directory is loaded without asking. Its connections can carry a
`password_command` and a `before_connect` command (both run through the
shell), and `${env:NAME}` in any option; `tablecli name -e …` in a cloned
repository runs them at once.

- A project is **trusted** when the user said so for that folder and that
  exact file content. Trust is recorded in `state.db` (the canonical path
  of the `.tablecli` folder and the content of `connections.toml`, or a
  SHA-256 of it from a crate already in the dependency tree; no new
  third-party dependency for this).
- **Untrusted** (new, or changed since it was trusted): its connections
  are not resolved by name, never connected to, their commands never run
  and their `${env:…}` never expanded.
  - TUI: the connections list shows them under the project heading, marked
    as not trusted. Choosing one opens a dialog with the project's path
    and every command its file would run (`password_command`,
    `before_connect`) and every `${env:NAME}` it reads; the user trusts
    the project or cancels. Nothing else asks at start-up.
  - Headless (`-e`, `-f`) and `tablecli name`: an error naming the project
    and how to trust it. A `--trust-project` flag trusts the project in
    the current directory explicitly (for scripts and CI).
- When tablecli itself writes the project's file (the form saving a
  project connection), the new content is trusted without asking.
  *Built:* only when the project was trusted before the write (or had no
  connections); an untrusted project stays untrusted, since writing one
  connection into it doesn't vouch for the others.
- The walk up stops at the home directory on every platform (today it
  reads only `HOME`, which Windows doesn't set).
- Saved queries in `.tablecli/queries/*.sql` are text put in the editor;
  they stay available without trust.

Done when: the scenario above (a `password_command` in a project file, run
with `tablecli name -e "select 1"`) runs nothing and exits with the
trust error; trusting, then changing the file, asks again; tests cover
headless and the TUI dialog.

## 20.2 Read-only guard

`read_only_violation` (`tablecli-core/src/guard.rs`) drops every word that
is followed by `(` before looking at the first word, so `EXEC('DROP TABLE
t')` has no words left and passes, and `COPY (SELECT …) TO PROGRAM '…'`
is judged as a `SELECT`.

- The first word of a statement is its first keyword or name, whatever
  follows it. A statement whose first word isn't a known read is refused
  (as today); an empty statement is allowed.
- Only the later scan for writing words skips function calls
  (`replace(…)`), as today.
- Function calls that lift the mode or act outside the database are
  refused by name: at least `set_config`, `pg_terminate_backend`,
  `pg_cancel_backend`, `lo_import`, `lo_export`, `lo_unlink`, `dblink`
  and `dblink_exec`.
- MySQL and MariaDB executable comments (`/*! … */`, `/*M! … */`) are
  code, not comments: a statement containing one is refused.
- `tx_read_only`, `super_read_only` and `read_only` join the mode-change
  words.
- `destructive` no longer reads `ON DUPLICATE KEY UPDATE` or `ON CONFLICT
  … DO UPDATE` as an `UPDATE` without `WHERE`, and knows `MERGE`,
  `REPLACE INTO` and `CREATE OR REPLACE TABLE`.
- The docs say plainly which adapters also enforce read-only on the
  server and which rely on this check alone (SQL Server, ODBC, DynamoDB,
  plugins), and that a function defined in the database can still write
  where the server doesn't enforce it.

Done when: each statement above has a unit test that is refused; the
existing allowed statements stay allowed.

## 20.3 Transport security

Postgres and MySQL default to `prefer`, as their own clients do: TLS when
the server offers it, without checking the certificate, plain text
otherwise. ClickHouse defaults to plain HTTP. That is the right default
for a local or tunnelled database, and the wrong thing to be silent about
for a remote one.

- The defaults stay (ADR 0018 records why: local and container databases
  rarely have TLS, and cloud certificates often need a CA file).
- After connecting to a host that isn't the local machine (not loopback,
  not a socket, not through an SSH tunnel), tablecli says so once in the
  status line when the connection is **not encrypted**, or **encrypted
  but the certificate wasn't checked**, and names the option that fixes
  it. The connection knows its own transport through one defaulted method
  on `Connection`; plugins report nothing (no protocol change). If
  learning the outcome of `prefer` needs more than that and a query per
  adapter, warn from the configured options instead and say so in the
  ADR.
- MySQL `prefer` retries in plain text only when the server doesn't
  support TLS or the TLS handshake fails, never after an authentication
  or other server error.
- README and SECURITY.md say what is true: passwords in the keychain,
  read-only mode, confirmation for connections marked production or
  staging; encryption follows each database's own default and tablecli
  warns when a remote connection isn't encrypted or verified.

Done when: unit tests cover which hosts count as local and which
mode/outcome pairs warn; the MySQL fallback has a test for "no plain-text
retry after an authentication error"; the integration tests still pass.

## 20.4 A failed edit apply

`apply_edits` (`tablecli/src/edit.rs`) runs `BEGIN`, the edits, `COMMIT`
and the re-select through the generic run. The run clears the tab's
results (and the pending edits) first and stops at the first error
without rolling back: the edits are lost and the session is left inside a
transaction (aborted, on Postgres).

- When a statement of an apply fails inside the transaction tablecli
  opened, `ROLLBACK` runs before anything else, and the transaction
  indicator shows none open.
- The grid and its pending edits stay as they were until the apply
  succeeds; the error is shown, and the user can correct and apply again.
- A transaction the user opened themselves (manual commit) is left to
  them, as today.

Done when: a test applies edits of which one breaks a constraint (SQLite
is enough) and finds no open transaction, no row changed and the edits
still pending.

## 20.5 Compound statements

`split_statements` splits at every top-level `;`, so `CREATE TRIGGER …
BEGIN …; …; END` reaches the database in pieces ("incomplete input").

- In a statement that starts with `CREATE` (with `OR REPLACE`, `TEMP`,
  `DEFINER = …` and the like) `TRIGGER`, `PROCEDURE`, `FUNCTION` or
  `EVENT`, a `;` inside `BEGIN … END` does not end the statement. Depth
  counts `BEGIN` and `CASE` up and `END` down, except `END IF`, `END
  LOOP`, `END WHILE` and `END REPEAT`. A plain `BEGIN;` (a transaction)
  is untouched. Postgres `BEGIN ATOMIC … END` bodies follow the same
  rule; `$$` bodies already work.
- MySQL double-quoted strings honour backslash escapes in the splitter,
  as the highlighter already does.
- A `$` inside or right after a name (`a$b$`) doesn't open a dollar quote.
- The splitter and the tokenizer are checked against each other in a
  test over a list of awkward statements: both must agree on where
  strings, comments and statements end.

Done when: the trigger above runs with `-f` on SQLite (a test), and unit
tests cover a MySQL procedure with `IF … END IF` and `CASE … END CASE`, a
Postgres `BEGIN ATOMIC` function, `BEGIN; … COMMIT;` still splitting in
three, the MySQL string and the `$` name.

## 20.6 Private state files

Only `connections.toml` is written with `0600`. `state.db` holds the SQL
history and tab contents; the log, crash reports and the `$EDITOR`
temporary file are created with the default mode.

- On Unix: the state directory is `0700`; `state.db` (with its `-wal` and
  `-shm`), `tablecli.log` and `crash-*.txt` are `0600`, set when created
  and corrected when an existing file is opened.
- The `$EDITOR` temporary file is created new (`create_new`) with `0600`.
- Windows keeps the user profile's own access rules; nothing to do.

Done when: Unix tests check the modes of each file after it is written,
and that an existing `0644` `state.db` is corrected on open.

## 20.9 MySQL over TLS

Found while checking 20.3 against a real server: connecting to a MySQL
server that offers TLS (MySQL 8 does by default) with `prefer` or
`require` stopped the app with a panic from the TLS library, in every
build that also contains the SQL Server adapter. That adapter's driver
links a second TLS provider, and with two present the library refuses to
choose one by itself. The MySQL adapter now chooses ring before it
connects, as the SQL Server adapter already did. The integration tests
connected with `tls=disable` only, which is why this went unseen; the
test added in 20.3 connects with `prefer`.

## 20.7 and 20.8 Documents

- README: SQLite, PostgreSQL, MySQL / MariaDB and DuckDB (with data files
  and folders) are stable; SQL Server, ClickHouse, DynamoDB, ODBC and S3
  are marked experimental.
- `docs/architecture.md` matches the code again (the adapters, the trait
  signatures, the update loop as it is, the secret stores).
  `docs/research/feature-checklist.md` reflects what shipped since it was
  written.

## Found by the same review, not in this milestone

These go to the backlog in [README.md](README.md):

- String literals for ClickHouse and ODBC don't escape backslashes
  (`quote_literal` does so only for MySQL); ClickHouse needs its own
  dialect for strings and backtick names. (Fixed in milestone 21.)
- The row limit doesn't stop the query on MySQL and SQL Server: the rest
  of the result is still read from the server. (Fixed for MySQL in
  milestone 22; SQL Server has no safe way, ADR 0019.)
- Work on the UI thread: the editor is tokenised whole on every frame,
  tabs are saved to `state.db` synchronously, history is filtered with a
  query per key. (The tokenising is fixed in milestone 22.)
- No `SIGTERM`/`SIGHUP` handling: the terminal stays in raw mode and SSH
  tunnels can be left behind. (Fixed in milestone 22.)
- Plugins found next to the binary run at every start for their
  handshake; with the binary in `~/.cargo/bin`, any `tablecli-*` program
  there runs. It also costs time: about 11 ms of every start with the
  DuckDB plugin installed (20.11 measured it).
- Import says "nothing was kept" where the database committed the new
  table implicitly (MySQL) or has no transactions.
- MySQL `DELIMITER` in `.sql` files.
- ODBC connection strings: only `PWD`/`PASSWORD` are kept out of
  `connections.toml`; other secret keys (`Token=`, `AccessToken=`) are
  not.
- CI on Windows; `cargo deny check` as a CI step (20.10 adds the
  configuration; it runs locally for now).
- Headless (`-e`, `-f`) resolves a project connection's relative SQLite
  or DuckDB `path` against the working directory, not the repository as
  the TUI does. (Fixed in milestone 25, task 25.7.)
- The DuckDB plugin test `the_files_adapter_lists_a_folder_and_reads_its_files`
  fails on a loaded machine: a debug plugin can take over a second to
  start, past the 500 ms `DESCRIBE_TIMEOUT`, and the label falls back.
