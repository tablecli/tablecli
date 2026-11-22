# 0004 — Typed `Value` enum without date/decimal crates

- **Status:** Accepted (2026-11-09)

## Context
Converting every cell to `String` (as simple browsers do) makes NULL and the text `"null"` look the
same and nothing knows a column is numeric. Fully typed values (chrono,
rust_decimal, serde_json) add dependencies and conversion work for a tool that
mostly *displays* data.

## Decision
`Value` has distinct variants for null, booleans, signed/unsigned integers, floats,
text, bytes, lists and JSON, plus *kinded strings* for `Decimal`, `Date`, `Time`,
`Timestamp`, `TimestampTz`, `Interval` and `Uuid`. Drivers format those once, in a
canonical ISO-like form. Unknown types become `Other(String)`.

## Alternatives
- **chrono / time + rust_decimal:** precise arithmetic and sorting we do not need
  yet; heavier binary; every driver maps differently.
- **Arrow arrays (as some Python tools do):** great for analytics and export, but a large
  dependency; can be added later as an export path.

## Consequences
- The UI can right-align numbers, dim NULLs, style booleans, render bytes as hex.
- Sorting by temporal columns works lexicographically thanks to the ISO format.
- If editing or typed export needs real types later, variants can gain parsed
  payloads without changing adapters' public contract much.

## Revisited (2026-11-16)
The Postgres adapter now depends on `jiff` for time zones. Moving core's
date formatting (`temporal.rs`) to it was considered and declined: the
only hand-written calculation is a dozen lines (days to year-month-day),
the psql-style output (`BC`, `1 year 2 mons`) stays custom either way,
`jiff`'s dates stop at year 9999 while Postgres and DuckDB go far beyond
(so a fallback would remain), and core would pull `jiff` into every
build, including SQLite-only ones.

## DuckDB values from Arrow (2026-11-22)
The DuckDB adapter no longer converts through the driver's row API, which
panics on Arrow types it doesn't know (a NULL-typed list element,
`TIME_NS`, string views, and others), at any depth. It steps the result's
Arrow chunks and turns each cell into a `Value` itself, using DuckDB's
type tree for what Arrow's types leave ambiguous (UHUGEINT, BIT, BIGNUM),
and Arrow's formatter, as `Other`, for a type it doesn't decode. The cost
is a few hundred lines that follow Arrow's API rather than the driver's;
in exchange a new DuckDB type becomes an unformatted cell, not a crash.
Arrow stays an internal detail of the adapter, which already had it
through the driver: nothing in core changes.

## Amended (2026-11-22): Postgres types without a decoder

`Other(String)` holds the database's own text form of a value, never raw
bytes taken for text. The Postgres driver asks for every result in
binary, and the binary form of most types the adapter has no decoder for
(ranges, records, `tsvector`, bits, `reg*`, `pg_lsn`, geometry, most
extension types) isn't text; those showed as control characters or hex.

Decision: once a statement is prepared (or a cursor's `FETCH` is), its
column types are known. If any has no decoder, the statement is run
nested in `WITH tablecli_q(...) AS (…) SELECT …` with those columns cast
to `text` (`text[]` for arrays); through a cursor, the cursor is
declared again over that query. A statement that can't be nested runs
with the simple query protocol and every value is read back from text.

Alternatives: binary decoders for more types (no end to them, and
`regclass` needs the server to name the class); the simple query protocol
for every such statement (every other column would be parsed back from
text, whose format follows session settings); per-column result formats
in the protocol (what the server supports, but tokio-postgres always asks
for binary and has no lower-level call).

Consequences: such values show as `psql` shows them, and the decoded types
are unchanged. A statement with such a column takes one or two more round
trips (three more inside a transaction when it can't be nested). In the
simple-protocol fallback, `money` shows in the session's currency format.
