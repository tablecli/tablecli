# 24. Exact values: a cell can carry its source's own JSON

- **Status:** Accepted (2026-12-08)

## Context

Plan 34.3 asks that a MongoDB result exported to JSON Lines be read back
by `mongoimport` as the same documents, types included, while the grid
shows each value plainly: an ObjectId as its 24 characters, a date as a
timestamp, a long as an integer. Core's `Value` keeps a kind per cell
(ADR 0004), but several BSON types share one: an int32 and an int64 are
both `Value::Int`, an ObjectId, a regular expression, a timestamp and
MinKey are all `Value::Other`, binary keeps its bytes but not its
subtype, and a double without a fraction is written `2` by a JSON
export, which reads back as an int32. Nested documents already keep
their types: they are JSON cells written in Extended JSON (34.1).

Where could an export learn the exact type of a top-level value?

1. **The dialect.** The export of a MongoDB result maps each core
   variant to Extended JSON. It can't: `Value::Int` doesn't say int32
   or int64, `Value::Other` doesn't say ObjectId or regex.
2. **A mark on the column.** The column's type is its first value's;
   the fields of documents that differ often mix types (an int in one
   document, a long or a double in another), so a column can't say.
3. **The value itself.**

## Decision

**The value carries it: `Value::Exact(Box<Exact>)`, where `Exact` holds
the value shown (`shown`, a plain `Value`) and the value as one JSON value
in its source's own terms (`json`).**

- Everything that looks at what a cell is (the grid's style and
  alignment, sort, filter, the chart, the cell view, `is_null`,
  `is_numeric`, `Display`) looks at `Value::plain()`, which is `shown`.
  CSV, TSV and plain copies write the text shown. A JSON or JSON Lines
  export, and a copy as JSON, write `json` in the value's place (if it
  isn't valid JSON, which a plugin could send, the value shown is
  written instead).
- The MongoDB adapter makes an `Exact` only where plain JSON written
  from the shown variant would read back as another type: ObjectId,
  int64, dates, Decimal128, binary (UUID or bytes, with its subtype),
  regular expressions, timestamps, MinKey and MaxKey, JavaScript code,
  symbols, `undefined`, and doubles that are written without a fraction
  (`2.0`, `1e300`) or aren't finite. Strings, booleans, nulls, int32 and
  doubles with a fraction stay plain, as do nested documents and arrays
  (JSON cells already in Extended JSON).
- No other adapter makes one, so other databases' exports don't change.
- The plugin protocol: `{"t": "exact", "v": <shown>, "json": "…"}`, sent
  only to a host that said `"documents": true` (ADR 0023); an older host
  gets `v`.
- `Value` stays 24 bytes: the variant is a box.

## Alternatives

- **Variants of MongoDB's own in core** (`ObjectId`, `Int32`, …): core
  would know one database's types, and the next document store would
  add its own.
- **Write Extended JSON for every value of a MongoDB export, by the
  dialect, and guess the ambiguous ones** (an integer that fits in 32
  bits as int32): a long that holds 5 would come back an int, which is
  what the plan rules out.

## Consequences

- An exact cell costs a box and its JSON text besides the value shown:
  about 70 bytes more for an ObjectId. Only MongoDB results have them,
  and only for the types above.
- Code that matches on a cell's variant must look through `plain()`;
  code that forgets sees an `Exact` as "another kind" (shown as text,
  not right-aligned). The spots that matter were changed and are
  tested.
- A document's fields are exported in the order of the result's
  columns (`_id`, then the order first seen), not each document's own
  order; values and types are the same.
