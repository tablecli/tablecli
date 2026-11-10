# Milestone 7 — feature parity, part 1

Goal: the most visible gaps from the roadmap in [README.md](README.md)
(full list in [research/feature-checklist.md](../research/feature-checklist.md)),
without giving up streaming, bounded memory or startup time.

| # | Task | Status |
|---|---|---|
| 7.1 | Coloured JSON in the cell viewer | Done |
| 7.2 | One result tab per statement when a run has several result sets | Done |
| 7.3 | Export results to CSV, TSV, JSON/JSONL (streamed to a file, re-running the query) | Done |
| 7.4 | Range selection in results (Shift+move, drag, select all) and copy as TSV/CSV/Markdown | Done |
| 7.5 | Editor: find / find next, go to line, toggle comment, indent/dedent | Done |
| 7.6 | Open/save `.sql` files; edit the buffer in `$EDITOR` | Done |

## 7.1 Coloured JSON

The cell viewer already pretty-prints JSON (typed `json` values, and text
that is a JSON object or array). A one-pass tokenizer (`ui/json.rs`) now
colours keys, strings, numbers, booleans, `null` and punctuation with the
theme's syntax styles, so both themes work. No dependency: a highlighting
library would add megabytes for one language. Anything unexpected falls
back to plain text, never an error. Next step (backlog): fold/unfold as a
tree.

## 7.2 Result tabs

A run keeps one result set per statement that returns rows, shown as
labels above the grid (`#3 · 120 rows`), only when there are two or more.
`J`/`K` in the results pane, or a click, switch between them; the newest is
shown as it streams. Each set has the usual row limit and memory cap, and a
tab keeps at most 20 (the oldest is dropped), so memory stays bounded.
Statements without a result set don't add one. A failing statement drops
its partial set, keeps the earlier ones, and its error goes to the status
bar so the grid doesn't hide it.

## 7.3 Export

`E` asks for a path (default `<tab name>.csv`, never overwriting); the
extension picks CSV (RFC 4180), TSV, JSON (typed values) or JSONL. A
complete result is written from memory. A truncated one is re-run with no
limit and streamed to the file batch by batch, only if the statement is a
plain read (conservative keyword check): data-changing statements are never
run twice, and export their loaded rows instead. Esc cancels and removes the
partial file; a failure removes only a file the export created. Parquet
later, perhaps through the DuckDB plugin.

## 7.4 Range selection

A selection runs from an anchor to the cursor: `Shift`+arrows or a mouse
drag start one, `V` toggles one (then any motion extends it, as in vim's
visual mode), `A` selects everything, `Esc` or a click clears it. `y` copies
the selection as tab-separated values (what spreadsheets paste), `Y` the
selected rows with every column, and `C` opens a chooser for TSV, CSV,
Markdown or JSON with column names. The clipboard formats reuse the export
writer.

## 7.5 Editor basics

NORMAL mode: `/` finds (literal, case-insensitive, wrapping; the match is
selected), `n`/`N` repeat while a search is active and `Esc` ends it, so
`n` is "new connection" again; `:` goes to a line; `#` toggles `-- `
comments on the current or selected lines. Any mode: `Ctrl+/` toggles
comments (terminals send it as Ctrl+/, Ctrl+_ or Ctrl+7). INSERT: `Tab` and
`Shift+Tab` indent and dedent selected lines; without a selection
`Shift+Tab` still cycles panes. Search is our own (the widget's search
feature would pull in the regex engine). A multi-line edit undoes in two
steps, because the widget records the deletion and the insertion apart.

## 7.6 Files and `$EDITOR`

The `:` prompt takes a line number, `w [file]` (save; the tab takes the
file's name and later `:w` saves there), `w! file` (overwrite another
existing file; without `!` that is refused) and `e file` (open in a new
tab, so the current buffer is never replaced). `⌘S`/`⌘O` open the prompt
prefilled. `v` in NORMAL mode, as in bash's vi mode, edits the buffer in
`$VISUAL`/`$EDITOR` (else `vi`): the main loop stops reading input, leaves
TUI mode, runs the editor through the shell (so `code --wait` works) on a
temporary copy, then resumes and applies the result as an undoable edit.
Verified end to end in a pseudo-terminal. Files over 10 MB or not UTF-8 are
refused. Not yet: a "modified" marker, and remembering a tab's file across
restarts.
