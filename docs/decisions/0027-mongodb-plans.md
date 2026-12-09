# 27. A MongoDB plan is read in the app, from the explain reply as one row

- **Status:** Accepted (2026-12-09)

## Context

Plan 34.6 asks `X` and `:explain analyze` on a MongoDB statement to draw
the winning plan as the tree the SQL databases have (milestone 31): each
stage in words with the server's name beside it, with `:explain analyze`
the documents returned and examined and the time, the stage doing the
most work marked, and a line when a plan reads every document to return
few.

What constrains it:

- MongoDB ships as a plugin (ADR 0021): the plugin carries rows, and the
  binary does not link the adapter.
- The server has two plan formats, the classic engine's (a nested
  `inputStage` tree) and the slot-based engine's (`explainVersion: "2"`,
  a `queryPlan` with plan node ids, and execution stages of another
  kind); an aggregation adds a `stages` array whose first stage is the
  query's. Which one comes depends on the version, the statement and a
  server parameter: on the versions tested, 6.0 runs a `find` with the
  classic engine and a `$group` with the slot-based one, 7.0 uses the
  classic engine unless told otherwise, 8.0 the slot-based one for
  `$group` and `$lookup`.
- The tree view draws `Node`s: a label, details, children and a number
  for "most work"; nothing in it is SQL's.

## Decision

**The adapter returns the explain reply as it returns any command's**
(one row, a column per top-level field); core writes the statement that
asks for it (`mongo::explain_statement`, next to the read-only guard, so
that the guard reads what is sent); **the app makes the document again
and reads it** (`explain/mongodb.rs`, next to the SQL plan readers), into
the same `Node`s. The plan model is unchanged.

- Both engines' formats are read. For the slot-based engine the tree is
  the `queryPlan`, and the figures of its execution stages are gathered
  by plan node id (returned and time from the topmost stage of a node,
  keys summed, documents from the stages that read the collection).
- Each step's own time is its time less its inputs' (the server's times
  are cumulative). The step marked is the one with the most time of its
  own; as the server counts whole milliseconds and a small query takes
  none, when no step has a millisecond of its own the step that examined
  the most documents and keys is marked. Equal steps are all marked, as
  in milestone 31. A plan not run (`X`) marks nothing.
- The line above the tree comes only from a collection scan's own
  figures: when it examined at least 1,000 documents and returned at
  most a tenth of them, "Reads N documents to return M". An index is
  named ("an index on `status` would help") only when the server
  considered no other plan, no hint was given, and the filter is made of
  comparisons an index answers (equality, ranges, `$in`, under `$and`)
  on fields other than `_id`; otherwise only the first half is said.
- A stage not known is drawn with its name and its fields. A reply not
  read (not an object, a sharded plan, a `stages` that isn't an array, a
  stage without a name, more than 800 stages) is shown as indented JSON,
  as a SQL plan of an unknown shape is.
- Plans are kept as fixtures captured from MongoDB 6.0, 7.0 and 8.0
  (`explain/mongodb_plans/`, each with the tree it draws), as milestone
  31 keeps its plans.

## Alternatives

- **Read the plan in the adapter and send a tree.** The plugin protocol
  would need a plan message, and the reader would be the only one not
  next to the others; the reply as rows needs nothing new.
- **A plan model with MongoDB's figures (documents, keys) as fields.**
  The figures are details to show; the one number the view needs is the
  work to mark, which `own` already is.
- **Mark by documents and keys examined always.** It finds the scan that
  read everything, but marks a scan over a `$group` that took most of the
  time; time is what the SQL readers mark, so it comes first.

## Consequences

- A new MongoDB stage needs nothing to be drawn (name and fields); a
  word for it is one line in the reader.
- Sharded plans are shown as text: no cluster was captured. Reading them
  is a reader change, with fixtures from a sharded cluster.
- On small collections every time is 0 ms and the mark follows the work;
  the server's times are estimates (`executionTimeMillisEstimate`), and
  the whole statement's time is said under the tree.
