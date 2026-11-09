# 03 — TUI shell

**Goal:** `tablecli some.db` opens the three-pane UI, runs queries and shows results.

## Scope
- CLI (`clap`): optional positional target (file path or URL), `--limit`.
- Terminal lifecycle: stderr backend, panic hook, ignore key releases, keyboard
  enhancement when supported (so `Ctrl+Enter` is distinguishable).
- Event loop: `tokio::select!` over terminal events, app messages and a tick;
  redraw only when dirty.
- Layout: catalog left (toggle `Ctrl+B`), editor top-centre, results bottom-centre,
  status bar.
- Focus: `F2`/`F3`/`F4` and `Alt+1/2/3` jump to catalog/editor/results; `Shift+Tab`
  cycles; `Tab` cycles outside the editor; mouse click focuses.
- Editor: `ratatui-textarea`; run statement under cursor or selection with
  `Ctrl+Enter`, `Alt+Enter`, `F5` or `Ctrl+R`.
- Results: virtualised grid, header `name type`, capped column widths sampled
  from the first rows, NULL dimmed, numbers right-aligned, cell cursor with
  `hjkl`/arrows/PgUp/PgDn/Home/End, cell preview line, `y` copies the cell
  (OSC 52 — no clipboard crate needed over SSH).
- Status bar: connection, row count, elapsed, truncated marker, errors.
- Help overlay (`F1` / `?`).

## Done when
Manual run against a sample SQLite file works end to end; layout and grid logic
have unit tests (ratatui `TestBackend`).
