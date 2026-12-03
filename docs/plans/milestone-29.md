# Milestone 29 — charts from results

Goal: any result with a number in it can be looked at as a chart, in the
results pane, with one click, and a first chart that is right without
choosing anything.

A grid answers "what is the value". "How does it move" and "which is the
largest" are read faster from a line or from bars, and today that means
exporting to another tool.

The rules of milestone 28 hold here too: the way in is on screen, and
what comes from the database is data (a column's name or a value never
moves the cursor or colours the terminal).

| # | Task | Status |
|---|---|---|
| 29.1 | What to draw: the guess | Done |
| 29.2 | The switch between grid and chart | Done |
| 29.3 | Bars | Done |
| 29.4 | Lines | Done |
| 29.5 | Choosing columns, reading a value | Done |
| 29.6 | The dashboard's figures over time | Done |
| 29.7 | Docs, and a recording | Done |

No new dependency: ratatui 0.30 already has a line chart with Braille
markers, bars and sparklines in the build tablecli uses.

## 29.1 What to draw: the guess

A function of the binary without any drawing in it, so it is tested on
its own: from a result's columns and loaded rows to a chart's settings.

A column **counts as numbers** when its values are integers, floats or
decimals (nulls aside). It **counts as time** when they are dates or
timestamps, with or without a zone. A text column whose every value
parses as a number is still text: the database said what it is. Dates
are the exception: a text column counts as time when every non-null
value sampled (at least one) is an ISO 8601 date (`YYYY-MM-DD`), a date
and time (`YYYY-MM-DD HH:MM[:SS[.fff]]` or with `T`, optionally with a
zone `Z`, `+02`, `+02:00`) or a month (`YYYY-MM`, placed at its first
day), and a real one. SQLite has no date type, and a query that formats
a date itself returns text on any database: there the database cannot
say what the column is.

Done: text of ISO dates counts as time (the exception above, added after
the first version, which drew a query by week on SQLite as 52 bars). A
later row past the sample that doesn't read as a date is left out and
counted in the title with the NaN values. Lines whose every point is a
month are labelled as months (`2024-01`).

| The result has | Across | Up | Drawn as |
|---|---|---|---|
| a time column and number columns | the first time column | every number column, at most six | lines |
| a text column and number columns, no time column | the first text column | the first number column | bars |
| number columns only, two or more | the first | the others, at most six | lines |
| one number column and nothing to put across | the row's position | it | lines |
| no number column | | | no chart: the switch is not offered |

Numbers that are not for drawing are left out of the guess: a column the
grid marks as a key (`PK`, `→ table`) and one named `id` or ending in
`_id`. They can still be chosen by hand (29.5).

The chart draws the rows the grid shows, in its order: a filter or a sort
in the grid is the chart's too. Nulls are skipped (a line breaks there);
`NaN` and infinities are skipped and counted in the title. A decimal
becomes a float for drawing only.

## 29.2 The switch between grid and chart

In the results pane's title, at its right end, whenever the page shown
has a number column: `Grid │ Chart`, the one shown highlighted, each a
click away. Also a key free in both key presets, the `?` menu, the hint
bar and `:chart` / `:grid`. On a page without a number column the switch
is not drawn and `:chart` says why.

- Each result set of a script has its own switch state.
- Running the tab again keeps the chart and its choices when the new
  result has the same columns; otherwise it guesses again.
- While rows still arrive the chart is drawn from those loaded, and again
  as more come. A result cut at the row limit says in the title how many
  rows the chart shows (`first 10,000 rows`).
- A browsed table that loads more rows on scroll draws what is loaded and
  says so; it does not load the table to draw it.
- The chart is a view of the pane (`view.rs`), so zoom, focus and the
  pane's size work as for the diagram. Keys of the grid that make no
  sense on a chart (edit a cell, select a range) do nothing there.
- Export and copy go on working from the chart: they are the result's.

## 29.3 Bars

