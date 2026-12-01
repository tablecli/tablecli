# 14. The ER diagram is laid out by ascii-dag

## Context

`:erd` produced a Mermaid `erDiagram` to paste into documentation; nothing
in tablecli drew it. Drawing a diagram in a terminal needs a graph layout:
which tables go where, in which order, and how the lines between them run
without crossing boxes. That is a well-studied problem (layered, or
Sugiyama, layout: break cycles, assign levels, order each level to reduce
crossings, place, route), and a careful implementation is a few thousand
lines.

## Decision

Use the [`ascii-dag`](https://crates.io/crates/ascii-dag) crate for the
layout and the line routing. Each table is a node of its own size whose
contents tablecli paints (name, separator, one row per column with PK/FK
marked); each foreign key is an edge from the referenced table to the
referencing one. tablecli builds the graph straight from the catalog's
table structures, not from the Mermaid text.

The drawing is rendered to text once per diagram and kept with the tab;
the results pane shows the visible part and colours it from the theme.

The crate needs Rust 1.92, so the minimum supported Rust version goes from
1.88 to 1.92.

## Alternatives

- **A Mermaid-to-text renderer** (a crate that parses Mermaid and draws
  ER diagrams): good on a handful of tables, but it places tables in a
  wrapping grid, and lines between rows of the grid came out broken or
  missing on a twelve-table schema.
- **Writing the layout in tablecli:** full control, but a large amount of
  subtle code (crossing reduction, routing long edges through levels)
  that the crate already has, tested and fuzzed.
- **Graphviz or Mermaid's own CLI to make an image, shown with the
  terminal's image protocol:** a nicer picture, but it needs external
  programs (Graphviz, or Node and a headless browser) and a terminal with
  image support.
- **Opening a page in the browser:** works everywhere, but leaves the
  terminal, which is the point of the tool.

## Consequences

- One small dependency (no dependencies of its own, MIT or Apache-2.0).
- Building tablecli needs Rust 1.92 or newer.
- Lines carry no labels or cardinality yet; the foreign key columns are
  marked in the boxes. The crate supports edge labels, so they can come
  later.
- Where several keys leave one table, their lines share a trunk before
  splitting, so a busy schema takes some following; finding a table by
  name (`/`) helps.

## Later: the minimum is Rust 1.95 (2026-12-01)

The minimum moved again, for a reason that has nothing to do with the
diagram: a security fix in the AWS SDK's JSON reader needs Rust 1.94.1.
See the CHANGELOG entry of 2026-12-01.
