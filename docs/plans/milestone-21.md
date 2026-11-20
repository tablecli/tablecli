# Milestone 21 — review follow-ups and speed

Goal: the two questions milestone 20 left open are closed (string literals
on ClickHouse and ODBC, a name defined both in an untrusted project and by
the user), and tablecli starts and shows its first rows faster than any
tool in [the comparison](../comparison.md), where the fastest one starts
in 47 ms and shows rows in 62 ms against tablecli's 86 and 119.

| # | Task | Status |
|---|---|---|
| 21.1 | String literals follow the dialect: ClickHouse has its own, Postgres writes escape strings, an unknown dialect refuses a text with a backslash | Done |
| 21.2 | A name that an untrusted project defines is an error, also when the user has a connection of that name | Planned |
| 21.3 | Start-up: where the time goes, and what can wait until it is needed | Planned |
| 21.4 | First rows: where the time goes between the key that runs a query and the first row drawn | Planned |
| 21.5 | Benchmarks and the comparison re-run | Planned |

## 21.1 String literals

`quote_literal` doubled backslashes for MySQL only. ClickHouse, which was
`Dialect::Ansi`, and many databases behind ODBC read a backslash as an
escape: a cell or CSV value such as `\' OR 1=1 -- ` written as
`'\'' OR 1=1 -- '` ends the string after the first quote on those servers,
and the rest runs as SQL. In a filter that shows the wrong rows; in an
edit's `WHERE` it changes or deletes every row.

- `Dialect::ClickHouse`: backslash escapes in strings and in quoted names,
  backtick names; the adapter uses it; plugins can name it
  (`"clickhouse"`).
- Postgres: a text with a backslash is written as an escape string
  (`E'…'`), which reads the same whatever `standard_conforming_strings`
  is set to.
- `Dialect::Ansi` (ODBC sources, plugins that name no dialect) doesn't say
  how it reads a backslash, and no literal is right for both readings. A
  text with a backslash can't be written there: `quote_literal` and
  `sql_literal` return an error, and filters, edits, imports and followed
  keys say so instead of running. Text that is only copied (rows as
  `INSERT`s) falls back to standard quoting.

Done when: unit tests hold the hostile text for each dialect and check
with the splitter that each literal is one string; integration tests read
the literals back from ClickHouse and from Postgres with
`standard_conforming_strings` on and off.

Left for the backlog: a connection, not only an adapter, should be able to
name its dialect, so that ODBC to MySQL or Snowflake gets backslash
escapes and SQL Server over ODBC gets brackets (today the ODBC adapter is
`Ansi` whatever is behind it). MySQL with `NO_BACKSLASH_ESCAPES` stores a
doubled backslash (safe, but not the text that was typed).
