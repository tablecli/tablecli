# Milestone 35 — MongoDB: write

Goal: what a SQL table has for changing data, a MongoDB collection has
too: a cell edited in the grid, a document added, removed or rewritten
whole, the shell's methods that write run from the editor, indexes and
collections made and dropped, a file imported. Every change is shown as
the statement it is before it runs, behind the guards SQL has: nothing
in read-only mode, a confirmation on a production connection, a second
look at what destroys data.

Milestone 34 left the ground for it: the guard already knows which
statements write and which destroy (ADR 0022), the parser already names
the methods that write (and refuses them, saying this version reads
only), the grid tells an absent field from a null one and keeps each
value's exact type (ADRs 0023 and 0024), and `s` already writes the
statements that create a collection and its indexes.

| # | Task | Status |
|---|---|---|
| 35.1 | The methods that write, from the editor | To do |
| 35.2 | A cell edited in the grid | To do |
| 35.3 | A document added, removed, rewritten whole | To do |
| 35.4 | Indexes and collections | To do |
| 35.5 | Import | To do |
| 35.6 | Documentation, and "reads only" taken out | To do |

## Decisions to take here

Each gets a decision record when its task is done.

- **No transaction around a review's changes, unless the server has
  them.** A standalone server has no multi-document transactions; a
  replica set and a sharded cluster do. The app already knows how to
  apply edits on a connection without transactions (one statement at a
  time, saying exactly which were made if one fails). Start there for
  every MongoDB connection; use a transaction on a replica set only if
  it can be done without a second code path that is rarely run and so
  rarely right.
- **A document is found by its `_id`, and the update says what was
  there.** `updateOne({_id: …}, {$set: {total: 130}})` overwrites
  whatever another client wrote meanwhile. Decide between the `_id`
  alone (what the SQL edits do with a primary key) and the `_id` with
  the old value of each edited field in the filter, which changes
  nothing when the field was changed elsewhere and says so. On a sharded
  collection an update by `_id` alone can need the shard key: say what
  happens there, from a real cluster or as a known limit.
- **What is typed into a cell.** The value takes the type the cell had
  (a number stays a number, a date a date, an ObjectId an ObjectId), as
  the filter bar does; shell syntax says another type exactly
  (`NumberLong("5")`, `ISODate("…")`, `null`, a document, an array). A
  cell that is absent can be given a value (`$set`) and a cell with a
  value can be made absent (`$unset`), which is not the same as null:
  both need a key.

## 35.1 The methods that write, from the editor

`insertOne`, `insertMany`, `updateOne`, `updateMany`, `replaceOne`,
`deleteOne`, `deleteMany`, `findOneAndUpdate`, `findOneAndReplace`,
`findOneAndDelete`, `bulkWrite`, and on a collection `drop`,
`createIndex`, `createIndexes`, `dropIndex`, `dropIndexes`,
`hideIndex`, `unhideIndex`, `renameCollection`; `db.createCollection`,
`db.createView`, `db.dropDatabase`. Each is read by the adapter's
parser into the server's command, as the reading methods are, with the
options the shell takes (`upsert`, `arrayFilters`, `collation`, `hint`,
`ordered`, `writeConcern`, `returnDocument`, …).

- The outcome is said in words: "2 documents matched, 1 modified",
  "inserted 3 documents" with their `_id`s when the server made them,
  "deleted 12 documents", an upsert's `_id`; `findOneAnd…` shows the
  document.
