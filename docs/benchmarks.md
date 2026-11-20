# Benchmarks

How fast and how light tablecli is, measured with
[`scripts/bench.sh`](../scripts/bench.sh) so anyone can rerun them:

```sh
scripts/bench.sh              # SQLite
scripts/bench.sh --postgres   # also Postgres, in a throwaway Docker container
                              # (or TABLECLI_BENCH_POSTGRES_URL)
```

The script builds the release binary, generates the data (a table of one
million rows: an integer key, a text, a real, a timestamp and a small JSON
document), and prints the median of five runs. It runs with an empty home
directory, so no settings, history or saved tabs get in the way.

## Results

Apple M3 Pro (12 cores, 36 GB), macOS 15.7, Rust 1.99, tablecli 0.1.0-rc.3
with milestone 20 (2026-11-20); Postgres 17 in Docker on the same machine.

| Measure | tablecli |
|---|---|
| Release binary (all default adapters) | 14.8 MiB |
| Start and exit (`--version`) | 5 ms |
| Peak memory, `--version` | 4.4 MiB |
| SQLite: open, `SELECT 1`, print | 17 ms |
| SQLite: 1,000,000 rows × 5 columns to CSV | 0.60 s |
| SQLite: peak memory streaming 1,000,000 rows | 12.4 MiB |
| SQLite: first 10,000 of 1,000,000 rows | 21 ms |
| TUI: memory with 10,000 rows on screen | 15.6 MiB |
| Postgres: connect, `SELECT 1` | 21 ms |
| Postgres: 1,000,000 rows × 5 columns to CSV | 1.37 s |
| Postgres: peak memory streaming 1,000,000 rows | 10.4 MiB |
| Postgres: first 10,000 of 1,000,000 rows (server-side cursor) | 34 ms |
| Postgres: first 10,000 rows of a 100M-row join | 98 ms |

## What the numbers say

- **Memory stays flat with result size.** Rows stream from the driver to
  the output (or the grid) in batches; printing a million rows peaks at
  about 12 MiB, less than the binary itself.
- **The grid is cheap.** The TUI holding 10,000 rows of five columns uses
  under 16 MiB; the grid keeps at most the row limit (10,000 by default,
  `--limit`) and a memory cap per result (`--max-result-mb`, 256 MiB).
- **A limit stops the server.** On Postgres, a query with a row limit
  reads through a server-side cursor ([ADR 0013](decisions/0013-postgres-server-side-cursors.md)):
  the first 10,000 rows of a 100-million-row join arrive in 98 ms, and the
  server never produces the rest. (A set-returning function in `FROM`,
  such as `generate_series`, is computed in full by Postgres before the
  first row, cursor or not.)
- **Starting is instant.** One static binary, no runtime to load: 5 ms to
  start and exit. Opening a database takes longer than it has to: with the
  DuckDB plugin next to the binary, about 11 of the 17 ms for `SELECT 1`
  on SQLite are the plugin answering a handshake at every start (8 ms
  without it). Starting plugins only when they are needed is in the
  backlog.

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
