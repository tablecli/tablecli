# Milestone 27 — tests wait for the work, not for quiet

Goal: no test of the binary takes "no message for 300 ms" to mean the
background work is done.

On 2026-12-01, the first day CI ran on every push, three tests failed
this way on a busy machine and passed when run again:
`a_failed_apply_rolls_back_and_keeps_the_edits`,
`saves_at_the_same_moment_lose_nothing` (a lock timeout, the same family)
and `count_and_drop_from_the_menu`. Each was fixed where it failed. About
110 calls in 14 files still wait the same way, and CI is now a required
check for pull requests: a contributor can't tell such a failure from one
their change caused.

Test code only. If a conversion seems to need a change to the app, the
task stops there and says why.

| # | Task | Status |
|---|---|---|
| 27.1 | Helpers that know when the work is done | Done |
| 27.2 | Every test of the binary uses them | Done |
| 27.3 | The two one-off fixes of 2026-12-01 use them too | Done |
| 27.4 | The MySQL integration test's `pump` | Done |
| 27.5 | Checked on a machine made slow on purpose | Done |

## 27.1 Helpers that know when the work is done

Every piece of background work in the app is a task that holds a clone of
the app's message sender until it has sent its last message
(`App::tx`; the only sender that outlives a task is the app's own). So a
test can ask the receiver: `rx.sender_strong_count()` is 1 exactly when
no task is left, and then an empty queue means nothing more will come.
Tried on `catalog_menu`'s tests before this plan was written: they pass,
in 0.01 s instead of 1.5 s.

A test-only module, `crates/tablecli/src/test_support.rs`:

- `settle(app, rx)`: handles messages until no background task is left
  and the queue is empty. No fixed wait. Panics after 30 s, saying how
  many senders are still alive, so a task that never ends is a clear
  failure and not a silent pass.
- `pump_until(app, rx, what, condition)`: handles messages until
  `condition(app)` holds; panics with `what` after 30 s. For a test that
  looks at the app while work is still running (a query left running to
  cancel it, a connection attempt that hangs).
- `pump_for(app, rx, duration)`: handles messages for a fixed time. Only
  where the passing of time is what the test is about (nothing happens
  within…), with a comment at the call saying so.

The order inside `settle` matters and has a test: read the sender count
first, then look at the queue once more, because a task sends its last
message before it drops its sender.

Tests of the helpers themselves: a task that answers after a pause longer
than the old 300 ms is waited for; a chain (one answer starts the next
task) is followed to its end; a task that never ends makes `settle` fail
with its message (with a short limit, so the test is quick).

## 27.2 Every test of the binary uses them

The local `pump` helpers and inline loops in `browse.rs`,
`catalog_cache.rs`, `catalog_menu.rs`, `columns.rs`, `connections.rs`,
`edit.rs`, `erd.rs`, `references.rs`, `search.rs`, `structure.rs`,
`tabs.rs`, `transactions.rs`, `view.rs`, `ui/tests.rs` and
`ui/hostile_tests.rs` go; each call becomes `settle`, or `pump_until`
where work is meant to be still running at that point, or `pump_for`
with its reason. A test that keeps its own clone of the sender says so
to the helper (the count of senders that are not tasks).

One commit per file or small group of files. After each: the file's
tests pass ten times in a row.

## 27.3 The two one-off fixes of 2026-12-01 use them too

`pump_quiet` in `edit.rs` and the loop after the drop in
`count_and_drop_from_the_menu` were written before the helpers existed.
They become `settle` where it covers them, so there is one way to wait.

## 27.4 The MySQL integration test's `pump`

`crates/adapters/tablecli-mysql/tests/mysql.rs` has a `pump` of its own.
It is read first: if it waits for quiet, it gets the same treatment with
what that test has at hand (it has no `App`); if it doesn't, the task
records that and changes nothing.

Done: that `pump` is not a wait. It copies the bytes of one direction of
a forwarded TCP connection, so the test can hold the adapter's side
connection; it ends when either end closes. Nothing to change.

## 27.5 Checked on a machine made slow on purpose

Not by the implementer. With a pause added by hand before the answers of
the app's background tasks (catalog loads, the end of a run), longer than
the old 300 ms: the old tests fail, the converted ones pass. The pause is
not committed. The time of `cargo test -p tablecli --bin tablecli` before
and after is recorded in the changelog.

Done, with a pause of 400 ms before ten answers of background tasks
(catalog loads, the end of a run, the answers behind the diagram, the
structure page, references and a connection opening):

- The old tests: 25 fail, and `sqlite_file_tools` never ends (it walks
  down a catalog that had not loaded yet, in a loop without a limit).
- The converted tests: 364 of 365 pass. The one that failed,
  `declining_a_preview_over_unapplied_edits_leaves_the_tab_as_it_was`,
  was not a wait for quiet: it waited for any hit in the catalog search,
  and the database's node is a hit before its tables are loaded. It now
  waits for the table. With that, 365 of 365, three runs in a row.
- The loop in `sqlite_file_tools` has a limit, so a catalog without the
  node is a failure and not a test that runs for ever.

One fixed wait is left that is not about time as such:
`sqlite_a_cancel_that_rolls_back_clears_the_mark` gives a statement
300 ms to be under way before it cancels, because nothing the app shows
says when it is. That needs a change to the app and is in the backlog.
