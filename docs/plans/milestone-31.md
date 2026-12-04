# Milestone 31 — before 0.2.0

Goal: `Ctrl+C` does what someone coming from any other terminal program
expects, and the test suite passes every time, so the next release is cut
from a tree that is green for a reason.

| # | Task | Status |
|---|---|---|
| 31.1 | `Ctrl+C` ends tablecli | Planned |
| 31.2 | Tests that fail once in a while | Planned |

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

## Checked by doing

`Ctrl+C` by hand in the real program: from the first screen, from each
pane, in both presets, during a slow statement, with a menu open, at
80x24. The tests in a loop under load, with the output kept.

## Not in this milestone

- Schema diff: milestone 32, as outlined in the roadmap.
