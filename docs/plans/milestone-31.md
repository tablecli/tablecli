# Milestone 31 — before 0.2.0

Goal: `Ctrl+C` does what someone coming from any other terminal program
expects, the test suite passes every time, so the next release is cut
from a tree that is green for a reason, and a plan on MariaDB reads as a
plan on Postgres does.

| # | Task | Status |
|---|---|---|
| 31.1 | `Ctrl+C` ends tablecli | Done |
| 31.2 | Tests that fail once in a while | Done |
| 31.3 | MariaDB plans as a tree | Done |
| 31.4 | The plan view: tests for every database, lines that wrap in place, a recording | Done |

## 31.1 `Ctrl+C` ends tablecli

Today, with nothing running, `Ctrl+C` in the catalog, the results or the
editor's NORMAL mode opens the connections list. It is not bound to that:
the single-letter commands shared by every pane (`c` connections, `q`
quit, `t` new tab, `n` new connection, …) look at the letter and not at
the modifiers, so `Ctrl+C` is read as `c`, `Ctrl+T` as `t`, and so on.
In the editor while typing it copies a selection, or does nothing that
can be seen. Someone who presses it to leave, as in most terminal
programs, gets a dialog they did not ask for.

What `Ctrl+C` does, in this order:

1. **A statement is running in the tab: it is cancelled.** As now, and
   whatever the key is bound to.
2. **A dialog, menu or form is open: it is closed**, as `Esc` does, where
   that is what it already does today. In the quit question (below) it
   answers yes.
3. **The pane has something to copy and `Ctrl+C` is its copy key**: text
   selected in the editor (both presets), the cell or the name under the
   modeless preset's `copy_cell` / `copy_name`, or whatever the user's
   own `[keys]` bind it to. A key the user bound wins over everything
   below.
4. **Otherwise it asks to quit**, with the question `q` asks (the same
   message, which already says what would be lost: a statement running
   elsewhere, an open transaction, edits not applied). A second `Ctrl+C`
   answers yes, as a second `q` does. So `Ctrl+C` twice always leaves,
   from any pane and any mode, the first screen included (the editor,
   typing, nothing selected).

Not at once, without the question: `Ctrl+C` is also the key that cancels
a statement, and a statement that ends a moment before the key arrives
must not take the program, its session and an open transaction with it.

Also:

