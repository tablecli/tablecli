# Milestone 17 — one container for the results pane

Goal: the results pane shows whatever the tab holds (a grid, a message,
a diagram, later documents or keys) through one small interface, so every
view scrolls, takes keys and clicks, shows its keys in `?` and survives a
restart the same way, and a new view is a struct and an enum arm rather
than edits all over `app.rs`. A run of several statements shows one page
per result (errors included) in a tab strip that is the same component as
the main tab bar. Design: [ADR 0015](../decisions/0015-results-pane-views.md).

| # | Task | Status |
|---|---|---|
| 17.1 | Plan, ADR 0015 | Done |
| 17.2 | `TabStrip`: one tab strip component (labels, active, `×`, `+`, `‹ N` / `N ›`, hit areas); the main tab bar uses it | Done |
| 17.3 | `view.rs`: `Scroll`, `Axis`, `Handled`, `PaneView`; unit tests for every scroll operation and key | Done |
| 17.4 | Messages become `View::Text` (errors, notices, "Running…"); the long-error stopgap is absorbed; tests for each run transition | Done |
| 17.5 | `Scope::Message` (`?` lists its keys) and `y` copies the message | Done |
| 17.6 | The diagram moves into `View::Diagram`; scattered intercepts removed | Done |
| 17.7 | A diagram's error shows in its pane | Done |
| 17.8 | Tab state: a `view` column on saved tabs (`SavedView`), diagrams rebuilt from it; the `%% tablecli :erd` line is read once to upgrade, no longer written | Done |
| 17.9 | Mermaid `erDiagram` text draws by default: parsed in core, drawn on open and on run; invalid text shows the error and its line | Done |
| 17.10 | Pages: a multi-statement run shows one page per result (grid, error) in a `TabStrip` inside the pane | Done |
| 17.11 | Browse tabs (a table opened from the catalog) are saved and come back with their filter and sort; Enter reloads | Planned |
| 17.12 | Docs, performance checks | Planned |

Notes:

- Views live in the binary; core stays UI-free. Adapters keep sending
  columns and rows; a shape hint (documents, key-values) for non-SQL
  adapters is in the backlog until the first one needs it.
- Views never touch `App`: their key and click handlers return
  `Handled::{No, Yes, Do(Action)}` and the app performs the action.
- What runs is unchanged: `R` runs everything, Ctrl/Alt+Enter the
  selection or the statement under the cursor (vim visual and mouse
  selections included). A run stops at the first failing statement, which
  becomes the last page. Statements that only change rows get no page.
- The grid keeps its code. Its result sets stay on the tab rather than
  moving into `View::Grid` (17.10): pages index over them and the error
  page, which gives the same behaviour without touching the grid's
  129 call sites.
- Saved state: the `view` column is JSON the binary defines; new kinds of
  views need no further migration. An older tablecli can't open the newer
  `state.db` and runs without history and saved tabs until upgraded, as
  with earlier migrations.
- Tests for every view (render, scroll, keys, clicks, saved form), the
  strip, the parser (round trip with the Mermaid writer), persistence and
  the run transitions; timing checks on large inputs (a 300-table Mermaid
  text, a long error) to keep each frame cheap.
- Later (backlog): the shape hint and its renderers, tabs without an
  editor, the cell viewer's JSON tree as a pane view.
