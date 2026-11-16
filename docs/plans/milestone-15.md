# Milestone 15 — the ER diagram, drawn in the terminal

Goal: `:erd` draws the foreign keys of a database or schema as boxes and
lines in the results pane, readable and scrollable, instead of only
producing Mermaid text to paste elsewhere. The Mermaid text stays in the
tab's editor, to save or copy.

| # | Task | Status |
|---|---|---|
| 15.1 | Layout engine: `ascii-dag` (layered layout, sized nodes), MSRV 1.92; ADR 0014 | Done |
| 15.2 | Core: the diagram is data (tables and keys); Mermaid is built from it | Planned |
| 15.3 | Drawing: tables as boxes with their columns (PK/FK marked), one line per foreign key, arrows to the referencing table | Planned |
| 15.4 | Results pane shows the drawing for a diagram tab: scroll both ways (keys, wheel, scrollbars), theme colours, `y` copies the Mermaid | Planned |
| 15.5 | Find a table in the diagram: `/` jumps to it by name | Planned |
| 15.6 | Docs, README, demo | Planned |

Notes:

- Layout: tables referenced by others sit above the tables that reference
  them; the engine orders each level to cut crossings and routes lines
  between boxes. Cycles (two tables referencing each other) and
  self-references (`parent_id`) are drawn, not dropped.
- Size: `erd::MAX_TABLES` (300) still bounds a diagram. 300 tables lay
  out in about 10 ms into roughly 570 × 1,600 cells: big, but the pane
  scrolls and `/` finds a table.
- The drawing is computed once, when the diagram arrives, and kept with
  the tab as lines plus each box's position; drawing a frame copies only
  the visible part.
- Running a query in the tab replaces the drawing with its results, like
  any tab. Editing the Mermaid text doesn't redraw it (the drawing comes
  from the catalog, not from the text).
- Later (backlog): a subset of tables (`:erd orders customers`, or a table
  and its neighbours), labels or cardinality on the lines, a DOT export.