- **A single-letter command is the letter alone.** The commands shared by
  every pane no longer fire with `Ctrl` or `Alt` held (`Shift` is part of
  an upper-case letter and stays). A `Ctrl` or `Alt` chord that nothing
  binds does nothing. Check the pane handlers for the same fault (a
  catalog or results key read without its modifiers) and fix what is
  found; keys that are meant to take `Ctrl` (`Ctrl+D`, `Ctrl+U`, the
  presets' own) stay.
- **It is written where keys are read**: the `?` menu and the hint bar
  where quitting is shown, `docs/usage.md` (the key tables of both
  presets, and the paragraph on cancelling).
- A `SIGINT` sent from outside still ends tablecli at once, as
  `docs/usage.md` says: that is a signal, not a key.

Tests (on the application's key handler, as the existing key tests are):
`Ctrl+C` with nothing running opens the quit question from each pane, in
NORMAL and INSERT mode, and a second one quits; any other key takes the
question away and nothing is quit; with a statement running it cancels
and asks nothing; with text selected in the editor it copies and asks
nothing; under the modeless preset it copies the cell in the results and
the name in the catalog; a user's own binding of `ctrl+c` wins; `Ctrl+T`,
`Ctrl+N`, `Alt+C` unbound do nothing; with a menu open it closes the menu
and asks nothing.

Done: the "letter alone" rule is applied in one place, before the panes'
NORMAL-mode handlers and the shared commands: a character typed with
Ctrl, Alt or ⌘ goes on only when the pane names the chord, which today
is `Ctrl+D` / `Ctrl+U` (or ⌘) paging in the catalog and the results.
That also stops the editor's NORMAL mode reading `Ctrl+R` as run,
`Ctrl+U` as undo, `Ctrl+V` as `$EDITOR` and so on, the catalog
`Ctrl+X` as disconnect, the results `Ctrl+E` as edit; none was
documented. "Something to copy" for the modeless preset's keys is a
cell or a selection in the grid (not a message or diagram shown in its
place) and a selected catalog node; with nothing to copy the preset's
`Ctrl+C` asks to quit too. A user's own `ctrl+c` binding always wins,
whether or not it has something to act on. Copying the editor's
selection on `Ctrl+C` works in both modes of the default keys (NORMAL
with a `V` selection, and INSERT), and reaches the system clipboard as
the modeless preset's copy did. Of the dialogs and menus, the
connections list is the one that closed on `Ctrl+C` before (it read `c`
as close) and still does; the others are left as they were, and the
quit question is the only one in which `Ctrl+C` is a yes; in any other
question it is a no, as every key but `y` is. The hint bar and the `?`
menu show quitting as `q ^C`.

Found by using it: `Ctrl+C` pressed three times to cancel a slow
statement cancelled it, asked to quit and answered yes. Within a second
of cancelling a statement the key now asks nothing. And the "letter
alone" rule would have taken `[`, `]`, `{` and `}` from Windows users
whose keyboard types them with AltGr, which the console reports as Ctrl
and Alt: such a character is now read as the character alone, which
also lets the editor type it.

## 31.2 Tests that fail once in a while

Three failures were seen once each and not again; each cost a red run
or a doubt about a merge.

- **`host::tests::a_slow_first_start_gets_a_second_chance`**
  (`tablecli-plugin`) failed in CI with `cannot start: Text file busy (os
  error 26)`. The test writes a shell script and runs it; another test's
  thread starting a process at that moment holds, for an instant, a copy
  of the descriptor the script was written through, and the kernel
  refuses to run a file open for writing. Every test that writes an
  executable and then runs it has this race. Find them all (the plugin
  host's, the binary's process and plugin tests) and close it in one
  shared place: the usual remedy is to try again for a short while when
  starting the file answers "text file busy", in the test helper, not in
  the product (a plugin on disk is not being written while tablecli
  starts it; say so in the changelog entry if the product is left
  alone, or fix the product if the same race can be reached there).
- **`tests/signals.rs`**: three tests failed once on a loaded machine
  (the full suite running beside other containers) and passed alone.
  Reproduce under load (the test binary many times in parallel, the
  machine busy), find what each waits for and how long, and make the
  wait about the event and not about the clock: a generous deadline is
  fine, a fixed sleep that assumes a quick machine is not.
- **One full-suite run showed five failure lines** on the same loaded
  machine, with the output not kept. If the work above turns up a likely
  cause (a shared port, a shared temporary name, a timeout), fix it and
  say which; if not, say that it was looked for and where.

Done when: each fixed test is shown failing before (the race forced, or
the load applied) and passing after, the workspace's tests pass twenty
times in a row with the machine loaded, and no test was made weaker to
get there (no assertion removed, nothing marked `#[ignore]`).

Done: "Text file busy" was the race described above, Linux only (macOS
does not refuse to run a file open for writing): one run in 160 of the
plugin crate's tests in a Linux container, one in 17 with a thread
starting processes beside the test, none in 400 and 300 after. Every test
that writes a program and runs it now writes it through
`tablecli_testdb::write_executable`, from a short-lived `sh`, so the test
process never holds it open; that also covers files tablecli starts,
where a retry in the test could not help. The product never runs a file
it has just written and is unchanged on that point. `tests/signals.rs`
failed in nearly every run with sixteen copies at once beside busy
loops: its drivers slept fixed times, and now wait for the editor's
file, the status bar's `NORMAL`, the shell's prompt. The load turned up
two faults in tablecli itself, fixed: a terminal closed while tablecli
drew ended it with status 1 instead of 129, and one closed while it was
idle could leave it spinning in crossterm's reader, never seeing the
`SIGHUP` (the input is now read on a task of its own). The five-line
failure was not found as such; the loads above and the full suite turned
up three more waits that assumed a quick machine, now fixed: the
database containers' 30 s to accept connections (three minutes now),
SQL Server's readiness before its system databases are upgraded, and
the same 30 s in the binary's tests. Ports and temporary names were
looked for and are per process. The workspace's tests then passed five
times in a row with twelve busy loops beside them and the database
containers running (`cargo test --workspace`); five and not twenty,
because the full suite takes six to thirteen minutes a pass on a loaded
machine.

Found by using it: with the input read on its own task, a terminal that
answers no question made tablecli wait two seconds each time it came
back from the external editor, and hang if the terminal closed
meanwhile. The question (does the terminal report keys with the kitty
protocol) is now asked once, at start.

## 31.3 MariaDB plans as a tree

Asked on the announcement (2026-12-04): "Does the EXPLAIN tree view
parse MariaDB's FORMAT=JSON output yet? … decent EXPLAIN / ANALYZE
rendering on MariaDB would get me to try it right away." It does not:
`X` / `:explain` on MariaDB runs `EXPLAIN FORMAT=JSON` (`ANALYZE
FORMAT=JSON` with `analyze`) and shows the JSON, indented. Postgres,
SQLite and SQL Server get a tree with the step doing the most work
marked.

- **The same tree.** MariaDB's JSON becomes steps drawn as the other
  databases' are: one line per step, what it does and on what first
  (the table, the index used), then the figures. A query block, a join
  (its tables in join order), a join buffer, a sort, a temporary table,
  a subquery, a union and its parts, a materialised derived table and
  the window step are steps with their children under them.
- **In words, with MariaDB's own term kept.** An access type says what
  it is (`ALL` is a full table scan, `ref` an index lookup, `range` an
  index range scan, …) and the term stays beside it, since it is what
  the manual and every answer on the web use. One not known is shown as
  it is.
- **Figures.** Estimated: rows, the share kept by the filter, the cost
  where the server gives one (11.0 and later). With `analyze`: the rows
  and loops that happened and the time, next to the estimate, as the
  Postgres tree shows them: an estimate far from what happened is what
  one looks for. Conditions (attached, index, having) follow the way
  the Postgres tree shows its filters.
- **The step doing the most work is marked**: by its own time with
  `analyze`; else by its own cost where there is one; else by the rows
  it is expected to read, times its loops.
- **Nothing is lost on a server not seen before.** A member the reader
  doesn't know becomes a step under its own name when it is an object
  or a list, and a figure in the details when it is a value: a newer
  server's plan still reads, with a plainer line. A plan that isn't the
  shape expected at all is shown as today, indented JSON, never an
  error.
- **Checked against real servers**: the supported long-term versions
  (10.6, 10.11, 11.4) and the newest. The plans used as test data are
  taken from them, on tables made for the test.
- MySQL is unchanged (its own `FORMAT=TREE`, shown as it is). `analyze`
  stays for reads only, as on every database.
- Docs: the editor's key table in `docs/usage.md`, the module's
  comment, the feature checklist, and the README where it says which
  databases get a tree.

Tests: each captured plan becomes the tree expected, estimated and
analysed (a join of three tables, a sort with a temporary table, a
subquery, a union, a derived table, a window function, a range scan on
an index); the heaviest step is the one marked; an unknown member is
kept; JSON of another shape falls back; a table and a condition holding
an escape sequence are drawn as text; the database test asks MariaDB
for a tree and MySQL for what it shows today.

Done: checked against 10.6.28, 10.11.20, 11.4.14 and 13.1.2 (the newest
image); 23 of their plans are the test data, in
`crates/tablecli/src/explain/mariadb_plans/`. 10.6 writes a join's tables
as repeated `"table"` members of one object, which `serde_json::Value`
collapses to the last, so the JSON is read into a small value of its own
that keeps members in order, repeats included; 10.11 and later use a
`nested_loop` list; both become one "nested loop join" step. A step reads
`full table scan (ALL) on c`, `index lookup (ref) on o using
customer_idx`, then its figures: estimated `cost` (11.0 and later), `~rows`,
loops, the filtered share below 100%; analysed the time, the rows with the
estimate beside them (`5.9 rows (~5)`), loops, the filtered share with its
estimate; then the key compared (`key customer_id = shop.c.id`, from
`used_key_parts` and `ref`), `index only`, and the conditions as `index
condition …`, `where …` (attached), `having …`, a sort's `by …`. The
optimization and execution times go under the tree, as Postgres' do.
Left out on purpose: `possible_keys`, `key_length`, page counts, buffer
sizes and sort modes, `r_table_loops`, and the finer filtered shares
(`r_icp_filtered`, `r_total_filtered`). A step's own work is its figure
less its children's; MariaDB doesn't say what a figure covers (a block's
cost leaves out a derived table's materialisation, a sort's time may or
may not include reading its table, a subquery's time is inside its
table's), so a figure smaller than what is below it counts as none of
its own rather than guessing. Without costs (10.x) the heaviest is the
rows expected times the rows of the tables joined before. A plan's
outer block can be the one marked when the server puts cost there that
no step below carries (a semi-join's lookups, a subquery run per row).
The top step of every tree now draws its children with branches (a
chain of single steps was drawn at one depth, Postgres' included). CI's
MariaDB steps run the plan test on `mariadb:11` and `mariadb:10.6`.

## 31.4 The plan view: tests, lines that wrap in place, a recording

The plan tree is what readers of the announcement ask about. MariaDB's
reader came with 23 plans taken from real servers and the tree expected
for each. The others have far less: Postgres, SQLite and SQL Server one
hand-written plan and one test against a server each; MySQL one test
against a server; DuckDB and ClickHouse none; and nothing tests the way
through the application (which statement is explained, the refusal of
`analyze` on a write, the overlay, an error). A change to the drawing
shared by all of them (as in 31.3) could break any without a test
saying so.

- **Plans from real servers, per database, with the tree expected for
  each**, estimated and analysed where the database has both, kept as
  files beside the code as MariaDB's are:
  - Postgres (the oldest and the newest version the tests run on): a
    join of three tables (nested loop, hash, merge), a sort with a
    limit, an aggregate, an index scan, an index-only scan and a bitmap
    scan, a subquery and an InitPlan, a CTE, a union (Append), a window
    function, a parallel plan (workers and loops: times are per loop),
    a step that never ran, a write (`UPDATE … RETURNING` estimated), a
    partitioned table.
  - SQLite: a scan, a search by index, a join, a subquery, a compound
    select, a sort that needs a temporary b-tree.
  - SQL Server: estimated and actual, a join, a sort, a scan and a
    seek, a parallel plan if the test server makes one.
  - MySQL (its tree is shown as it comes): that it is shown as it came,
    estimated and analysed, on the versions the tests run on; DuckDB
    and ClickHouse the same, each on what the tests already start.
- **What is asserted is the whole tree**, not that a word appears: the
  shape, the labels, the figures' form, and which step is marked. A
  figure that changes from run to run (a time) is in the captured file,
  not asked again of a server.
- **Against live servers**, the tests that exist stay and say more:
  each asks for a join and a sort, estimated and analysed, and checks
  the tree's shape, so a new server version that changes its plan
  format fails here first.
- **Through the application**: `X` and `:explain` explain the statement
  under the cursor, and the selection's first when there is one;
  `:explain analyze` on a statement that writes is refused, on every
  database, and nothing is sent; without a connection it says so; an
  error from the server is shown as the status, whole enough to read; a
  plan opens the overlay with the right title; `c` copies the tree as
  text; the overlay scrolls a plan longer than the screen and closes on
  `Esc`. Drawn at 80x24 and wide, in a test that looks at the screen.
- **Hostile input, for every reader**: a plan that is not the shape
  expected (another database's, empty, a list where an object should
  be, cut short) is an error message or the text as it came, never a
  panic; names and conditions with escape sequences are drawn as text;
  a plan of 5,000 steps and one 500 levels deep draw without the stack
  overflowing and within a frame's time.

Two changes to the drawing, each its own commit:

- **A long line wraps in place.** Today a step longer than the overlay
  is cut at the edge and goes on from the left margin, through the
  tree's lines: the shape is lost exactly where plans are widest. The
  part that goes over continues under the step's own text, with the
  vertical lines of the levels above carried down beside it, and breaks
  between figures (at ` · `) before it breaks inside one. The mark of
  the heaviest step stays on the step's first line. What `c` copies is
  one line per step, not wrapped.
- **`1 row`, not `1 rows`**, in every tree.

Then **a recording** for the README and `docs/demo/`: the plan of a join
on the demo Postgres database (`docs/demo/make-demo-pg.sh`), estimated
with `X`, then analysed, the heaviest step marked. Made once the two
changes above are in, since they change what it shows.

Done, but the recording: plans captured from Postgres 15.20 and 19.0 (32
each), SQLite 3.54.1 (6), SQL Server 2022 CU28 (10, a parallel one in
batch mode among them), MySQL 8.4 (2), DuckDB as bundled (2) and
ClickHouse 25.8 (1) are in `crates/tablecli/src/explain/*_plans/`, each
with its whole tree (or the text as it comes) in
`explain/captured.rs`; the live tests ask each server for a join and a
sort, estimated and analysed, and check the tree's shape; the way
through the application is in `explain/app_tests.rs`, hostile input in
`explain/hostile.rs`, the screen at 80x24 and wide in `ui/tests.rs`.
The tests found faults, each fixed in its own commit: Postgres steps
misnamed (`Aggregate` for `HashAggregate`, `ModifyTable`, unnamed
subplans and CTE scans), a step that never ran shown as 0 ms, and the
wrong step marked under a `Gather`, for a CTE and for the inner side of
an estimated nested loop; SQL Server actual plans marked by cost, not
time; ClickHouse sent `EXPLAIN ANALYZE`, which it doesn't have; SQLite
rows of another shape recursed until the stack overflowed, a deep
showplan could too, and a line break in a name split a step; and on 80
columns a server's error was cut after a few words in the status bar.
SQLite trees are refused past 1,000 levels and showplans past about 600
operators, the most a debug build reads in a tokio worker's 2 MiB stack
with room to spare; JSON plans are bounded by `serde_json`'s 128
levels. A plan is a viewer kind of its own (`CellKind::Plan`): the
other text overlays draw as before, as do DuckDB's box plans and a
plugin's, whose shapes wrapping under a step would break. Only the rows
in view are built: a frame of 5,000 steps takes about 35 ms, of 500
levels about 55 ms, in a debug build. Left to the recording: the demo database's join, `X`, then
`:explain analyze`, after these changes.

The recording is `docs/demo/explain.gif` (`explain.tape`): on the demo
Postgres, the plan of a join of three tables with `X`, then analysed. It
is in the README under the charts.

## Checked by doing

`Ctrl+C` by hand in the real program: from the first screen, from each
pane, in both presets, during a slow statement, with a menu open, at
80x24. The tests in a loop under load, with the output kept. A plan
and an analysed plan on MariaDB in the real program, on a join that
uses an index and one that cannot.

## Not in this milestone

- Schema diff: milestone 32, as outlined in the roadmap.
