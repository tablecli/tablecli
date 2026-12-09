# Compared with other terminal database tools

How heavy and how fast tablecli is next to four other terminal tools for
SQL databases, measured on the same SQLite file with
[`scripts/bench-compare.py`](../scripts/bench-compare.py) so anyone can
rerun it. tablecli's own numbers, with Postgres, are in
[benchmarks.md](benchmarks.md).

This page measures weight and speed, nothing else. It says nothing about
features, and each of these tools does things the others don't:
[Harlequin](https://harlequin.sh) (the closest to tablecli in what it
does, and the one that showed how good a SQL IDE in the terminal can be),
[lazysql](https://github.com/jorgerojas26/lazysql),
[rainfrog](https://github.com/achristmascarl/rainfrog) and
[sqlit](https://github.com/Maxteabag/sqlit).

## Results

Apple M3 Pro (12 cores, 36 GB), macOS 15.7, 2026-12-01. A SQLite table of
one million rows (an integer key, a text, a real, a timestamp and a small
JSON document). Every tool with its default settings, in a terminal of
160 × 50; each figure is the median of eleven rounds after one warm-up
round.

| Measure | tablecli | Harlequin | lazysql | rainfrog | sqlit |
|---|---|---|---|---|---|
| Version | 0.1.0 | 2.18.0 | 0.7.0 | 0.4.7 | 1.7.0 |
| Written in | Rust | Python | Go | Rust | Python |
| Install size | 15 MiB (59 with DuckDB) | 228 MiB | 29 MiB | 72 MiB | 173 MiB |
| Start until the database is on screen | 24 ms | 431 ms | 65 ms | 112 ms | 463 ms |
| Memory, idle | 10 MiB | 124 MiB | 24 MiB | 26 MiB | 152 MiB |
| Rows a `select *` over the table loads by default | 10,000 | 100,000 shown of 1,000,000 | 1,000 | 1,000,000 | 100,000 |
| That query: first rows on screen | 6 ms | 1.12 s | 36 ms | 4.35 s | 284 ms |
| Memory with that result on screen | 15 MiB | 364 MiB | 33 MiB | 2,532 MiB | 277 MiB |

The same query with the same number of rows loaded, 10,000: tablecli as
above, Harlequin started with `--limit 10000`, lazysql with
`max_query_rows = 10000` in its settings.

| Measure | tablecli | Harlequin, `--limit 10000` | lazysql, `max_query_rows = 10000` |
|---|---|---|---|
| First rows on screen | 6 ms | 134 ms | 36 ms |
| Memory with that result on screen | 15 MiB | 135 MiB | 60 MiB |

lazysql's column was measured a day later, 2026-12-02, in eleven rounds of
its own next to tablecli and lazysql with its default: there lazysql with
its default measured 38 ms and 33 MiB, as in the first table, and tablecli
3 ms and 15 MiB. Ten times the rows cost lazysql no time to the first row
and 27 MiB: like tablecli it shows rows as they arrive (100 at a time, its
status line counts them up), so the first ones are on screen equally soon
whatever the limit. Harlequin shows a result once it has all of it, which
is why its time follows the limit.

Over the eleven rounds tablecli started in 8 to 27 ms, lazysql in 33 to
68, rainfrog in 86 to 119, Harlequin in 414 to 482 and sqlit in 447 to
571.

## Reading the numbers

- **Install size is not like for like.** Harlequin's 228 MiB includes
  DuckDB, which it is built around. tablecli's 15 MiB does not: DuckDB is
  the `tablecli-duckdb` plugin that ships in the same download, another
  44 MiB, so 59 MiB with it (the MongoDB plugin, added since, is about
  5 MiB more). For the two Python tools the figure is their
  virtual environment (installed with `uv tool install` on CPython 3.12)
  and leaves out the Python interpreter itself, which they need and the
  others don't. tablecli is the released binary, as Homebrew installs
  it; lazysql was built with `go install`; rainfrog is Homebrew's build.
- **The tools load different amounts by default**, which is why the row
  above the query timings is there, and why the second table has
  tablecli, Harlequin and lazysql at the same limit. With their defaults, tablecli
  and lazysql show a capped number of rows, sqlit loads 100,000 and says
  the result is truncated, Harlequin reports all 1,000,000 and shows the
  first 100,000, and rainfrog loads every row, which is where its 4.4 s
  and 2.5 GiB come from: it shows nothing until the last row has arrived.
  Loading more by default is a choice, not a fault: there is more to
  scroll through without running the query again.
- **tablecli shows rows as they arrive**, which is why its first rows are
  on screen after 6 ms while the query is still running: the 10,000 rows
  take about 10 ms in all.
- **Start-up and idle memory are where the runtime shows.** The two
  Python tools take a little under half a second to draw the database
  and hold 125 to 150 MiB before any query; the three compiled ones are
  up in about a tenth of a second or less with 10 to 26 MiB.
- **Short start times move with the machine.** These rounds ran while
  the machine was busy with other programs, and at such moments it runs
  a short program up to three times slower (the measuring script slowed
  by the same factor). In five rounds the same day with less going on,
  tablecli started in 7 ms, lazysql in 29, rainfrog in 87, Harlequin in
  403 and sqlit in 456. The table has the slower run.

## Method

- Each tool runs in a pseudo-terminal, in a home directory of its own, so
  no settings or history of yours get in the way. The script answers the
  queries a terminal would (background colour, cursor position, device
  attributes).
- **Every measured launch is the second one in its home directory.** The
  first only opens the database and quits. What a tool writes the first
  time it runs (settings, caches, tablecli's list of plugins) is then
  there, as it is on every day after the first.
- **One launch of each tool per round**, not all launches of one tool and
  then the next: a machine speeds up and slows down while it is measured,
  and this way every tool gets its share of both.
- **Start until the database is on screen:** from launching the program
  until it shows the opened database (a text that only appears once the
  connection is made, such as the connected mark in tablecli's status bar
  or the database's name in Harlequin's catalog; the patterns are in the
  script). Output is read as it arrives, so the time is the program's.
- **Memory:** the resident memory of the program and its child processes,
  from `ps`, read once it has stopped growing.
- **First rows on screen:** the script types `select * from events` into
  each tool's editor with that tool's own keys and counts from the key
  that runs the query to the first row of the result appearing.
- **Install size:** the size of the binary, or of the whole virtual
  environment for a Python tool.
- Commands: `tablecli bench.db`, `harlequin -a sqlite bench.db`,
  `lazysql bench.db`, `rainfrog --url sqlite://…/bench.db`,
  `sqlit connect sqlite --file-path bench.db`.

An earlier version of this page had different timings (tablecli 86 ms to
start, Harlequin 2.5 s). The script then looked at the screen only every
20 ms, ran each tool's launches in a block, and timed first-ever launches
in an empty home directory; all three are fixed, and the old numbers were
wrong for every tool, in both directions.

Only SQLite, one machine, default settings, these versions: rerun it on
yours before quoting it, and with other settings if you use them. If a
number here is unfair to a tool, or a setting would be the better
comparison, please [open an issue](https://github.com/tablecli/tablecli/issues):
the aim is a table its authors would agree with.

## Running it

```sh
cargo build --release
scripts/bench-compare.py                         # every tool found on PATH
scripts/bench-compare.py --only tablecli,harlequin --runs 3 --rows 100000
scripts/bench-compare.py --only tablecli,harlequin-10k,lazysql-10k   # the others at tablecli's row limit
scripts/bench-compare.py --tablecli "$(command -v tablecli)"   # an installed tablecli
```

It needs Python 3.9 or newer (standard library only) and whichever of the
other tools are installed; a tool that isn't on `PATH` is left out. The
"rows loaded by default" row is read off each tool's own status line, not
printed by the script.
