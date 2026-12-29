# Milestone 39 — ClickHouse, past experimental

Goal: ClickHouse stops being marked experimental in the README. A
ClickHouse user finds what they look at every day: what a table is made
of (engine, keys, partitions, parts, sizes), what the server is doing
(queries, merges, mutations, replication), and a plan they can read.

Why: the adapter was written in one milestone and never used hard. It
is the thinnest of the adapters, and ClickHouse users have little in a
terminal beyond `clickhouse-client`.

## What was tried (2026-12-23)

By hand, on ClickHouse 25.8 in a container: a table of three million
rows with every kind of column (DateTime64, UInt256, Int128, Decimal,
LowCardinality, FixedString, Array, Map, named Tuple, Nested, IPv4 and
IPv6, Nullable, Bool, Enum, JSON, a materialized column), a
ReplacingMergeTree, a view, a materialized view and a dictionary.

Works:

- Every one of those types is shown correctly in the grid and in CSV
  and JSON output (large integers and decimals as exact text).
- A table of three million rows opens in 43 ms, counts in 79 ms and
  re-sorts on the server; a full export streams in 22 MB of memory.
- Cancel stops the query on the server. Read-only mode refuses an
  `INSERT`. `--timeout` works. The DDL view shows the full
  `CREATE TABLE`.

Wrong or missing:

1. **An error is printed as raw JSON**: `tablecli: []`, `[]`,
   `["Code: 47. DB::Exception: …`. The server's message is inside a
   result that was being parsed when it failed.
2. **The structure page says almost nothing.** Columns only, each ending
   in `default` with no value after it (a materialized column is shown
   as a default). No engine, sorting key, primary key, partition key,
   sampling key, TTL, comment, settings, row count, size on disk,
   compression ratio, parts or partitions, skip indexes or projections.
   A materialized view does not show its query or where it writes; a
   dictionary does not show its source, layout or lifetime. The page
   ends with a line about foreign keys, which ClickHouse does not have.
3. **No dashboard** ("ClickHouse connections have no dashboard yet").
4. **The plan is plain text**, not the tree other databases get.
5. **The catalog:** the database named in the URL is not opened or put
   first; a materialized view's hidden `.inner_id.…` table is listed
   beside the tables; a dictionary is marked as a table.
6. **Rows cannot be edited** ("no primary key"): the sorting key is not
   taken as what identifies a row, and an edit would be a mutation
   (`ALTER TABLE … UPDATE`), which is not an ordinary update.
7. Not measured: export speed in a release build (65 s for three
   million rows in a debug build), the native protocol against HTTP.

## Tasks

| # | Task | Status |
|---|---|---|
| 39.1 | Errors as the server wrote them; the catalog (the URL's database first and open, inner tables hidden, dictionaries as dictionaries) | Done 2026-12-23 |
| 39.2 | Structure: engine and keys, TTL, sizes and parts, skip indexes, projections; a materialized view's query and target; a dictionary's source and layout | Done 2026-12-23 |
| 39.3 | Dashboard: running queries with progress and memory (kill one), merges and mutations under way, replication queues and delay, parts per table, disks, recent slow and failed queries from `system.query_log` | Done 2026-12-23 |
| 39.4 | The plan as a tree (`EXPLAIN PLAN` with `json = 1`, `indexes = 1`: parts and granules read against the total), and `EXPLAIN PIPELINE` kept as text | Done 2026-12-25 |
| 39.5 | Maintenance from the catalog menu: `OPTIMIZE`, drop or detach a partition, stop and start merges, reload a dictionary, behind the same guards as other writes | Done 2026-12-25 |
| 39.6 | Editing: decide between refusing with a reason and editing as a mutation shown before it runs; inserting rows | Done 2026-12-29: decided by the owner, no cell edits or row deletes from the grid and never a mutation run for the user (ClickHouse is for analytics); `e` and `d` open a panel with the `ALTER TABLE … UPDATE` / `DELETE` to run by hand, named by the sorting key; rows are inserted through the review, with the table's defaults |
| 39.7 | Documentation, a recording, the README mark removed | Documentation with each task; the README mark removed on 2026-12-29 (0.3.5); the recording planned |

## Open points

- A column's own TTL (`note String TTL ts + INTERVAL 30 DAY`) is not on
  the structure page: it is only in `create_table_query`, not in
  `system.columns`.
- The dashboard (39.3) was tried on 25.8 only. Replication and Queue
  run in a test on a single node that replicates: the embedded
  ClickHouse Keeper and one `ReplicatedMergeTree` table, with one
  replica (`dashboard_replication_on_a_node_with_keeper`). They were
  never run with several replicas, on a cluster or on ClickHouse
  Cloud, so a replica that lags, a queue with entries and the replica
  figures of the Overview above 0 have not been seen. Restricted users
  were tried only as one granted `system.processes` alone. Not tried on
  older servers: a missing table is a note (and empty figures on
  Overview), but a column an older server lacks fails its page with
  the server's error, the other pages still working.
- Not checked: ClickHouse before 25.8 (`system.projections` and some
  columns of `system.data_skipping_indices` are recent; what is missing
  is listed under Not read), a user refused `system.parts` (a default
  user can read it for the tables it sees), clusters (`Replicated…` and
  `Distributed` engines show their arguments only).

## Left for later

- The native protocol (port 9000): compression and progress packets.
- ClickHouse Cloud specifics, clusters (`ON CLUSTER`), Keeper.
- chDB (ClickHouse in process), as a plugin.
