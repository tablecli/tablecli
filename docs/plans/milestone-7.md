# Milestone 7 — feature parity, part 1

Goal: the most visible gaps from the roadmap in [README.md](README.md)
(full list in [research/feature-checklist.md](../research/feature-checklist.md)),
without giving up streaming, bounded memory or startup time.

| # | Task | Status |
|---|---|---|
| 7.1 | Coloured JSON in the cell viewer | Done |
| 7.2 | One result tab per statement when a run has several result sets | |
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

A run with several statements keeps every result set (up to the per-tab
memory cap, shared), shown as tabs above the grid; statements without a
result set add a one-line summary instead. Keys to switch between them,
clickable labels.

## 7.3 Export

Export re-runs the query with no row limit and streams rows straight to the
file through a `RowSink`, so exports are not bounded by the in-memory cap.
CSV/TSV (RFC 4180 quoting), JSON (array) and JSONL. Parquet later, perhaps
through the DuckDB plugin.
