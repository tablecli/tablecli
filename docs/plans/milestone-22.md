# Milestone 22 — the rest of the review

Goal: three faults the review before milestone 20 found and left in the
backlog are fixed, and Windows, which ships untested, gets a CI job.

| # | Task | Status |
|---|---|---|
| 22.1 | A row limit stops the query on MySQL, and on SQL Server if it can be done without changing any answer | Done (MySQL; SQL Server left as it is: `SET ROWCOUNT` changes answers, ADR 0019) |
| 22.2 | The editor is tokenised when its text changes, not on every frame | Done |
| 22.3 | `SIGTERM` and `SIGHUP` end tablecli like quitting does: tabs saved, terminal restored, SSH tunnels closed | Done |
| 22.4 | CI: a Windows job (build and tests without containers), and a way to start CI by hand | Done (the job has not run yet: CI is off until the repository is public) |

## 22.1 A row limit that stops the query

The grid keeps at most the row limit (10,000 by default). Postgres reads
a limited statement through a server-side cursor, so the server never
produces the rest (ADR 0013). MySQL and SQL Server stop keeping rows at
the limit but go on reading: `drop_result()` in the MySQL adapter and the
loop in the SQL Server adapter's `stream` read every remaining row off
the wire before the session can take the next statement. `select * from
big_table` shows 10,000 rows at once and then says "running" until the
whole table has crossed the network.

- **MySQL / MariaDB:** `sql_select_limit` is made for this: it caps the
  rows a top-level `SELECT` returns, and doesn't apply to statements
  inside stored programs, to subqueries, or to a `SELECT` with its own
  `LIMIT`. Set it for the session to the sink's limit plus one (the
  probe that tells "exactly the limit" from "more") when a statement runs
  with a limit, and back to `DEFAULT` when one runs without (headless
  export, a re-run for export). Keep track of what the session has, so an
  unchanged limit costs no round trip. The side connection for catalog
  queries is not touched. Verify on the server, not from memory, that it
  behaves as described (a `SELECT` in a stored procedure, a subquery, a
  `UNION`, `INSERT … SELECT`, an explicit `LIMIT` above and below).
- **SQL Server:** ADR 0012 rejected `SET ROWCOUNT` because it also limits
  `UPDATE` and `DELETE`. It could still be set only around statements that
  are plain reads (first word `SELECT` or `WITH`, and nothing the
  read-only guard calls a write) and reset to 0 right after. Before doing
  that, find out on a real server whether `ROWCOUNT` changes the *answer*
  of any read: an aggregate over a multi-statement table-valued function
  (whose body inserts rows), a view, a scalar function in the select
  list, a subquery. If any answer changes, do not ship it: a slow query is
  better than a wrong count. Then either find another way that keeps the
  session (the reply still has to be read to its end; cancelling with an
  attention costs the session, see ADR 0012) or leave SQL Server as it is
  and record what was tried in a new decision record that amends 0012.

Built: MySQL as described, and in addition a statement that names
`sql_select_limit` hands the variable to the user for the rest of the
session (the adapter stops managing it). SQL Server is left as it is:
`ROWCOUNT` changes the count over a multi-statement table-valued function
and in scalar functions, and an API server cursor can run a slower plan
([ADR 0019](../decisions/0019-row-limit-on-the-server.md)). Its test
checks instead that a limited read of such functions counts everything.

Found in review before merging: the cap also cut the file of a `SELECT …
INTO OUTFILE`, put a `Limit` into `EXPLAIN`'s plan and made a locking
read lock fewer rows. Only plain reads are capped now; DML keeps the
session as it is and everything else runs with the cap lifted (the
amendment in ADR 0019).

Done when: an integration test per adapter shows a limited `SELECT` over
a large table returning in a time that doesn't grow with the table (or
counts rows read off the wire), that the limit plus one probe still
reports truncation correctly, that statements without a limit and
statements inside procedures are unaffected, and that DML is never
limited.

## 22.2 The editor is tokenised when its text changes

