# Benchmarks

How fast and how light tablecli is, measured with
[`scripts/bench.sh`](../scripts/bench.sh) so anyone can rerun them:

```sh
scripts/bench.sh              # SQLite
scripts/bench.sh --postgres   # also Postgres, in a throwaway Docker container
                              # (or TABLECLI_BENCH_POSTGRES_URL)
```

The script builds the release binary (or measures the one `TABLECLI_BIN`
names, such as an installed one), generates the data (a table of one
million rows: an integer key, a text, a real, a timestamp and a small JSON
document), and prints the median of five runs. It runs with an empty home
directory, so no settings, history or saved tabs get in the way.

## Results

Apple M3 Pro (12 cores, 36 GB), macOS 15.7, tablecli 0.1.0 (the released
binary, as Homebrew installs it), 2026-12-01; Postgres 17 in Docker on the
same machine.

| Measure | tablecli |
|---|---|
| Release binary (all default adapters) | 14.9 MiB |
| Start and exit (`--version`) | 4 ms |
| Peak memory, `--version` | 4.2 MiB |
| SQLite: open, `SELECT 1`, print | 5 ms |
| SQLite: 1,000,000 rows × 5 columns to CSV | 0.59 s |
| SQLite: peak memory streaming 1,000,000 rows | 11.7 MiB |
| SQLite: first 10,000 of 1,000,000 rows | 10 ms |
| TUI: memory with 10,000 rows on screen | 15.3 MiB |
| Postgres: connect, `SELECT 1` | 10 ms |
| Postgres: 1,000,000 rows × 5 columns to CSV | 1.33 s |
| Postgres: peak memory streaming 1,000,000 rows | 10.4 MiB |
| Postgres: first 10,000 of 1,000,000 rows (server-side cursor) | 22 ms |
| Postgres: first 10,000 rows of a 100M-row join | 80 ms |

## What the numbers say

- **Memory stays flat with result size.** Rows stream from the driver to
  the output (or the grid) in batches; printing a million rows peaks at
  under 12 MiB, less than the binary itself.
- **The grid is cheap.** The TUI holding 10,000 rows of five columns uses
  under 16 MiB; the grid keeps at most the row limit (10,000 by default,
  `--limit`) and a memory cap per result (`--max-result-mb`, 256 MiB).
- **A limit stops the server.** On Postgres, a query with a row limit
  reads through a server-side cursor ([ADR 0013](decisions/0013-postgres-server-side-cursors.md)):
  the first 10,000 rows of a 100-million-row join arrive in 80 ms, and the
  server never produces the rest. (A set-returning function in `FROM`,
  such as `generate_series`, is computed in full by Postgres before the
  first row, cursor or not.) On MySQL and MariaDB the session's
  `sql_select_limit` stops a plain `SELECT` at the limit
  ([ADR 0019](decisions/0019-row-limit-on-the-server.md)): 10,000 rows of
  a million-row table in 80 ms instead of 1.55 s (measured for that
  decision with a debug build and local containers, not by the script
  here). SQL Server still reads the rest of the result.
- **Starting is instant.** One static binary, no runtime to load: about
  5 ms to start and exit, or to open a SQLite file and print a row. The
  TUI has the database on screen 7 to 27 ms after it is launched,
  depending on how busy the machine is
  ([comparison.md](comparison.md)). Plugins don't slow this down: what a
  plugin serves is remembered, so it is started when one of its
  connections is opened, not at every launch.

How this compares with other terminal database tools on the same file is
in [comparison.md](comparison.md).

## Method notes

- Times are wall-clock, measured around the process with Perl's
  `Time::HiRes`; peak memory is the maximum resident set size from
  `/usr/bin/time` (`-l` on macOS, `-v` on Linux).
- The TUI is measured by running it in a pseudo-terminal with `expect`,
  which answers the terminal's queries, types the query and runs it with
  `Alt+Enter`; its resident memory is read once the result is on screen.
- Headless runs (`-e`) write CSV to `/dev/null`, so the time is the
  database plus decoding and formatting, not a terminal's drawing speed.
- Rerun on your machine before comparing: numbers depend on the disk, the
  CPU and, for servers, the network.
