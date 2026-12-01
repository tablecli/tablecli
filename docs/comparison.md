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

Apple M3 Pro (12 cores, 36 GB), macOS 15.7, 2026-11-22. A SQLite table of
one million rows (an integer key, a text, a real, a timestamp and a small
JSON document). Every tool with its default settings, in a terminal of
160 × 50; each figure is the median of five rounds after one warm-up
round.

| Measure | tablecli | Harlequin | lazysql | rainfrog | sqlit |
|---|---|---|---|---|---|
| Version | 0.1.0-rc.3 with milestone 23 | 2.17.0 | 0.7.0 | 0.4.7 | 1.6.5 |
| Written in | Rust | Python | Go | Rust | Python |
| Install size | 15 MiB | 227 MiB | 29 MiB | 72 MiB | 174 MiB |
| Start until the database is on screen | 21 ms | 432 ms | 53 ms | 106 ms | 449 ms |
| Memory, idle | 10 MiB | 128 MiB | 24 MiB | 26 MiB | 154 MiB |
| Rows a `select *` over the table loads by default | 10,000 | 100,000 shown of 1,000,000 | 1,000 | 1,000,000 | 10,000 |
| That query: first rows on screen | 5 ms | 1.11 s | 38 ms | 4.46 s | 246 ms |
| Memory with that result on screen | 15 MiB | 375 MiB | 33 MiB | 2,532 MiB | 274 MiB |

Over the five rounds tablecli started in 19 to 27 ms, lazysql in 44 to
67, Harlequin in 424 to 476.

## Reading the numbers

- **Install size is not like for like.** Harlequin's 227 MiB includes
  DuckDB, which it is built around. tablecli's 15 MiB does not: DuckDB is
  the `tablecli-duckdb` plugin that ships in the same download, another
  45 MiB, so 60 MiB with it. For the two Python tools the figure is their
  virtual environment (installed with `uv tool install` on CPython 3.12)
  and leaves out the Python interpreter itself, which they need and the
  others don't. lazysql was built with `go install`; rainfrog is
  Homebrew's build.
- **The tools load different amounts by default**, which is why the row
  above the query timings is there. The like-for-like pair is tablecli
  and sqlit (both stop at 10,000 rows). When a query returns more than
  that, tablecli, sqlit and lazysql show a capped number of rows,
  Harlequin reports all 1,000,000 and shows the first 100,000, and
  rainfrog loads every row, which is where its 4.5 s and 2.5 GiB come
  from: it shows nothing until the last row has arrived.
- **tablecli shows rows as they arrive**, which is why its first rows are
  on screen after 5 ms while the query is still running: the 10,000 rows
  take about 10 ms in all.
- **Start-up and idle memory are where the runtime shows.** The two
  Python tools take a little under half a second to draw the database
  and hold 130 to 155 MiB before any query; the three compiled ones are up in about a
  tenth of a second or less with 10 to 26 MiB.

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
  until its catalog pane shows the opened database (a text that only
  appears once the connection is made; the patterns are in the script).
  Output is read as it arrives, so the time is the program's.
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
```

It needs Python 3.9 or newer (standard library only) and whichever of the
other tools are installed; a tool that isn't on `PATH` is left out. The
"rows loaded by default" row is read off each tool's own status line, not
printed by the script.
