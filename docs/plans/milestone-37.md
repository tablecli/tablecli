# Milestone 37 — the terminal is told what tablecli is doing

Goal: a terminal or multiplexer that shows what the programs in its
panes are doing can show it for tablecli: a query running, a query
finished or failed in a pane the user has left, a confirmation waiting.
Small, and done before MongoDB (milestone 34) because it is small; the
number only says when it was planned.

| # | Task | Status |
|---|---|---|
| 37.1 | Status reports in the TUI | To do |
| 37.2 | Status reports for a run without the TUI | To do |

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
  time in the message; **`error`** when it fails, with the first line of
  the error. Only after a `working` was reported.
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
  terminal that shows the sequence instead of ignoring it.

Done when: unit tests cover the encoding (the limits, control
characters and newlines out of a message, base64) and the state machine
(the two seconds, done only after working, idle on input, nothing for a
background read); a test through the app sees the bytes written for a
slow statement, a failing one, a confirmation and the exit; and in a
terminal that reads the protocol the pane is seen to go to working,
done and blocked.

## 37.2 Status reports for a run without the TUI

`tablecli db -f migrate.sql`, `-e` and SQL piped in report `working`
when they start and `done` or `error` right before they leave, as the
specification asks of a program that exits when it finishes. The
reports go to standard error when it is a terminal, and nowhere
otherwise, so that nothing lands in a file or a pipe.

Done when: tested with standard error as a terminal (a pty) and as a
file, and seen in a terminal that reads the protocol.
