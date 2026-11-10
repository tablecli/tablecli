# Milestone 7 — feature parity, part 1

Goal: the most visible gaps from the roadmap in [README.md](README.md)
(full list in [research/feature-checklist.md](../research/feature-checklist.md)),
without giving up streaming, bounded memory or startup time.

| # | Task | Status |
|---|---|---|
| 7.1 | Coloured JSON in the cell viewer | Done |
| 7.2 | One result tab per statement when a run has several result sets | Done |
| 7.3 | Export results to CSV, TSV, JSON/JSONL (streamed to a file, re-running the query) | |
| 7.4 | Range selection in results (Shift+move, drag, select all) and copy as TSV/CSV/Markdown | |
| 7.5 | Editor: find / find next, go to line, toggle comment, indent/dedent | |
| 7.6 | Open/save `.sql` files; edit the buffer in `$EDITOR` | |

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

Export re-runs the query with no row limit and streams rows straight to the
file through a `RowSink`, so exports are not bounded by the in-memory cap.
CSV/TSV (RFC 4180 quoting), JSON (array) and JSONL. Parquet later, perhaps
through the DuckDB plugin.
