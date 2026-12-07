# Milestone 37 — the terminal is told what tablecli is doing

Goal: a terminal or multiplexer that shows what the programs in its
panes are doing can show it for tablecli: a query running, a query
finished or failed in a pane the user has left, a confirmation waiting.
Small, and done before MongoDB (milestone 34) because it is small; the
number only says when it was planned.

| # | Task | Status |
|---|---|---|
| 37.1 | Status reports in the TUI | Done |
| 37.2 | Status reports for a run without the TUI | Done |

## The protocol

The Program Status Protocol (OSC 7501, revision 0.4,
<https://www.superlogical.com/rex/docs/build/program-status>): a program
writes `ESC ] 7501 ; state=…:app=…:msg=… ESC \` to its terminal. States:
`idle`, `working`, `done`, `error`, `blocked` (with `kind=permission`,
`question` or `auth`), and `clear`, which removes the record. `msg` is
one line of text in base64, at most 2048 bytes decoded, without control
characters; each report replaces the one before it whole, so `app` is in
every report. Published by the makers of the Rex multiplexer as a
protocol any terminal can read; Rex reads it today, and at least one
other program (Mistral's Vibe) writes it.

What makes it cheap: a terminal must ignore an escape sequence it does
not know, and the specification lets a program report without asking
first. So tablecli writes its reports and reads nothing back: no query,
no reply to find in the keyboard's input.

Not done here: the Program Resume Protocol (OSC 7577), which tells the
terminal the command that reopens the program after a restart. tablecli
restores its tabs by itself, the command reported must never hold a
password from a URL, and Rex resumes only programs it has a rule for,
which tablecli is not. Backlog.

## 37.1 Status reports in the TUI

- **`working`** once a statement the user ran has been running for two
  seconds, not before: a query that answers at once reports nothing.
  The message names the tab, never the statement's text (a statement
  can hold a secret, and the terminal shows the message outside the
  pane).
- **`done`** when such a statement ends well, with the rows and the
  time in the message; **`error`** when it fails, with the tab and the
  time, not the error's text (some servers quote the statement in it).
  Only after a `working` was reported.
- **`blocked`**, `kind=permission`, while a confirmation is open that a
  run waits for (a write on a production connection, a statement the
  guard asks about); `kind=auth` while a password is asked for.
- **`idle`** at the first key or click after a `done` or an `error`:
  the user has seen it. Also at start.
- **`clear`** when tablecli leaves, however it leaves, so that nothing
  stays behind in the pane.
- A report is written only when the state or its message changes.
- What tablecli does by itself (the catalog loading, a count, the
  dashboard refreshing) reports nothing.
- `status_reports = false` in `settings.toml` turns it off, for a
  terminal that shows the sequence instead of ignoring it; nothing is
  written when `TERM` is unset, empty or `dumb`.

Done when: unit tests cover the encoding (the limits, control
characters and newlines out of a message, base64) and the state machine
(the two seconds, done only after working, idle on input, nothing for a
background read); a test through the app sees the bytes written for a
slow statement, a failing one, a confirmation and the exit; and in a
terminal that reads the protocol the pane is seen to go to working,
done and blocked.

Done: `crates/tablecli/src/program_status.rs` holds the encoder, the
message cleaning (control characters and line separators to spaces, cut
to 2048 bytes on a character boundary) and the state machine, which is
told by the app when a tab's run starts, how each statement ends, when
the user cancels and when the run ends, and is asked with the time and
the prompt open. The event loop asks before each frame and writes a
changed report through the frames' own buffer, which every draw leaves
flushed, and wakes when a run turns two seconds old even in a tab not
shown. `clear` is written after the loop ends (quitting, a signal, the
terminal gone) and in the panic hook. Found by trying it: the mouse
capture reports every pointer movement, so movement is not counted as
input (a pointer crossing a pane is not the user reading it); a run
cancelled is reported `idle`, as the protocol asks, not as an error;
after `Ctrl+Z` and a `kill` tablecli ends in the background, where it
writes no `clear` (writing to the shell's terminal could stop it); a
tab closed while its run goes on is forgotten without an outcome; and
back from the shell or the external editor the state is written again,
since the terminal may have dropped it at the prompt. Changed after
trying it in a terminal that reads the protocol: the `error` message
first carried the first line of the database's error, which some
servers fill with the statement (MySQL's syntax error quotes up to 80
characters of it, a password in `CREATE USER … IDENTIFIED BY` among
them), and the terminal shows, may store and may forward the message;
it now says the tab and the time (`Query 1: failed after 3.52 s`), and
no text from the database reaches a report. And nothing is written when
`TERM` is unset, empty or `dumb` (an Emacs shell buffer, a log capturer
on a pseudo-terminal), which would show the sequence. Tested in a
pseudo-terminal (idle, working past two seconds, idle after a cancel,
clear after `SIGTERM` and after a panic, nothing with the setting off,
nothing with `TERM=dumb`) and through the app (done, error with an
error that quotes the statement, blocked). Seen in Rex 1.0.1, which
reads the protocol, from its event stream: `idle` at start, `working`
two seconds into a slow statement, `done` with the rows and the time,
`idle` at the next key, `error` after a slow statement followed by a
failing one, `blocked` with `kind=permission` while a confirmation on a
production connection is open and `idle` once it is declined, `idle`
after `Ctrl+C` on a running statement, the record removed on `Ctrl+Q`
and on `SIGTERM`, and nothing at all with `TERM=dumb`.

## 37.2 Status reports for a run without the TUI

`tablecli db -f migrate.sql`, `-e` and SQL piped in report `working`
once they have run for two seconds, as in the TUI, and `done` or
`error` right before they leave, as the specification asks of a program
that exits when it finishes, only if `working` was reported: a quick
run, failing or not, reports nothing. The `error` message says what ran
and the time, not the database's error. The reports go to standard
error when it is a terminal, and nowhere otherwise, so that nothing
lands in a file or a pipe.

Done when: tested with standard error as a terminal (a pty) and as a
file, and seen in a terminal that reads the protocol.

Done: `program_status::Headless` writes `working` from a timer thread
once the run has lasted two seconds (`Running migrate.sql` for `-f`,
`Running SQL` for `-e` and standard input) and, if it did, `done` (`Ran
migrate.sql in 1.20 s`) or `error` (`migrate.sql failed after 1.20 s`)
after the last message, right before tablecli leaves; only when
`status_reports` is on, `TERM` is set and not `dumb`, and standard
error is a terminal. A lock held while a report is written keeps
`working` and the end in order; the last-resort thread that ends a
stuck run only tries it, and skips its report when it is held. Changed
after trying it in a terminal that reads the protocol: `working` was
first written at once and the end always, so every quick `-e` left a
`done` record ("Ran SQL in 1 ms") that outlives the process and the
next prompt; the run now follows the TUI's two-second rule. The `error`
message first carried the error's first line, which can quote the
statement; it now says what ran and the time. And nothing is written
with `TERM` unset, empty or `dumb`. Also found by trying it: a run
stopped by `SIGINT` (the user's `Ctrl+C` when there is no TUI) reports
`idle`, as the protocol asks of a program the user interrupts, and one
stopped by `SIGTERM` or `SIGHUP` an `error` saying so; the forced end a
second after a signal (a run stuck writing to a full pipe) reports the
same, when it can take the lock. A run that never starts (no
target, a file that can't be read, an empty pipe) reports nothing, and a
panic writes nothing: the terminal drops a `working` record when the
process ends. Tested in a pseudo-terminal (a statement that never
ends: `working`, then `error` at `SIGTERM` and `idle` at `SIGINT`; a
quick `-e` and a quick failing `-f`: nothing; past two seconds with
`TERM=dumb` or the setting off: nothing) and with standard error a file
(nothing, past two seconds). Seen in Rex 1.0.1 from its event stream:
nothing for a quick `-e` and a quick failing `-f`; `working` then
`done` (`Ran slow.sql in 3.21 s`) for a slow file, the `done` record
staying after tablecli has left; `working` then `error`
(`slowfail.sql failed after 3.19 s`) when it fails; nothing with
`TERM=dumb`.
