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
