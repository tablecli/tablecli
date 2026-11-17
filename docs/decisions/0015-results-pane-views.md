# 0015 — The results pane is one container of views

- **Status:** Accepted (2026-11-17)

## Context
The results pane grew one display at a time: the grid of result sets, a
message (error, notice), and the ER diagram. Each was special-cased where
it was needed: drawing checked the diagram first, key and mouse handling
intercepted it before the keymap, scrollbars had a target per display,
the `?` menu had its own scope test, and clearing results reset each
field. A long error couldn't scroll until a stopgap was added. Non-SQL
databases (Redis, MongoDB) will bring results that don't read well as a
grid. A diagram tab survived restarts only through a comment line written
into its Mermaid text.

## Decision
- One field per tab, `View`, a closed enum in the binary: `Grid`, `Text`
  (messages), `Diagram`, later others. Each view implements a small
  `PaneView` trait: title, scope (for `?` and the hint bar), render,
  scrollbar state, scroll, jump, key, click, and the saved form.
- Views never see `App`. Key and click handlers return
  `Handled::{No, Yes, Do(Action)}`; the app performs the action.
- A shared `Scroll` (offset and viewport, clamp, keys) gives every view
  larger than the pane the same keys, wheel and scrollbars.
- A run of several statements gives pages, one view per result,
  switched with a tab strip. The strip is one component (`TabStrip`)
  shared with the main tab bar: labels, active, close and add buttons,
  overflow markers, hit areas returned to the caller.
- Tab state: saved tabs get a `view` column holding JSON the binary
  defines (`SavedView`, tagged by kind) describing how to rebuild the
  view (a diagram's database and tables; a browse's table, filter and
  sort). The store treats it as opaque text.
- Mermaid `erDiagram` text is parsed (in core, beside the writer), so a
  diagram draws from its text too: a saved `.mmd` file opens drawn.
- Adapters stay data-only (columns and rows). A shape hint for non-SQL
  results waits for the first adapter that needs it.

## Alternatives
- **One function deciding what the pane shows, fields kept:** removes
  some checks but every call site still matches each display; a stopgap.
- **`Box<dyn PaneView>` registry:** an open set nobody needs (views are
  compiled in either way) and downcasts for view-specific actions.
- **Adapters describe UI over the protocol:** wrong layer, a large
  protocol, and UI code in every plugin.
- **Keep the in-text comment for diagram tabs:** no migration, but it
  pollutes the Mermaid, is fragile to edits, and only works for texts
  with a comment syntax.

## Consequences
- A new view is a struct, a `PaneView` impl, an enum arm and maybe a
  scope; no edits in key, mouse, drawing or scrollbar code.
- The grid keeps its code and joins as `View::Grid` with pages.
  Amended when pages landed: the result sets stay on the tab, not inside
  `View::Grid`. Pages are the tab's result sets plus the error page; the
  grid is reached through `Tab::results()` from 129 places (edits,
  browsing, export, compare, structure), and moving the sets would change
  them all for no difference in behaviour. Revisit when a view needs a
  result set of its own.
- Inside a non-grid view its keys come before user key bindings, as the
  diagram's do today; making view actions bindable is a later step.
- The `view` column is one migration: an older binary refuses the newer
  `state.db` and runs without history and saved tabs until upgraded
  (nothing is lost). Later view kinds need no migration.
