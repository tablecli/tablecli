# 04 — Data catalog

**Goal:** browse the database structure in the left pane.

## Scope
- Tree with connection roots; expanding a node calls `children(path)` in the
  background and shows a loading marker.
- Kind labels (`db`, `sch`, `t`, `v`, `col`, `idx`...) and column types dimmed.
- Keys: `j/k`/arrows move, `l`/`Enter`/`→` expand, `h`/`←` collapse, `r` refresh
  node, `/` filter (later), `p` preview (`SELECT * ... LIMIT`), `i` insert name in
  editor, `s` show DDL in a viewer overlay (when supported).
- Expanded paths are kept across refreshes.

## Done when
SQLite catalog browsable; preview fills results; tree logic unit-tested.