For names: one row of the pane per value across, the name at the left
(cut with `…` at a third of the width), a bar, the number at the right
end, in a readable unit (`1.2M`). Horizontal, because names are read and
a terminal is wider than it is high.

- More bars than rows: the view scrolls like the grid, with its
  scrollbar. No bar is dropped silently.
- A value across that occurs on several rows gets one bar per row, in the
  grid's order: the chart does not add up. (`GROUP BY` is the query's.)
- Negative numbers draw to the left of a zero line.
- Bars are scaled to the largest absolute value loaded, not to the ones
  on screen, so scrolling does not change their lengths.

## 29.4 Lines

ratatui's chart with Braille markers: across is time or a number, up is
one line per chosen column, each in a colour of the theme, with a legend
giving the names.

- Axis labels: the least and the greatest value at the ends and one in
  the middle; for time, in the shortest form that tells them apart (a
  date, or a date and time, or a time).
- Time is read from the ISO text core already gives. A value with a zone
  is placed by its instant.
- Rows are drawn in the order of the value across, whatever the grid's
  order, so a line never runs backwards.
- Colours come from the theme (new keys, with values in each of the six
  presets that are readable on dark and on light terminals). With one
  line there is no legend.
- A pane too small for a chart (under 20 columns or 6 rows) says so.

Done: the lines are drawn on ratatui's canvas in Braille dots rather than
with its `Chart` widget, which joins every point of a dataset: on the
canvas a null breaks the line, and the axes and the legend are written
from cleaned text. Axis labels of times with a zone are in UTC.

## 29.5 Choosing columns, reading a value

Labels on the chart's first row, each clickable, each opening the list
the catalog's menu uses: `Across: day ▾`, `Up: revenue, orders ▾`,
`As: lines ▾`. In the list of `Up`, Space ticks columns (number columns
only). Keys for the same three, shown in the hint bar.

Reading a value: `h`/`l` (and the arrows) move a marker from point to
point, or bar to bar; a click on the chart puts it at the nearest. A line
under the labels gives the value across and each column's value at the
marker, exact, as the grid would show them. `Enter` goes to that row in
the grid.

## 29.6 The dashboard's figures over time

After milestone 28. The overview keeps the readings it took while it was
shown (the last ten minutes at most, in memory only) and draws a small
line beside each counter and each figure with a maximum. It starts empty
each time the dashboard is opened: nothing is recorded while it is not
shown.

Done: as planned. The lines are drawn as the charts draw theirs, Braille
dots on a canvas in the first chart colour, one row high, rather than
with ratatui's `Sparkline`: a canvas line can break at a gap and at a
value that isn't a number, where a sparkline's bars would draw every
slot. A counter's line is its rate between readings (none across a gap);
a figure with a maximum is drawn up to that maximum. Readings more than
15 seconds apart (three repeats), or on either side of the page not
being shown, are a gap. The lines take a column's spare width only when
the figures, so laid out, still fit the rows there are; at 80 × 24 they
are left out. With the repeat off, each refresh adds a reading.

## 29.7 Docs, and a recording

`docs/usage.md` (a section on charts, and the keys in the tables), the
README's feature list, the feature checklist, and a recording: a query
by day, one click, a line.

Done: the docs (usage, README, feature checklist, architecture) and the
recording, `docs/demo/chart.gif` from `docs/demo/chart.tape`, on the demo
shop database: revenue by week as a line, a marker reading values, then
revenue by category as bars. The recording uses the key (`p`): the tool
that records it has no mouse.

## Checked by doing

Not by the implementer's report. A result of each row of 29.1's table
gives the chart the table says; a result with one row, with only nulls,
with a `NaN`, with 100,000 rows, with a column named by an escape
sequence, with a name wider than the pane; the pane resized to nothing
and back; the six themes on a dark and a light terminal; the switch with
the mouse only, never touching a key.

## Not in this milestone

- Stacked or grouped bars, pies, histograms the chart computes itself,
  two axes with different scales.
- A chart saved as an image or as text.
- A chart in headless mode.
