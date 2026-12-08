# 25. The dialect writes the statements that browse a relation

- **Status:** Accepted (2026-12-08)

## Context

A table opened from the catalog is browsed on the server: `/` filters,
`s` sorts, `#` counts, an estimate is shown at once, and moving past the
last row loads more. The application wrote these statements itself, in
SQL (`browse_sql`, `count_sql` and the estimate queries of the binary's
`browse.rs`), with a `match` on the dialect for the few places where
the SQL dialects differ (`TOP` against `LIMIT`, identifier quotes).

Plan 34.4 asks for the same keys on a MongoDB collection, written as
shell statements (`db.orders.find({status: "open"}).sort({total:
-1}).limit(1001)`), and the plan's decision is that the dialect says how
a statement of each kind is written, so that Redis can answer the same
questions later. Two things make MongoDB more than another `match` arm:

- A filter's value must be written as the type the field has
  (`NumberLong("…")`, `ISODate("…")`, `ObjectId("…")`, a number, text):
  SQL compares `'5'` with an integer column and converts, MongoDB
  matches nothing.
- The dialect lives in core and crosses the plugin protocol by name
  (MongoDB ships as a plugin, ADR 0021): core can't use the BSON crate,
  and the binary doesn't link the adapter when it runs as a plugin.

## Decision

**Core has a `Browser` trait, and `Dialect::browser()` returns the one
for each dialect.** The application describes what is shown (a `View`:
the relation's path, the database statements run in, a `Condition`, a
sort, a row limit) and asks the browser for the statement of each kind:
`select` (open, filter, sort, load more: one statement, the limit one
past the rows wanted, so that a row past it says there is more), `count`
(with the filter), `quick_count` (an estimate, or an exact count from
metadata such as Parquet's). It also asks what the dialect understands:
`native_filter` (the filter bar's text is the dialect's own filter,
MongoDB's `{…}`), `nested_fields` (a dotted name is a path into
documents), `marks_index_fields` (a field leading an index is marked in
the header) and `edits_rows`.

**The application reads the filter into a `Condition`** whose fields
carry a `Kind` read off the column's type and the cells shown (a
`Value::Exact` by its Extended JSON, ADR 0024; a nested document by
walking its JSON). The browser writes text: the MongoDB one in the
shell's syntax that the adapter reads (34.2), so a statement written for
browsing is parsed, guarded and run exactly as one typed in the editor,
built in or through the plugin.

**The SQL statements moved unchanged** into core's `Sql` browser; their
tests in the binary run through thin wrappers and pass as they were, and
the move was checked by comparing the old and new functions on every
combination of seven SQL dialects, six paths, two column sets, 26
filters, four sorts and four limits (34,944 statements, identical).

A raw `{…}` filter is put in the statement as typed. It may hold only
one document: text after its closing brace, or a `//` comment, is
refused before anything runs, so a filter can't close the call and
chain a method of its own. Everything else is checked by the adapter's
parser, whose error (`line 1, column N`) the application points at in
the filter.

## Alternatives

1. **`if dialect == MongoDb` in the binary's `browse.rs`.** Smallest
   change; scatters the knowledge of each dialect through the UI and
   leaves Redis to add another set of branches.
2. **Statements as structured requests (a JSON filter, a sort, a limit)
   sent to the adapter**, which would build the command. The value's
   type would be decided where BSON is known, but the editor would no
   longer show what ran, and the plugin protocol would grow a request
   for each kind; the plan wants the statement visible and editable.
3. **Core writing BSON-typed values from a sample it reads itself.**
   Core would have to query the collection for types; the app already
   holds the rows shown, which is the sample the user sees.

## Consequences

- A new dialect browses by implementing `Browser`; the binary's browsing
  code has no dialect branches.
- A filter's value is typed from the rows shown: a field of a type the
  rows shown don't have (all absent, or another type in documents not
  yet loaded) is compared as typed text or number, and may match
  nothing. A raw `{…}` filter is the way to say a type exactly.
- The current database for MongoDB is known to the application from the
  connection's options and the last `use` that succeeded on the session,
  so that the statements for another database say `db.getSiblingDB(…)`.
- Loading more rows re-runs the statement with a larger limit, as for
  SQL; see the plan's 34.4 notes for what it costs on a large
  collection.
