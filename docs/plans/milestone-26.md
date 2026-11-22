# Milestone 26 — what the review traced and did not reproduce

Goal: the findings milestone 25 left as a list, where they touch a promise
tablecli makes: a transaction that is said to be open is open, an apply
that says nothing was changed changed nothing, the trust dialog shows what
a project file would run or reach, a save doesn't destroy what it wasn't
asked to write, and nothing tablecli started is left running.

None of these was reproduced when it was found: each was read out of the
code. So every task starts by reproducing it. **A defect that can't be
reproduced gets no fix**: the task then records what was tried and why
the code is right after all.

Each task is one commit (or more, when it has parts that stand alone):
the fix, a test that fails without it, and the CHANGELOG entry. "Traced"
is what the code says would happen.

| # | Task | Status |
|---|---|---|
| 26.1 | MySQL and SQL Server: a session lost inside a transaction is reported | Done |
| 26.2 | The "transaction open" mark follows the server where the server says | Done |
| 26.3 | One run at a time on a connection | Done |
| 26.4 | An apply without a transaction says what was applied | Done |
| 26.5 | The trust dialog shows what a connection loads and where it connects | Done |
| 26.6 | `:save` in a project doesn't write through a symbolic link | Done |
| 26.7 | Saving connections keeps what was written to the file meanwhile | Done |
| 26.8 | What `before_connect` and `ssh` started ends with tablecli | Done |
| 26.9 | A plugin that doesn't answer `describe` is asked once | Done |

## Transactions

### 26.1 MySQL and SQL Server: a session lost inside a transaction is reported

Milestone 25 (25.18) made Postgres say so when a session is lost with a
transaction open, and gave every adapter the error to say it with
(`Error::TransactionLost`). MySQL and SQL Server don't use it yet.

Traced:

