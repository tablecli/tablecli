# 26. A collection's structure: a sample counted on the server, settings as Extended JSON

- **Status:** Accepted (2026-12-09)

## Context

Plan 34.5 asks `I` on a MongoDB collection to show its fields from a
sample of documents (each path, the types seen with their shares, the
share of documents that have it, as Compass's schema view does), its
indexes with every option, their sizes and uses, its validation rule
and its options (capped, time series, collation, clustered index, what
a view is a view of). The catalog lists the same fields under the
collection, and `s` shows the statements that would create it again.

What constrains it:

- A table's structure is read in core (`table_info`) with statements run
  through `Connection::execute`, at the dialect's level, so that a
  plugin gets it without code of its own. MongoDB ships as a plugin (ADR
  0021), and the plugin protocol should stay as it is.
- Core can't use the BSON crate, and parses no JSON: a nested document
  reaches it as the text of its relaxed Extended JSON (ADR 0024).
- A sample of 1,000 documents can be large, and the work must stay off
  the UI thread.
- The structure model (`TableInfo`: columns, indexes, foreign keys,
  checks, triggers, properties) has no place for a field's types and
  their shares, a validation document, or an index's partial filter.

## Decision

**The server counts the sample.** Core writes one `aggregate` (a read,
which the read-only guards let through): `$sample` of 1,000 documents
(as Compass; a random cursor when that is under 5 % of the collection,
else a read of a collection under 20,000 documents, quick either way),
then five passes that turn each document into the (path, type) pairs it
has, nested documents and the documents in arrays included, an array's
elements typed (all of them; the fields of the first hundred described),
each pair counted once per document; then `$group`. Its rows are (path,
type, documents), a few hundred at most, which `Sample::from_rows` turns
into fields. A path's names are joined by a NUL, which a field's name
can't hold (a `.` it can). The statement carries `maxTimeMS` (20 s), for
a view that computes its documents first. More than 200 fields (documents
that share none) keep the 200 most common and count the rest.

**`TableInfo` grows, and SQL adapters see nothing of it.** It gains
`sample` (the fields), `collection_options` (`listCollections`'
`options`, as relaxed Extended JSON) and `unread` (a line for each part
that couldn't be read, and why); `IndexInfo` gains `spec` (the
`listIndexes` document as Extended JSON), `size` (`$collStats`) and
`uses` (`$indexStats`). They default to empty, are filled only by the
MongoDB branch of `table_info`, and only the structure page reads them.
The application shows the documents in the shell's syntax with the JSON
reader it already has for the JSON tree (keys in order, values exact).

**Only the indexes must be read.** `$collStats` and `$indexStats` need
privileges that a user with the `read` role (for `$indexStats`) or a
narrower one lacks; a refusal is a line in `unread`, naming the action
the user lacks, and the rest is shown. A view has no indexes and isn't
asked for them.

**The catalog reads the same statement** in the adapter, when a
collection is expanded (it is kept as a table's columns are), and lists
its top-level fields with their type, or `mixed`. **`s`** is the
adapter's `ddl`, which has the BSON and writes `db.createCollection` (or
`db.createView`) and a `createIndex` for each index but `_id_`, in the
shell's syntax the adapter reads; it is shown, never run.

## Alternatives

- **Sample in the client.** Read 1,000 documents (through the plugin as
  rows of cells) and walk them in core or the application. Core would
  need a JSON parser for the nested cells, the documents would all cross
  the plugin's pipe, and the counting would happen in the app's process.
  The server already has the documents and an expression language that
  does it.
- **A command of the adapter's own** (`db.orders.schema()`), summarised
  with the BSON in hand. It changes no message of the protocol, but it is
  a statement no MongoDB shell knows, offered in the editor, and the
  guard would need a method that isn't the server's.
- **Typed fields in core for every option** (unique, sparse, TTL,
  partial filter, weights, collation, capped, time series…). Core would
  parse Extended JSON, and every new option of the server would need a
  field; the documents as the server gives them show every option,
  known or not.

## Consequences

- `I` and the catalog work the same built in and through the plugin,
  and the plugin protocol is unchanged.
- The sample's statement is long (about 7,800 characters); it is
  written by code in core (`mongo::fields_statement`) and tested against
  MongoDB 6, 7 and 8.
- Fields nested deeper than five levels are not listed (the fifth is
  shown as an `object`), nor fields of documents past an array's
  hundredth element.
- A field of the documents in an array can have several types in one
  document; each type's share is of the documents where the field has
  it, so the shares of such a field can add up to more than 100 %.