- A write error names the document it is about (`writeErrors`: the
  index in the batch, the duplicate key, the validation rule that
  refused it, with the rule's own details).
- `updateOne` and `updateMany` with a second argument that has no
  update operator are refused as the shell refuses them (it would
  replace the document); `replaceOne` with operators likewise.
- The guards: refused in read-only mode; confirmed on a production
  connection; a statement that destroys data is confirmed where SQL's
  are. `updateMany` and `deleteMany` with an empty filter touch every
  document: treated as an `UPDATE` or `DELETE` without `WHERE` is.
- The statements `s` shows for a collection (34.5) now run as written.
- The up-front refusal "this version of tablecli reads MongoDB only"
  goes away, here for the methods, in 35.2 and 35.3 for the grid.

Done when: each method runs against a real server with the result
`mongosh` gives, on MongoDB 6, 7 and 8; each guard is tested through the
app; a failed write in a batch says which document and why.

## 35.2 A cell edited in the grid

On a browsed collection, as on a table: `e` changes a cell, `u` undoes,
`w` reviews and applies. The review lists the statements,
`db.orders.updateOne({_id: 3}, {$set: {status: "shipped"}})`, one per
document (several cells of one document in one `$set`).

- Editable when the result is a collection's documents with `_id` among
  the columns (a projection without `_id`, an `aggregate`, a view: not
  editable, saying why).
- A nested field is edited from the JSON tree (`e` on a value there),
  as `$set: {"customer.city": "Lima"}`; an element of an array by its
  index (`"tags.0"`).
- Null, absent and empty text are three things: keys to set null and to
  remove the field (`$unset`).
- After applying, the documents are read again, as rows are.

Done when: tested through the app on a real server for each type the
grid shows (the exact types of ADR 0024 keep their type through an
edit), for a nested field and an array element, for null against
absent, and for a failure in the middle of several documents (what was
changed is said exactly).

## 35.3 A document added, removed, rewritten whole

- `d` marks documents for removal (`deleteOne({_id: …})` in the review).
- `a` adds a document: written in the shell's syntax, in the editor
  pane or in `$EDITOR` as the rest of the app does for long text,
  starting from the fields of the collection (from the sample) or from
  the document under the cursor (duplicate, without its `_id`).
  `insertOne` in the review.
- A document is rewritten whole the same way: its text opened, changed,
  and `replaceOne({_id: …}, {…})` in the review. Field order is the
  document's own, not the grid's columns (which closes the note 34.3
  left about field order).
- A validation rule's refusal is shown with the rule's own explanation
  (`errInfo.details`), at the document.

Done when: tested through the app on a real server, with a collection
that has a validation rule, a unique index (a duplicate refused and
said), and documents larger than a screen.

## 35.4 Indexes and collections

From the structure page and the catalog, each shown as its statement
and confirmed before it runs:

- An index made from a form (keys and directions, unique, sparse,
  partial filter, TTL, hidden, name), dropped, hidden and shown again
  (hiding first is how an index is safely tried without).
- A collection made (plain, capped, time series, with a validation
  rule), renamed, dropped; a validation rule changed (`collMod`).
- Building an index on a large collection takes time: it shows as
  running, can be left running, and the structure page says an index is
  being built (`$currentOp`).

Done when: tested on a real server; an index build of some seconds is
seen running and finished.

## 35.5 Import

`:import orders.jsonl` into a collection, as `:import` loads a file
into a table: JSON Lines and a JSON array, in Extended JSON (what
tablecli's own export and `mongoexport` write), and CSV with the types
the SQL import infers. `insertMany` in batches, unordered or stopping at
the first error (asked), with progress, cancel, and at the end how many
went in and which did not and why.

Done when: a collection exported from tablecli and one exported with
`mongoexport` are imported and compared on the server with types, as
34.3's round trip does the other way; a file with bad lines says which.

## 35.6 Documentation, and "reads only" taken out

`docs/usage.md`'s MongoDB section gets editing, the methods that write
and import, each example run for real; the README, the adapters and
plugins pages and the release notes stop saying "reads only".

Done when: a first-time reader can change a document, add an index and
import a file from the documentation alone.

## Not in this milestone

- The dashboard and maintenance actions (`compact`, `validate`, the
  profiler): milestone 36.
- Transactions typed by hand across statements (`session.startTransaction`):
  that is JavaScript's way; a note in the documentation.
- Change streams, GridFS.