- SQL Server drops a session after an I/O or protocol error, and after a
  cancel whose acknowledgement wasn't read, and opens a new one for the
  next statement. A transaction the old one had is gone. After the cancel
  the message says so (but as an ordinary error, so the "transaction
  open" mark stays); after an I/O error nothing says it, and the next
  statements run on the new session, each committing on its own.
- MySQL keeps one session for statements. What happens after the server
  closed it (`KILL`, `wait_timeout`, a restart) hasn't been tried: either
  every later statement fails for good, or something reconnects and the
  transaction is lost without a word.

Reproduce: open a transaction, change a row, end the session from a
second connection (`KILL <id>` on MySQL and on SQL Server), run another
statement, then `COMMIT`; see what was committed and what was said.

Fix: as Postgres does. The statement that finds the session gone with a
transaction open fails with `TransactionLost` and is not run on a new
session; a session lost during `COMMIT` says that it is not known whether
it was committed. The next statement runs on a new session. Without a
transaction open, reconnecting stays silent (and MySQL does reconnect, if
it doesn't today).

Tests, on real servers: the reproduction above for both; nothing of the
transaction and nothing after it is committed by the statement that
reports the loss; a session lost outside a transaction is replaced
without an error other than the failed statement's own.

### 26.2 The "transaction open" mark follows the server where the server says

Whether a transaction is open is worked out from the text of the
statements that ran. The server can end one without such a statement, or
keep one open after a statement that looks like an end.

Traced:

- SQLite: cancelling an `INSERT`, `UPDATE` or `DELETE` inside a
  transaction rolls the whole transaction back. The mark stays; later
  statements commit on their own.
- MySQL: DDL (and a few other statements) commits the open transaction.
  The mark stays; `:rollback` then rolls back nothing.
- SQL Server: `ROLLBACK TRANSACTION name` is taken for a rollback to a
  savepoint (25.4); when `name` is the transaction's it ended. `BEGIN
  TRY` and `BEGIN … END` are taken for the start of a transaction; a
  nested `BEGIN TRANSACTION` isn't counted, so the first `COMMIT` of two
  clears the mark. An error with `XACT_ABORT ON` ends the transaction.
- In Manual mode the consequences are the worst: tablecli opens a
  transaction only when it thinks none is open.

Reproduce each on SQLite, MySQL and SQL Server through the app (its own
tests drive `App` with a real connection): the mark, then what another
connection sees.

Fix: a connection may say whether a transaction is open after the
statement it just ran, failed or not, and the app believes it over the
text. SQLite knows without asking (autocommit state), MySQL is told with
every reply (the server status flags), SQL Server has `@@TRANCOUNT`.
Where the connection doesn't say (Postgres through its driver, DuckDB,
plugins) the text decides as today, with `BEGIN TRY` and `BEGIN … END`
no longer taken for a transaction. When a transaction ends that no
statement of the user's ended, the status line says so.

Tests: each reproduction, asserting the mark and the message; Manual
mode opens a new transaction after the server ended one; the cost on SQL
Server (one more round trip a statement, or none when it can be had with
the row count) is measured and written down.

### 26.3 One run at a time on a connection

Each tab runs on its own; two tabs on the same connection can run at the
same moment. On Postgres the statements of both are sent down one
session.

Traced: tab 1 applies grid edits (`BEGIN`, the changes, `COMMIT`). Tab 2
on the same connection browses a table meanwhile, which on Postgres is a
cursor wrapped in its own `BEGIN … COMMIT` when the adapter thinks no
transaction is open. Its `COMMIT` commits the first half of tab 1's
edits; a later change of tab 1 fails; the `ROLLBACK` rolls back nothing;
the message says nothing was applied. The same between a run in Manual
mode and any second tab, and a failing statement in one tab aborts the
other's transaction.

Reproduce: through `App` with two tabs on one Postgres connection, with
the second run started between two statements of the first (a slow
statement, or a lock held by a third connection, to hold the first one
still).

Fix: a connection runs one thing at a time: a run, an apply, an import,
and whatever else sends statements that belong together. A second run on
a busy connection waits for its turn and shows that it waits; Esc while
waiting gives up the wait and does not cancel the other tab's statement
(today, on the adapters that already queue, it does). Catalog loads are
not runs and stay as they are.

Tests: the reproduction, with all of tab 1's edits applied or none and
the message matching; a waiting run starts when the first ends; Esc on a
waiting run leaves the running one alone; a second run on another
connection doesn't wait.

### 26.4 An apply without a transaction says what was applied

Traced: on a connection without transactions (ClickHouse, DynamoDB) an
apply runs its statements one after the other. When a later one fails
the message is the same "Not applied" as with a transaction, though the
earlier ones stay applied, and the grid keeps all edits as pending.

Reproduce through `App` on an adapter without transactions (or a test
adapter that has none).

Fix: the message says how many changes were applied before the failure
and that they stay; what the grid then shows as pending is decided and
written down (the applied ones are no longer pending, or the result is
read again).

Tests: the reproduction; with a transaction the message stays as it is.

## Project files and saving

### 26.5 The trust dialog shows what a connection loads and where it connects

The dialog before a project's connections are used (ADR 0017) lists the
commands they run and the environment variables they read. That is not
all a connection file can make this machine do.

Traced:

- An ODBC connection string with `Driver=/path/to/library` loads that
  library into the plugin process: code from the repository, run without
  being shown.
- An `endpoint` that isn't the service's own (DynamoDB, S3) sends signed
  requests to a host the file chose.
- Nothing shows where the other connections connect either.

Reproduce: a project file with each; read the dialog's text; for the
ODBC case show that the library is loaded (with a driver that exists: the
test suite has one when `TABLECLI_TEST_ODBC_CONNECTION` is set, otherwise
show the attempt to open the path).

Fix: the dialog lists, for every connection, the adapter and where it
connects or what it opens, from the options as written; a library or
executable a connection would load is listed with the commands. It is
generic over adapters (no list of adapter names in the dialog's code).
The text is still escaped, still nothing is cut, and the dialog scrolls
when it is longer than the screen. `--trust-project`'s documentation and
ADR 0017 say what is shown.

Tests: the review text for each case; a hostile value (control
characters, a very long one) is shown whole and escaped; the dialog at
small terminal sizes.

### 26.6 `:save` in a project doesn't write through a symbolic link

Traced: `:save name` in a project writes `.tablecli/queries/name.sql`
with a plain write. A repository can ship `queries/name.sql` as a link
to a file outside it, or `queries` itself as a link to another folder;
saving over the listed query overwrites the link's target. Saved queries
need no trust (they are only text), so this works in an untrusted
project.

Reproduce: both forms, with the target in a temporary directory.

Fix: the write replaces the link instead of following it (a temporary
file renamed into place), and a `queries` folder that leads outside the
project is refused with a message saying why. Deleting already removes
the link, not its target: a test says so. Reading through a link stays
(it shows the user their own file).

Tests: both reproductions, the target unchanged; an ordinary save and a
save over an existing file as before. Unix only where links need it.

### 26.7 Saving connections keeps what was written to the file meanwhile

Traced: the connections file is read at start and written whole at every
save. A connection added by a second instance, a hand edit or a `git
pull` (the project's file) after the start is overwritten by the next
save of the first instance.

For the project's file there is more to it: tablecli keeps a trusted
project trusted after its own write. A write that merged in what a `git
pull` brought would trust content nobody was shown.

Reproduce: two `Profiles` loaded from one file, a change saved from each;
then through `App` with the file changed underneath it.

Fix: a save applies its one change (add, replace, remove) to the file as
it is now, not as it was read. A file that no longer parses is not
overwritten: the save fails saying so. The project's file, when it
differs from what was trusted, is not written and not trusted: the user
is told it changed and is asked again. Two instances saving at the same
moment both keep their change (a lock, or a retry on a changed file).

Tests: the reproductions; the unparseable file; the changed project
file; two threads saving different connections many times lose none.

## Processes

### 26.8 What `before_connect` and `ssh` started ends with tablecli

Traced:

- `before_connect` runs through `sh -c`. With more than one command
  (`a && b`, a pipeline) the shell stays and starts children; stopping
  the tunnel kills the shell only, and the children keep running and keep
  their port.
- The release build aborts on a panic, so nothing is dropped: an `ssh`
  tunnel and a `before_connect` process outlive a crash.

Reproduce: `before_connect = "sleep 300 | sleep 300"`, disconnect, look
for the processes; `--crash` with a tunnel open in a release build.

Fix: on Unix the command runs in a process group of its own and the
group is stopped (asked first, then killed). The panic hook stops what
was started before the crash is reported. Windows keeps what it does
today unless the same can be done there without code that was never run.
What can't be covered (tablecli itself killed with `SIGKILL`) is said in
the documentation of `before_connect`.

Tests: the first reproduction as a test (Unix); the panic hook's part as
far as a test can reach it, the rest by hand with a release build,
written down in this plan.

### 26.9 A plugin that doesn't answer `describe` is asked once

Traced: a connection's label is asked of the plugin with a wait of half
a second, and kept when it answers. When it doesn't (or fails) nothing
is kept, and the label is asked for again at every frame: the
connections dialog and the catalog stop for half a second a frame, for
every such connection.

Reproduce: a plugin that answers `hello` and never `describe` (the
plugin crate's tests have a scripted one); time two calls.

Fix: a failure is remembered like an answer (the fallback label is
used), so a plugin is asked once for a set of values.

Tests: the reproduction: the second call returns at once and starts no
process.

## Built

Four people worked in parallel, one per section (transactions in the
adapters; the run path; project files and saving; processes and
plugins), each on a branch of their own. All nine defects reproduced
before anything was changed. Where the work differed from the plan:

- **26.1** MySQL didn't reconnect at all: after a `KILL` every later
  statement failed for good. It now opens a new session, and `KILL QUERY`
  names the session that is running. On SQL Server the insert after the
  loss ran on a new session and committed on its own, as traced.
- **26.2** What the connection says travels with each statement's
  result (a run is usually a statement ahead of the screen, so asking
  when the result is handled would read the next statement's state).
  MySQL is told with every reply; after a failed statement it asks with
  `SHOW COUNT(*) WARNINGS`, which keeps the error for the user's own
  `SHOW WARNINGS`. A transaction the server opened without a `BEGIN`
  (`autocommit = 0`, implicit transactions, a savepoint in SQLite) is now
  shown as open.
- **26.2, SQL Server** was not right as first built. Asking
  `@@TRANCOUNT` after every statement doubled the round trips of a read
  and made `select … ; select @@rowcount` return 1 instead of the read's
  count. A second commit leaves the question out after a successful
  plain read while implicit transactions are off (learned in the same
  question, and once as a session is opened); a third makes a session's
  first statement no exception.
- **26.2, the message** was lost when the failing statement put its own
  error in the status line (after an earlier result set, or in an
  apply). Both are shown now, the transaction first.
- **26.3** The queue is the app's, not a lock in the run: a run that
  waited decides whether it opens a transaction when it starts, not when
  it was asked for (on MySQL a second `BEGIN` would commit the first).
  Import, an export that reads again, and explain take the turn too, but
  are refused while the connection is busy rather than queued. Catalog
  loads, counts and structure reads don't wait. The query timeout counts
  from the start of a statement, not from the wait.
- **26.4** After a failure past the first statement the rows are read
  again and the edits that weren't made are dropped: an applied `INSERT`
  has no key the grid knows, so keeping only the unmade ones wasn't
  possible. When the first statement fails the edits are kept.
- **26.5** The reproduction was code from the repository running: a
  library named by an ODBC `Driver=` path was loaded under
  `--trust-project` while the dialog said "they run no commands". The
  dialog lists every connection with every setting as written (secrets
  hidden), and separately the files a connection opens or loads, found
  from file options and from path-shaped values, without new option
  metadata (a plugin's options wouldn't carry it). It scrolls.
  `--trust-project` still shows nothing before trusting; its help says
  what trusting allows.
- **26.6** When `.tablecli` itself is a link the project is the folder
  it leads to, which is already what is opened, trusted and shown.
- **Found on the way:** the temporary file of a connections save had a
  name that could be guessed and was opened following links, so a
  repository could have a file of its choosing overwritten. Its name is
  random now and it is created new.
- **26.7** A save reads the file again under a lock and applies its one
  change. On Unix the lock is on the folder (no lock file in a
  repository); on Windows a lock file. A project file that changed
  underneath is not written and stays as reviewed for the rest of the
  run: the review comes at the next start, not at once.
- **Also fixed:** editing a project connection wrote this machine's
  absolute `path` into the shared file (since project connections could
  be edited, not since 25.7). The form shows and saves the path as the
  file has it.
- **26.8** `ssh` gets a group of its own too (a `ProxyCommand` was left
  behind, seen with a stand-in). The group is asked to end, then killed
  after half a second. A command that reads the terminal is told at once
  that it can't, instead of waiting out the 20 seconds. Windows is
  unchanged.
- **26.9** The question is asked once in the background and a late
  answer (a slow first start) is used when it comes. `parse_target`,
  called at every frame for Docker containers, keeps its answers too.

Checked after putting it together, on the combined code:

- in a pseudo-terminal: two tabs on one SQLite file (the second waits,
  Esc gives up the wait and the first run finishes, a waiting run starts
  by itself); manual commit on MySQL 8.4 with DDL (the mark, the message,
  the row seen from outside); a session killed from outside inside a
  transaction on MySQL 8.4 and SQL Server 2022 (reported, the mark
  cleared, a new transaction at the next run, nothing committed); the
  trust dialog for a project with an ODBC driver path, a foreign endpoint
  and commands, paged through; `:save` over a linked query and with a
  linked `queries` folder;
- two running instances saving to one connections file (both kept; the
  build from before the milestone keeps one), and a file broken by hand
  (not overwritten);
- `before_connect` with six shapes of command, headless: nothing left
  (the build from before: two processes); a release build crashed on the
  main thread and on a worker: nothing left (without the hook: three);
- fixes switched off again to see their tests fail: 26.3 (nine tests),
  26.4 (one), 26.2 on SQLite (two), 26.9 (one); the Postgres
  reproduction of 26.3 six times with the fix: six passes.

Not verified: everything for Windows (the lock file, the process code:
neither was compiled for it); the process groups and the stopped-command
check on Linux; saves at the same moment from two processes (tested with
threads).

## Not in this milestone

The rest of the two lists at the end of [milestone-25.md](milestone-25.md)
stays in the backlog. Seen while fixing, also for the backlog:

- Postgres: a failing exact count or explain inside an open transaction
  aborts it (reads that don't take a turn). A cancelled export's
  statement keeps running on the server.
- A run waits for a busy connection; an import, an export that reads
  again and explain are refused. A disconnect doesn't clear the queue at
  once.
- SQL Server: an apply that fails after the server ended the transaction
  itself (`XACT_ABORT ON`) says "ROLLBACK failed too". A session dropped
  by a plan and reopened by the next plan never reports a transaction it
  had. `@@ROWCOUNT` of a write is not visible to a later statement (as
  before).
- MySQL: `SHOW WARNINGS` after a read with a row limit shows nothing
  (the limit is reset in between).
- Postgres has its own copy of the "transaction lost" wording; core has
  one now.
- `INSERT OR ROLLBACK` in SQLite counts as the user's own rollback: no
  word that the transaction ended.
- `--trust-project` trusts without showing the review. Project files
  saved earlier with an absolute path are not repaired.
- A `before_connect` command that prompts from deeper in a pipeline
  still waits 20 seconds. Windows: only the shell is killed.
- A plugin that fails `parse_target` for a Docker container is started
  at every frame.
- Headless: a connections file that doesn't parse gives "not a saved
  connection" without saying the file couldn't be read.
- The app's tests run without a row limit, so Postgres' cursor path is
  only met by the one test that sets one.
