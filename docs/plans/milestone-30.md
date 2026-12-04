# Milestone 30 — what a first reader asked for

Goal: the diagram is found without being told where it is, reads on a
small screen, and can be walked from table to table; and the results grid
uses the width it has.

From feedback on the announcement (2026-12-03), from someone who liked
it: the diagram is "a headliner" and took a moment to find (it is in the
catalog's actions menu and behind `:erd`); it should condense to tables
and relationships; on a limited screen it should show a table and what is
one or two steps away, with jumps from table to table; and wide columns
are cut in the results pane even when there is plenty of room beside
them. Each is a fair point about something that is there and falls short.

The rules of milestones 28 and 29 hold: what is new can be reached with
the mouse from something on screen, and names from the database are data.

| # | Task | Status |
|---|---|---|
| 30.1 | Columns use the width there is | Done |
| 30.2 | The diagram is on screen | Done |
| 30.3 | A diagram at three levels of detail | Done |
| 30.4 | A table and what is around it, and jumps | Done |
| 30.5 | Docs | Done |
| 30.6 | SQL piped in runs | Done |

## 30.1 Columns use the width there is

Today a column is sized to its widest value among the first 1,000 rows,
at most 40 cells (`MAX_COL_WIDTH`), whatever the pane's width: a 60
character value is cut at 40 with half the pane empty beside it. `{` and
`}` change one column by hand.

- **Spare room goes to the columns that are cut.** When the columns shown
  take less than the pane's width, the room left is given to the columns
  whose content is wider than their width, the least-cut first, each up
  to its content's width and no further. Nothing is given to a column
  that already shows its values whole.
- **It follows the pane.** The widths are worked out from the content and
  the room at hand, not remembered: a narrower pane (a resize, the
  catalog shown again, the zoom left) takes the room back, down to today's
  sizes. With more columns than fit, nothing changes from today: the cap
  stays, and the grid scrolls sideways.
- **A column sized by hand stays as set.** `{` and `}` win, as now.
- **Fit one column.** An action on the selected column (a key free in both
  presets, the `?` menu, the hint bar) sizes it to its widest loaded
  value, at most the pane's width; again gives it back to the automatic
  size. This is for the column one wants whole when the others must
  scroll.
- **Cost.** A value's width is measured only as far as could ever be
  shown (the pane's width), from the same 1,000 rows and the rows on
  screen, and kept until rows or the pane's width change. A frame of a
  100,000-row result must not measure it again.
- Headers follow: a column's name and type are cut or shown by the same
  width. The chart, export and copy are untouched.

Tests: one long column in a wide pane is shown whole; two cut columns
share the room, the least-cut first; a column sized by hand is left; a
pane made narrower goes back to today's widths; more columns than fit
changes nothing; a value of 10,000 characters costs no more than the
pane's width to measure; wide characters and a column of escape sequences
are counted by display width.

Done: the key is `F`. "Its widest loaded value" is the widest among the
same 1,000 rows and the rows on screen, as the cost rule says, not every
loaded row: a 100,000-row result is not walked to fit one column. `{` `}`
start from the width drawn, and a pane made wide enough for every column
scrolls back to the first.

## 30.2 The diagram is on screen

Where it is today: the actions menu of a connection, database or schema,
and `:erd`. To that:

- a **Diagram** row under each connected connection in the catalog, after
  Dashboard, opened like a table (`Enter`, a double-click). It is there
  only where the adapter can draw one (it has foreign keys to read);
- in a **table's** actions menu and hint bar: **Diagram around this
  table**, which opens the table with what is one step away (30.4);
- the structure page of a table (`I`) says how to see the same;
- the `?` menu and the command palette list it under a name a newcomer
  would type ("diagram", "erd", "relationships").

A database or schema keeps its menu entry. A row under every schema would
be noise in a server with fifty of them.

Done: "where the adapter can draw one" is a capability of its own,
`Capabilities::diagram` (the existing check, `ddl`, was true for
DynamoDB). It is off for DynamoDB, Files and S3, and ODBC; on for the
SQL databases, ClickHouse included (no foreign keys there, so its
diagram has boxes and no lines, as before); a plugin that doesn't say
follows `ddl`, as before. One predicate (`erd::draws`) decides the row,
the menu entries, the hint and `:erd`. In the catalog, `a` is the
diagram of the selection (around a table; all of a connection, database
or schema) and the hint bar shows it when the selection can be drawn;
both menu entries are `e`, as they never share a menu.

## 30.3 A diagram at three levels of detail

A box lists its columns (up to 24, keys first). Three levels, switched
from a clickable label on the diagram's first row (`Detail: columns ▾`)
and with a key:

| Level | A box shows |
|---|---|
| Columns | as today |
| Keys | the table's name, its primary key and its foreign key columns |
| Names | the table's name only |

- The layout is done again at each level, so a schema that needed
  scrolling may fit whole at Names. The lines between tables do not
  change.
- The outlined table, the place in the diagram and the find (`/`) carry
  over a change of level.
- The level is saved with the tab. A diagram of more than 40 tables opens
  at Keys, and says so with how to change it: at Columns such a diagram
  is mostly scrolling.
- The Mermaid text in the editor stays the full diagram: it is what is
  copied into documents.

Done: `d` or a click on `Detail: columns ▾` opens the list (as the
chart's labels do; both are drawn by `ui/labels.rs`). Without an
outlined table, the table nearest the middle of the view stays there
across a change of level. A level is saved only when it isn't the one
the diagram opens at, so a large diagram saved at Keys opens at Keys
again and a small one at Columns writes nothing new. A table without
keys is its name alone at Keys, as at Names.

## 30.4 A table and what is around it, and jumps

`:erd orders+` already draws `orders` with the tables it references and
those referencing it. This task makes that the way to read a large
schema.

- **Two steps.** `:erd orders++` also takes the tables one step further.
  The first row of the diagram has a clickable label for it (`Around
  orders: 1 step ▾`: 1 step, 2 steps, the whole diagram).
- **The centre stands out**: it is outlined and the view starts on it.
- **Jump.** On another table of the diagram, a key and a double-click on
  its name redraw the diagram around that table, at the same number of
  steps. (`Enter` and a double-click on a box still open the table's
  rows, as now; if a double-click cannot tell the two apart cleanly, the
  jump gets a clickable mark on the box instead, and the task says which
  it chose.)
- **Back and forward.** The diagram remembers where it came from: a
  clickable `‹ Back` on the first row and a key return to the previous
  centre, with its place and level of detail. Leaving the centre for the
  whole diagram is a step one can go back from too.
- **No more questions to the database than today.** A diagram of a whole
  database already holds every table's keys: jumps inside it ask
  nothing. A diagram opened around a table reads the keys once, as
  `name+` does today, and keeps them for the jumps that follow.
- **Saved** with the tab: the centre and the steps (the history is not).
- A table without any foreign key, either way, draws alone and says it
  has no relationships.

Done: the jump is a clickable mark, `◎`, on the top border of every box
but the centre's, and the key `a` on the outlined table. A double-click
on the name would not tell the jump apart from opening the rows: at the
Names level a box is its name and nothing else, so `Enter` and a
double-click anywhere on a box keep opening the table's rows, and a
single click on the mark jumps. The first row reads `Detail: keys ▾
Around orders: 1 step ▾  ‹ Back  Forward ›` (shorter words on a narrow
pane, the centre's name cut last); `s` opens the steps list, `b` and `f`
go back and forward. Without a centre the label reads `Around: all
tables ▾` (or the tables named), and 1 or 2 steps go around the
outlined table. A diagram of named tables without `+` (`:erd a b`)
doesn't hold every table's keys: its first jump reads them once into
the same tab, and the jumps after it ask nothing. The centre's frame is
drawn in the key colour so it stands out when another table is
outlined. Saved: the centre and the steps are the tab's table pick
(`orders` with two steps), which 0.1.0 reads as one step around the
same table.

## 30.5 Docs

`docs/usage.md` (the grid's widths; the diagram's rows in the Diagram
table: detail, around a table, jumps), the README's feature list (the
diagram entry), the feature checklist, and the recording of the main demo
if the diagram part of it no longer shows what the feature does.

The diagram's part is written: `docs/usage.md` (the Diagram row, the
catalog row, the action names), the README's diagram entry and the
feature checklist. The grid's widths are in the usage guide and the
checklist since 30.1. The main recording still shows what the diagram
is (`:erd`, the find, the zoom), so it was not made again.

## 30.6 SQL piped in runs

Added on 2026-12-04, from the same reader: `echo "select 0" | tablecli`
"did not work, and appeared to crash". It entered the full screen, could
read no key from a pipe, and sat on an empty screen; with the output
redirected it ended on `Device not configured (os error 6)`.

- Whenever standard input isn't a terminal, tablecli runs what it holds
  as SQL, as `-e -` does, and never starts the interface: `echo … |
  tablecli db`, `tablecli db < file.sql`. `-f -` reads it too, and
  `--format` applies.
- Without a target it says that it took standard input for SQL and what
  it needs. With nothing on standard input it runs nothing and ends; it
  says why only when a person is there to read it (a terminal on the
  output), so an empty pipe in a script stays silent.
- The interface with its output redirected says it needs a terminal and
  how to run SQL without one.
- Read-only mode, the timeout and the exit codes are those of `-e`.

Done, with tests that run the binary on a pipe, and by hand in a
terminal for the cases a test's pipe cannot make.

## Checked by doing

Not by the implementer's report. A result with one 80-character column in
a pane 150 wide, then with the catalog shown and hidden, then resized
narrow; a table of 60 columns; the diagram opened with the mouse only
from the catalog row and from a table's menu; a schema of 60 tables at
each level of detail; a walk of five jumps and back again; a table named
with an escape sequence at each level; 80x24 throughout.

## Not in this milestone

- **Font size and fonts.** They belong to the terminal, which has keys
  for them; an application drawn in a terminal cannot change them.
- **More colours.** Six themes and any colour in `settings.toml` exist
  (`:theme` previews them). That it was asked for says they are not
  found; the answer went to the reader, and a visible way in can follow.
- Labels or cardinality on the diagram's lines (the backlog has them).