`Editor::highlight` (`crates/tablecli/src/ui/editor.rs`) joins every line
of the buffer into one string and tokenises all of it on every frame,
whether or not anything changed, and every mouse move is a frame. With a
large file open (the limit is 10 MB) each frame costs tens of
milliseconds.

- Tokens are kept with the text they were made from and made again only
  when the text or the dialect changes. Knowing that the text changed must
  not itself cost a pass over the buffer on every frame.
- When they are made again, only as far as the last visible line: the
  lexer needs what comes before a line (an open string or comment), not
  what comes after.
- What is drawn is unchanged: the existing highlight tests pass as they
  are.

Done when: a test shows that drawing many frames of an unchanged buffer
tokenises once, and that an edit is picked up on the next frame; a
measurement (in the changelog entry) of the per-frame cost before and
after with a buffer of some megabytes, at the top and at the end of it.

Built as described. Found in review before merging: the kept tokens held
the theme's styles, so a change of theme didn't show until the next edit;
they hold token kinds now, coloured at each frame.

## 22.3 Signals

`kill`, closing the terminal window or losing an SSH session end tablecli
with the default action of the signal: the terminal is left in raw mode
on the alternate screen with mouse reporting on, tabs changed in the last
two seconds aren't saved, and `ssh -N` tunnel children stay behind (they
are killed in `Drop`, which doesn't run).

- In the TUI, `SIGTERM` and `SIGHUP` (and `SIGINT` sent from outside, which
  the keyboard can't send in raw mode) leave the event loop the way
  quitting does: tabs saved, terminal restored (harmless when the terminal
  is gone), connections and tunnels dropped. The exit status says which
  signal it was (128 plus its number), as a shell expects.
- Headless (`-e`, `-f`): the running statement is cancelled and tunnels
  are closed before exiting with that status.
- tokio's `signal` feature (tokio is already a dependency); Unix only,
  Windows keeps its behaviour.

Done when: a test runs the real binary, sends it `SIGTERM` and finds the
expected exit status and, for the TUI, the sequences that leave the
alternate screen and turn mouse reporting off in what it wrote (a
pseudo-terminal is needed for the TUI: the test may use `python3`'s `pty`
as the plugin tests use `python3`, and skip without it); a tunnel's child
process is gone after the signal.

Built as described, and in addition: headless waits for the cancelled
statement to end before closing its tunnel (a cancel sent through a tunnel
closed at once was lost); every tunnel process still running is stopped at
exit; a closed terminal ends with status 129 instead of aborting (ratatui's
drop panicked writing to it); and a `SIGINT` that arrives while the
external editor has the terminal doesn't end tablecli. Found in review
before merging: a headless run waiting in a write to a full pipe no longer
ended at a signal; a task on the runtime's worker threads ends it six
seconds after one.

## 22.4 Windows in CI

The release builds a Windows binary that no test has ever run on Windows.
A `windows-latest` job builds the workspace and runs the tests that need
no container (GitHub's Windows runners can't run the Linux images the
server tests use, so `TABLECLI_TEST_CONTAINERS=0`). `workflow_dispatch`
lets CI be started by hand, for one run while the repository is private.
What the job finds is fixed as it comes.

## Found while doing this

- Headless output that can't be written (a full pipe nobody reads) blocks
  the run where it prints, so a signal isn't seen until the write goes
  through. (Fixed before merging: with signals caught, `kill` no longer
  ended such a run at all. It is now ended six seconds after the signal.)
- While the external editor or the shell (`Ctrl+Z`) has the terminal, the
  TUI acts on a signal only when it gets the terminal back. (Fixed in
  [milestone 23](milestone-23.md), which also found that `kill %1` after
  `Ctrl+Z` no longer ended tablecli at all.)
- Other messages headless writes to stderr (`stopped at N rows`, `N rows
  affected`) use `eprintln!`, which panics when stderr is gone.
- Quitting the TUI (or a signal) while a statement runs doesn't cancel it
  on the server; through a tunnel the server notices only when the
  statement ends.
- Stopping a `before_connect` command stops the shell that runs it, not
  the programs it started without `exec`.
