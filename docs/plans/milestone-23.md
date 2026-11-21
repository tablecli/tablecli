# Milestone 23 — what milestone 22 left open

Goal: three things milestone 22 found and did not finish. A signal is
acted on even when another program has the terminal, the tunnel closed at
exit has a test in the TUI, and a row limit on MySQL no longer cuts short
a read that visibly does something for each row.

| # | Task | Status |
|---|---|---|
| 23.1 | A signal is acted on while the external editor, or the shell after `Ctrl+Z`, has the terminal | Done |
| 23.2 | Test: a signal in the TUI with a statement running through an SSH tunnel closes the tunnel | Done (and one for a tunnel still opening) |
| 23.3 | MySQL: a read that visibly has side effects is not capped by the row limit | Done |

## 23.1 A signal while another program has the terminal

22.3 made `SIGTERM` and `SIGHUP` end the TUI like quitting does. The
event loop is where the signal is seen, and the loop doesn't run while
tablecli waits for the external editor or is stopped after `Ctrl+Z`. Two
faults follow:

- **After `Ctrl+Z`, `kill %1` did not end tablecli** (it did before 22.3).
  The shell sends `SIGTERM` and then continues the job in the background.
  tablecli took the terminal back first (raw mode, alternate screen), and
  a background job that changes the terminal's settings is stopped by the
  kernel (`SIGTTOU`): the shell showed it as "suspended (tty output)" and
  it stayed, signal pending, until brought to the foreground.
- **With the external editor open, a signal waited for the editor to be
  closed.** A closed terminal window ended the editor, so that case
  resolved itself; a `kill` did not.

Changes:

- After being continued, tablecli waits a moment (50 ms) for a signal
  that came with the continue before it touches the terminal. If one is
  there it ends as for any signal: tabs saved, tunnels closed, exit
  status 128 plus the signal. The terminal is the shell's and is left
  alone: `terminal::restore` does nothing when tablecli has not put the
  terminal in its own mode.
- The external editor is no longer waited for in one blocking call: it is
  started, and the loop looks every 20 ms whether it has ended, and for a
  signal in between. On a signal the editor is sent `SIGTERM`, given two
  seconds, then killed; its temporary file is removed; tablecli ends as
  above. The terminal is the editor's until it ends, so it is put back by
  the editor, not by tablecli.
- `SIGINT` is still not acted on in either state: `Ctrl+C` in the editor
  goes to the whole foreground process group and belongs to the editor.

Tests (`crates/tablecli/tests/signals.rs`, in a pseudo-terminal):

- an editor that stays open (it sleeps), `SIGTERM` to tablecli: exit
  status 143 within the minute, the editor's process gone, its temporary
  file gone, the tab typed before saved;
- a shell with job control (`bash`) running tablecli: `Esc`, `Ctrl+Z`,
  `kill %1`: the shell reports `Exit 143`, the process is gone, the tab
  is saved.

Both fail with the check for a signal taken out. The driver the tests
share now ends a process that outlives its signal by half a minute, so a
regression fails the test and does not hang it.

Not covered: an editor started through a shell that does not `exec` it
is not the process that gets the `SIGTERM`. `sh -c` with a single command
execs it in the shells checked (bash, dash), so `vim` or `nvim` given by
name is reached; a wrapper script that starts the editor as a child and
does not pass signals on is not.

Found in review (a second reader went over the branch before merging):

- **The 50 ms were a bet.** If the signal of a `kill %1` showed up later
  than that (a loaded machine), tablecli took the terminal back from the
  background and was stopped for good, the fault this task set out to
  fix. `bg` after `Ctrl+Z` got there every time, without any timing. The
  terminal is now taken back only when tablecli is its foreground job
  (`tcgetpgrp`, through `rustix`, which crossterm already brings in);
  until then it waits for a signal and looks again every 50 ms. Tests:
  `Ctrl+Z`, `bg`, `kill %1` ends the job (fails with the check out); `fg`
  draws the screen again and a signal then ends it (fails if tablecli
  never thinks itself in the foreground).
- **An editor that had to be killed left the terminal as it had it**
  (raw, no echo, the alternate screen), and tablecli, which no longer
  holds the terminal at that point, put nothing back. After a kill by
  force it now resets the terminal (`stty sane`, leave the alternate
  screen, show the cursor). Test: an editor that ignores `SIGTERM` in raw
  mode; the terminal is in line mode afterwards (raw without the reset).
  If the editor can't be waited for, it is killed, not left running.

## 23.2 The tunnel at exit, in the TUI

22.3 has a test that a signal cancels the statement and closes the tunnel
in headless mode. The TUI takes another path out (the event loop returns,
the runtime is shut down without waiting, then the tunnels are stopped),
and that path has no test with a statement still running on a session
that holds the tunnel.

- The real TUI in a pseudo-terminal, connected to Postgres through
  `--ssh` with a stand-in for `ssh` first on `PATH` (the one the headless
  test uses: it forwards the port and logs its process id).
- Type a statement that sleeps, run it, wait until the server shows it
  running, send `SIGTERM`.
