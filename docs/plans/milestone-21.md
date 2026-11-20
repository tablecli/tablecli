# Milestone 21 — review follow-ups and speed

Goal: the two questions milestone 20 left open are closed (string literals
on ClickHouse and ODBC, a name defined both in an untrusted project and by
the user), and tablecli starts and shows its first rows faster than any
tool in [the comparison](../comparison.md). That comparison first said the
fastest tool started in 47 ms and showed rows in 62 ms against tablecli's
86 and 119; half of that gap was the measurement (21.4), the rest is
21.3. Measured properly and with 21.3 in, tablecli starts in 19 ms and
shows its first rows in 4 ms; the next fastest takes 55 and 38.

| # | Task | Status |
|---|---|---|
| 21.1 | String literals follow the dialect: ClickHouse has its own, Postgres writes escape strings, an unknown dialect refuses a text with a backslash | Done |
| 21.2 | A name that an untrusted project defines is an error, also when the user has a connection of that name | Done |
| 21.3 | Start-up: plugins aren't started at every launch (their description is kept), and a frame is one write to the terminal | Done |
| 21.4 | The comparison measured properly: millisecond timing, tools interleaved, every launch the second in its home | Done |
| 21.5 | Benchmarks and the comparison re-run; two tests that failed on a busy machine made robust | Done |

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

## 21.3 Start-up

Measured with the debug log (`--log debug` now marks the phases of a
start) on a second launch of `tablecli bench.db` in a pseudo-terminal:

| Phase | Before | After |
|---|---|---|
| The operating system starts the process, until `main` runs | about 15 ms | about 15 ms |
| Plugin discovery | 21 ms | under 1 ms |
| Settings, theme, terminal mode | 2 ms | 2 ms |
| `state.db` opened, layout loaded | 1 to 2 ms | 1 to 2 ms |
| First frame | 6.8 ms | 2 ms |

(On a machine that was busy at the time: an idle one starts a process in
about 5 ms.)

- **Plugins.** Every start ran each plugin once to ask which adapters it
  serves: 21 ms for the DuckDB plugin, two thirds of the start, and 11 ms
  of a headless `-e`. The answer only depends on the executable, so it is
  kept in `plugins.json` in the state directory with the file's size and
  modification time, and a plugin is started for it only when it is new
  or changed (or tablecli is). This is also the smaller answer to the
  review's note that every `tablecli-*` program next to the binary ran at
  every start: now once, until it changes.
- **Frames.** The screen was drawn straight to stderr, which is
  unbuffered, and the terminal backend writes each run of cells
  separately, so a full frame was thousands of `write` calls: 0.5 ms to
  render the first frame, 6 ms to send it. Through a 64 KiB buffer,
  flushed by ratatui at the end of each draw, a frame is one write. Every
  large redraw gains (a page of results, a resize), not only the first.

Not done, because it is the operating system's: the 5 to 15 ms before
`main`. A SQLite-only build starts as slowly as the full one, so it isn't
the binary's size; loading the system frameworks tablecli links (Security
for the keychain, CoreFoundation, SystemConfiguration) is part of it.

## 21.4 The comparison, measured properly

The first version of `scripts/bench-compare.py` looked at the screen every
20 ms and ran all launches of one tool before the next. Both were wrong:
times came out in 20 ms steps (tablecli's 3 ms to the first rows read as
21, and on a slower moment as 119), and a machine that changed speed
during the run gave one tool the fast minutes and another the slow ones.
The script now reads output as it arrives, makes one launch of each tool
per round, and times the second launch in each home directory, so what a
tool keeps between starts is there. The table in `docs/comparison.md`
published with milestone 20 understated tablecli and is replaced.
