# Milestone 16 — getting around: tabs, zoom, diagram

Goal: smaller things found while using the diagram and many tabs: reach
any tab quickly, leave the zoom with the mouse, open a table from the
diagram, and draw only the tables that matter on a big schema.

| # | Task | Status |
|---|---|---|
| 16.1 | Plan | Done |
| 16.2 | Click `zoomed (Esc)` in the top bar to leave the zoom | Done |
| 16.3 | Tab list: `'` or `:tabs` lists every tab, fuzzy filter, Enter goes to one | Done |
| 16.4 | Open a table from the diagram: Enter on the outlined box, or double-click a box | Done |
| 16.5 | `:erd name …` draws only the named tables; `name+` adds the tables it links to and from | Done |
| 16.6 | Docs | Done |
| 16.7 | A diagram tab restored at start (or a saved `.mmd` opened) is redrawn from the database | Done |

Notes:

- The tab list is a Modal like the others (`/` style filter, hints in the
  border). `'` is free in every pane in NORMAL mode; the shell keys stay
  untouched.
- Opening a table from the diagram works like the catalog: a new tab with
  its rows, browsing on the server.
- `:erd` names match a table by name or `schema.table`, ignoring case. A
  name nothing matches is an error that says which. `name+` needs every
  table's keys to find the ones pointing at it, so it reads all of them
  (the 300 cap still bounds what is drawn).