- Check: exit status 143, and the stand-in's process is gone.

Built: two tests, because the first turned out not to depend on the
call it was written for.

- **A statement running through the tunnel** (Postgres in a container):
  as planned. The server shows the statement as a fetch from the cursor
  the row limit puts it in, so the test looks for a fetch that is asleep.
  It passes with `tunnel::close_all()` taken out of the TUI's way out:
  the runtime drops the task that holds the connection, and the drop
  stops `ssh`. Nothing promises that drop happens before the process
  ends, which is why the call is there; the test holds the behaviour,
  not the call.
- **A tunnel still opening** (no server needed): the stand-in writes its
  process id and never opens the forward, like an `ssh` still logging
  in. The thread waiting for the forward holds the process and is not
  waited for at exit. Exit status 143 at once (not after the twenty
  seconds the wait would take) and the stand-in gone. This one fails
  without the call: "ssh is still running".

The stand-in ignores `SIGHUP`: in the tests' pseudo-terminal tablecli
leads the session, and the end of a session's leader hangs up every
process in it, which would stop the stand-in whatever tablecli did. Run
from a shell, tablecli leads no session and `ssh` gets no such signal.

## 23.3 MySQL: side effects under the row limit

Since 22.1 a plain read on MySQL runs with `sql_select_limit` set, so the
server stops at the limit. A function in the select list is then called
only for the rows produced: `select log_visit(id) from t` over a million
rows ran the function a million times before 22.1 and runs it 10,001
times now. Recorded in ADR 0019 as what stays.

Where the statement itself shows that it does something per row, it is
run without the cap, as before 22.1:

- it calls a stored function (the names come from
  `information_schema.ROUTINES`, read on the catalog connection and kept
  for a short while; a statement that creates, alters or drops a routine
  forgets them);
- it assigns a user variable (`:=`);
- it calls a built-in that changes state: `GET_LOCK`, `RELEASE_LOCK`,
  `RELEASE_ALL_LOCKS`, `LAST_INSERT_ID` with an argument, `NEXTVAL`,
  `SETVAL`.

What can't be seen stays capped: a function called inside a view the
statement reads. Postgres, SQLite and DuckDB already stop computing rows
at the limit (a cursor, or rows produced on demand), so this makes MySQL
the one adapter that runs such a statement to the end; it is the choice
that changes nothing for a statement written before 22.1.

Tests: unit tests for what is and is not seen as a side effect; on a
server (MySQL 8.4 and MariaDB 11), a function that inserts a row per
call, run under a limit, has been called for every row.

Built as planned, with two differences found on the way:

- A stored function declared `NO SQL` or `READS SQL DATA` does not lift
  the cap: its author has said it changes nothing, and a schema with pure
  helper functions keeps its fast reads. One declared nothing does lift
  it (`CONTAINS SQL` is the default and says nothing). On a server with a
  binary log a function can't be created without `DETERMINISTIC`, `NO
  SQL` or `READS SQL DATA`; the test's writing function is declared
  `DETERMINISTIC` only, the least that gets past that.
- The names are forgotten by any statement that is neither a plain read
  nor a plain edit, not only by one that names a routine: simpler, and it
  covers a `CALL` that creates one.

Each part was taken out in turn to see the server test fail (6 where 100
is expected): the lookup, forgetting the names after a `CREATE`, the
assignment, the built-ins. Recorded in
[ADR 0019](../decisions/0019-row-limit-on-the-server.md).

Not covered: a function inside a view, loadable functions (UDFs), and a
function created in another session in the last minute.

Found in review:

- **Every statement that wasn't a plain read or edit forgot the names**,
  so `SHOW`, `EXPLAIN` or `DESCRIBE` between two reads meant reading them
  again each time. Only what may change the functions forgets them now:
  `CREATE`, `ALTER`, `DROP`, `CALL`, `EXECUTE`, `GRANT`, `REVOKE`, a
  statement with an executable comment (`mysqldump` writes `CREATE
  FUNCTION` in those) and one that can't be told.
- **Reading the names had no limit on its time**, while the statement
  held the session: with the side connection busy (a catalog load) or
  slow to open, the statement waited, and a cancel in that time found
  nothing running to stop. The read now gives up after three seconds and
  the statement runs uncapped; "could not be read" is tried again after
  ten seconds, not a minute. The side connection is taken out while in
  use and put back after success, so a read given up half-way leaves no
  connection in an unknown state behind.

  Test (added after the review, MySQL 8.4 and MariaDB 11): the adapter
  connects through a forwarder in the test that can hold back what the
  server says on the side connection. With it held, a read that calls a
  function runs after three seconds, uncapped (the function counts its
  calls: 100); the next one doesn't wait; ten seconds after the side
  connection answers again reads are capped again and the catalog loads.
  It fails with the limit on the wait taken out (the statement never
  runs), with the ten seconds made a minute (still uncapped), and with
  the side connection kept after a read given up half-way: the next
  query on it got the old answer, and the catalog load after that an
  error (`can't parse: buf doesn't have enough data`).
