//! The ClickHouse dashboard (milestone 39.3): its pages, written for the
//! server the connection reaches.
//!
//! Everything comes from the `system` database. Before writing the pages it
//! asks, once, which of the tables they read this user may read (one
//! `SELECT 1 … LIMIT 0` each: a refusal or a missing table is a server
//! error, and its message is kept) and whether the server has replicated
//! tables. A page whose table can't be read is a note with the server's
//! reason; the other pages still work. `system.query_log` is written only
//! when the server is configured to, and appears only after its first
//! flush: its absence is a note, not an error.
//!
//! The dashboard runs on a connection of its own
//! ([`tablecli_core::DashboardSupport::OwnConnection`]). Over HTTP each
//! statement is a request of its own, so the server would run a page next to
//! a long query on the same connection; but the application gives a shared
//! connection one statement at a time (a page would wait for the very query
//! one opens the dashboard to look at), and the connection's cancel kills
//! the statement it sent last (a page's timeout would kill the user's
//! query). Its own connection is one more HTTP client, with no session on
//! the server.
//!
//! Every query passes the read-only guard as it is; the row actions
//! (`KILL QUERY`, `KILL MUTATION`) say they write. The last page lists
//! the maintenance a table's or a dictionary's catalog menu offers
//! (milestone 39.5): `OPTIMIZE`, dropping, detaching or attaching a partition,
//! stopping and starting merges, reloading a dictionary.

use std::collections::BTreeMap;

use tablecli_core::dashboard::{Dashboard, Figure, Maintenance, Page, Unit};
use tablecli_core::{Error, Result};

use crate::Server;

/// The `system` tables the pages read.
pub(crate) const TABLES: &[&str] = &[
    "metrics",
    "events",
    "asynchronous_metrics",
    "server_settings",
    "merge_tree_settings",
    "processes",
    "merges",
    "mutations",
    "parts",
    "replicas",
    "replication_queue",
    "disks",
    "query_log",
];

/// What the dashboard depends on, as the server says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The tables of [`TABLES`] this user can't read, with the server's
    /// reason (its first line).
    pub(crate) refused: BTreeMap<&'static str, String>,
    /// The server has `Replicated…` tables (that this user sees).
    pub(crate) replicated: bool,
}

impl Facts {
    /// Why `system.<table>` can't be read, if it can't.
    fn refused(&self, table: &str) -> Option<&str> {
        self.refused.get(table).map(String::as_str)
    }
}

/// A server's refusal (`Code: 497. DB::Exception: …`), as opposed to a
/// request that didn't reach it.
fn from_server(e: &Error) -> Option<String> {
    let text = e.to_string();
    text.starts_with("Code: ")
        .then(|| text.lines().next().unwrap_or_default().trim().to_owned())
}

/// Learns what [`pages`] depends on (blocking: run off the runtime).
pub(crate) fn facts(server: &Server) -> Result<Facts> {
    let mut facts = Facts::default();
    for table in TABLES {
        match server.rows(&format!("SELECT 1 FROM system.{table} LIMIT 0")) {
            Ok(_) => {}
            Err(e) => match from_server(&e) {
                Some(reason) => {
                    facts.refused.insert(table, reason);
                }
                None => return Err(e),
            },
        }
    }
    // From the table list, not `system.replicas`, which asks Keeper.
    facts.replicated = match server.rows(
        "SELECT count() FROM system.tables WHERE engine LIKE 'Replicated%' \
         AND database NOT IN ('system', 'information_schema', 'INFORMATION_SCHEMA')",
    ) {
        Ok(rows) => rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .is_some_and(|n| n > 0),
        Err(e) if from_server(&e).is_some() => false,
        Err(e) => return Err(e),
    };
    Ok(facts)
}

/// The pages for `facts`.
pub(crate) fn pages(facts: &Facts) -> Dashboard {
    let mut pages = vec![
        overview(facts),
        queries(facts),
        merges(facts),
        mutations(facts),
        tables(facts),
        parts(facts),
    ];
    if facts.replicated {
        pages.push(replicas(facts));
        pages.push(replication_queue(facts));
    }
    pages.push(disks(facts));
    pages.push(recent(facts));
    pages.push(maintenance());
    Dashboard { pages }
}

/// The object an action's queries are about, in `system.tables`.
const THE_TABLE: &str =
    "FROM system.tables WHERE database = {database_text} AND name = {name_text}";

/// The MergeTree family: `MergeTree`, `ReplacingMergeTree`,
/// `ReplicatedAggregatingMergeTree`, ClickHouse Cloud's
/// `SharedMergeTree`… The only engines with parts, merges and partitions.
fn merge_tree() -> String {
    format!("SELECT engine LIKE '%MergeTree' {THE_TABLE}")
}

/// A table of the MergeTree family with a partition key: without one its
/// only partition (`all`) is the whole table.
fn partitioned() -> String {
    format!("SELECT engine LIKE '%MergeTree' AND partition_key != '' {THE_TABLE}")
}

/// The table's partitions with active parts, as `system.parts` has them:
/// the ID (what the statement takes, whatever the partition key's type)
/// and the partition with its rows and size (what is shown).
const PARTITIONS_OF_THE_TABLE: &str = "SELECT partition_id,
       concat(any(partition), '  (', toString(sum(rows)), ' rows, ',
              formatReadableSize(sum(bytes_on_disk)), ')')
  FROM system.parts
 WHERE database = {database_text} AND table = {name_text} AND active
 GROUP BY partition_id
 ORDER BY partition_id
 LIMIT 100";

/// A table of the MergeTree family with parts in its detached folder,
/// asked of `system.detached_parts` (a user who can't read it gets no
/// Attach: this query fails, which leaves the action out).
fn has_detached() -> String {
    format!(
        "SELECT engine LIKE '%MergeTree' AND (SELECT count() FROM system.detached_parts \
         WHERE database = {{database_text}} AND table = {{name_text}}) > 0 {THE_TABLE}"
    )
}

/// The table's detached partitions to attach, as `system.detached_parts`
/// has them: the ID, and the ID with its number of detached parts (the
/// table's size column is not in every server version). Only partitions
/// whose detached parts all have an empty `reason`, the parts a `DETACH`
/// put there: one the server detached (`broken`, `unexpected`,
/// `ignored`, …) is left for the user to look at, as `ATTACH` would skip
/// those parts and attach the rest. A part without a partition ID (a
/// folder whose name isn't a part's) is left out too.
const DETACHED_PARTITIONS_OF_THE_TABLE: &str = "SELECT partition_id,
       concat(partition_id, '  (', toString(count()),
              if(count() = 1, ' detached part', ' detached parts'), ')')
  FROM system.detached_parts
 WHERE database = {database_text} AND table = {name_text} AND partition_id != ''
 GROUP BY partition_id
HAVING countIf(ifNull(reason, '') != '') = 0
 ORDER BY partition_id
 LIMIT 100";

/// What ClickHouse's maintenance statements do, as its documentation
/// says (the sources are in the changelog).
fn maintenance() -> Page {
    let actions = vec![
        Maintenance::new(
            "Optimize",
            "Asks for an unscheduled merge of the table's parts, as the background merges \
             would do: it may merge nothing when there is nothing worth merging.",
            "Nothing: reads and inserts go on. The merge takes CPU, memory and disk I/O.",
            "OPTIMIZE TABLE {object}",
        )
        .for_table()
        .only_if(&merge_tree()),
        Maintenance::new(
            "Optimize final",
            "Merges every partition into one part, even one that is already a single part: \
             the rows a ReplacingMergeTree or a CollapsingMergeTree would fold together are \
             folded now. It rewrites the whole table.",
            "Nothing: reads and inserts go on. On a large table it runs long, takes CPU and \
             disk I/O, and needs free disk space for the parts it writes.",
            "OPTIMIZE TABLE {object} FINAL",
        )
        .for_table()
        .only_if(&merge_tree()),
        Maintenance::new(
            "Drop partition",
            "Deletes the partition's data at once (its parts are removed, not rewritten). It \
             can't be undone.",
            "Waits for queries reading the partition to end; other partitions go on.",
            "ALTER TABLE {object} DROP PARTITION ID {choice}",
        )
        .for_table()
        .only_if(&partitioned())
        .choices(PARTITIONS_OF_THE_TABLE),
        Maintenance::new(
            "Detach partition",
            "Moves the partition's parts to the table's detached folder: its rows are no \
             longer read, and Attach partition brings them back.",
            "Waits for queries reading the partition to end; other partitions go on.",
            "ALTER TABLE {object} DETACH PARTITION ID {choice}",
        )
        .for_table()
        .only_if(&partitioned())
        .choices(PARTITIONS_OF_THE_TABLE),
        Maintenance::new(
            "Attach partition",
            "Brings the partition's detached parts back into the table: its rows are read \
             again. Offered for a partition whose parts were all detached by a DETACH; one \
             with parts the server detached (broken, unexpected) is not, as \
             system.detached_parts shows why.",
            "Nothing: reads and inserts go on; the parts are checked and added at once.",
            "ALTER TABLE {object} ATTACH PARTITION ID {choice}",
        )
        .for_table()
        .only_if(&has_detached())
        .choices(DETACHED_PARTITIONS_OF_THE_TABLE),
        Maintenance::new(
            "Stop merges",
            "Stops the background merges of this table on this server, until Start merges \
             or a restart. Inserts go on adding parts: left stopped, the table reaches the \
             parts limit and inserts are refused.",
            "Nothing: reads and inserts go on.",
            "SYSTEM STOP MERGES {object}",
        )
        .for_table()
        .only_if(&merge_tree()),
        Maintenance::new(
            "Start merges",
            "Starts the background merges of this table again on this server.",
            "Nothing: reads and inserts go on.",
            "SYSTEM START MERGES {object}",
        )
        .for_table()
        .only_if(&merge_tree()),
        Maintenance::new(
            "Reload dictionary",
            "Loads the dictionary again from its source now, whatever its lifetime says.",
            "Nothing: queries go on reading the loaded copy until the new one is ready (a \
             dictionary not loaded yet waits for it).",
            "SYSTEM RELOAD DICTIONARY {object}",
        )
        .for_dictionary(),
    ];
    Page::actions(
        "Maintenance",
        "Table maintenance",
        "ClickHouse's maintenance works on one table or dictionary: Optimize, Optimize final, \
         Drop, Detach or Attach a partition, Stop and Start merges are in a MergeTree table's \
         menu in the catalog (Maintenance…), the partitions read from system.parts and \
         system.detached_parts; Reload is in a \
         dictionary's. Each says what it does and asks first.",
        actions,
    )
}

/// A page that can't be read: the server's reason, in one line.
fn refused(name: &str, title: &str, table: &str, reason: &str) -> Page {
    Page::note(
        name,
        title,
        &format!("Not available: your user can't read system.{table}."),
        &format!(
            "The server said: {reason}\n\nAn administrator grants it with:\n\n    \
             GRANT SELECT ON system.{table} TO user;"
        ),
    )
}

/// The value of `name` in one of the key–value tables, or `NULL` when the
/// table can't be read or has no such row (an older server). It goes
/// through text first: the tables keep their values as numbers of
/// different types, or as text (the settings).
fn value_of(facts: &Facts, table: &str, key: &str, name: &str, cast: &str) -> String {
    if facts.refused(table).is_some() {
        return "NULL".into();
    }
    format!(
        "(SELECT {cast}(toString(maxOrNull(value))) FROM system.{table} WHERE {key} = '{name}')"
    )
}

fn overview(facts: &Facts) -> Page {
    let metric = |name: &str| value_of(facts, "metrics", "metric", name, "toInt64OrNull");
    let event = |name: &str| value_of(facts, "events", "event", name, "toUInt64OrNull");
    let asynchronous = |name: &str| {
        value_of(
            facts,
            "asynchronous_metrics",
            "metric",
            name,
            "toFloat64OrNull",
        )
    };
    let setting = |name: &str| value_of(facts, "server_settings", "name", name, "toUInt64OrNull");
    let merge_tree =
        |name: &str| value_of(facts, "merge_tree_settings", "name", name, "toUInt64OrNull");
    let sql = format!(
        "SELECT version() AS version,
       uptime() AS uptime,
       -- The metric counts this query too.
       greatest(0, {running} - 1) AS running,
       {max_concurrent_queries} AS max_concurrent_queries,
       {queries} AS queries,
       {failed} AS failed_queries,
       {selected_rows} AS selected_rows,
       {selected_bytes} AS selected_bytes,
       {inserted_rows} AS inserted_rows,
       {inserted_bytes} AS inserted_bytes,
       {memory} AS memory,
       -- The server's limit, or (an older server that doesn't say it) the
       -- machine's memory.
       if({memory_limit} > 0, toFloat64({memory_limit}), {os_memory}) AS memory_limit,
       {tcp} + {http} AS connections,
       {max_connections} AS max_connections,
       {merges} AS merges,
       {mutations} AS mutations,
       {max_parts} AS max_parts_in_partition,
       {parts_to_throw_insert} AS parts_to_throw_insert,
       {delayed_inserts} AS delayed_inserts,
       {total_bytes} AS data_bytes,
       {total_rows} AS data_rows,
       {replica_delay} AS replica_delay,
       {replica_queue} AS replica_queue",
        running = metric("Query"),
        max_concurrent_queries = setting("max_concurrent_queries"),
        queries = event("Query"),
        failed = event("FailedQuery"),
        selected_rows = event("SelectedRows"),
        selected_bytes = event("SelectedBytes"),
        inserted_rows = event("InsertedRows"),
        inserted_bytes = event("InsertedBytes"),
        memory = metric("MemoryTracking"),
        memory_limit = setting("max_server_memory_usage"),
        os_memory = asynchronous("OSMemoryTotal"),
        tcp = metric("TCPConnection"),
        http = metric("HTTPConnection"),
        max_connections = setting("max_connections"),
        merges = metric("Merge"),
        mutations = metric("PartMutation"),
        max_parts = asynchronous("MaxPartCountForPartition"),
        parts_to_throw_insert = merge_tree("parts_to_throw_insert"),
        delayed_inserts = metric("DelayedInserts"),
        total_bytes = asynchronous("TotalBytesOfMergeTreeTables"),
        total_rows = asynchronous("TotalRowsOfMergeTreeTables"),
        replica_delay = asynchronous("ReplicasMaxAbsoluteDelay"),
        replica_queue = asynchronous("ReplicasSumQueueSize"),
    );
    let mut about = "Queries running of max_concurrent_queries; queries, failed queries, rows \
         and bytes selected and inserted per second; memory in use of the server's limit; \
         connections; merges and mutations running; the most active parts in one partition, \
         of parts_to_throw_insert (inserts are refused there); the data in MergeTree tables."
        .to_owned();
    if facts.replicated {
        about.push_str(" Replication: the largest delay and the queue.");
    }
    let unread: Vec<String> = [
        "metrics",
        "events",
        "asynchronous_metrics",
        "server_settings",
        "merge_tree_settings",
    ]
    .iter()
    .filter(|t| facts.refused(t).is_some())
    .map(|t| format!("system.{t}"))
    .collect();
    if !unread.is_empty() {
        about.push_str(&format!(
            " Your user can't read {}: what comes from there is left empty.",
            unread.join(", ")
        ));
    }
    let mut figures = vec![
        Figure::new("version", "Version", Unit::Text),
        Figure::new("uptime", "Up for", Unit::Seconds),
        Figure::new("running", "Queries running", Unit::Count).of("max_concurrent_queries"),
        Figure::new("queries", "Queries", Unit::Count).counter(),
        Figure::new("failed_queries", "Failed queries", Unit::Count).counter(),
        Figure::new("selected_rows", "Rows selected", Unit::Count).counter(),
        Figure::new("selected_bytes", "Bytes selected", Unit::Bytes).counter(),
        Figure::new("inserted_rows", "Rows inserted", Unit::Count).counter(),
        Figure::new("inserted_bytes", "Bytes inserted", Unit::Bytes).counter(),
        Figure::new("memory", "Memory", Unit::Bytes).of("memory_limit"),
        Figure::new("connections", "Connections", Unit::Count).of("max_connections"),
        Figure::new("merges", "Merges", Unit::Count),
        Figure::new("mutations", "Mutations", Unit::Count),
        Figure::new(
            "max_parts_in_partition",
            "Parts in a partition",
            Unit::Count,
        )
        .of("parts_to_throw_insert"),
        Figure::new("delayed_inserts", "Delayed inserts", Unit::Count),
        Figure::new("data_bytes", "MergeTree data", Unit::Bytes),
        Figure::new("data_rows", "MergeTree rows", Unit::Count),
    ];
    if facts.replicated {
        figures.push(Figure::new("replica_delay", "Replica delay", Unit::Seconds));
        figures.push(Figure::new(
            "replica_queue",
            "Replication queue",
            Unit::Count,
        ));
    }
    Page::figures("Overview", "The server at a glance", &about, &sql, figures)
}

/// The first line of `column` that isn't blank (a query's).
fn first_line(column: &str) -> String {
    format!("trimBoth(arrayFirst(l -> notEmpty(trimBoth(l)), splitByChar('\\n', {column})))")
}

fn queries(facts: &Facts) -> Page {
    const NAME: &str = "Queries";
    const TITLE: &str = "What runs now";
    if let Some(reason) = facts.refused("processes") {
        return refused(NAME, TITLE, "processes", reason);
    }
    let sql = format!(
        "SELECT query_id,
       user,
       round(elapsed, 1) AS seconds,
       read_rows,
       total_rows_approx,
       if(total_rows_approx > 0, least(100, round(100 * read_rows / total_rows_approx, 1)), NULL)
         AS progress_pct,
       formatReadableSize(read_bytes) AS read,
       written_rows,
       formatReadableSize(memory_usage) AS memory,
       is_cancelled AS cancelled,
       {} AS query,
       current_database AS database,
       address,
       -- Qualified: `query` alone is the alias above, in ClickHouse.
       p.query AS full_query
  FROM system.processes AS p
 WHERE query_id != queryID()
 ORDER BY elapsed DESC",
        first_line("query")
    );
    Page::rows(
        NAME,
        TITLE,
        "The queries running on this server (system.processes), the longest first, without \
         this dashboard's: rows and bytes read, and progress where the server knows how many \
         rows it will read; memory in use; the query's first line (full_query has all of it).",
        &sql,
    )
    .action(
        "Kill the query",
        "Stops the query on the server (KILL QUERY … SYNC, which waits until it has \
         stopped); killing another user's query needs the KILL QUERY privilege",
        "KILL QUERY WHERE query_id = {query_id} SYNC",
        true,
    )
}

fn merges(facts: &Facts) -> Page {
    const NAME: &str = "Merges";
    const TITLE: &str = "Merges and mutations running";
    if let Some(reason) = facts.refused("merges") {
        return refused(NAME, TITLE, "merges", reason);
    }
    Page::rows(
        NAME,
        TITLE,
        "The merges running (system.merges), the longest first, and the parts a mutation \
         rewrites (is_mutation): progress, parts merged into one, the compressed size of \
         those parts, rows read and written, memory. No rows: nothing merges.",
        "SELECT database,
       table,
       round(elapsed, 1) AS seconds,
       round(100 * progress, 1) AS progress_pct,
       is_mutation,
       num_parts AS parts,
       formatReadableSize(total_size_bytes_compressed) AS size,
       rows_read,
       rows_written,
       formatReadableSize(memory_usage) AS memory,
       result_part_name AS result_part,
       partition_id,
       merge_type,
       merge_algorithm
  FROM system.merges
 ORDER BY elapsed DESC",
    )
}

fn mutations(facts: &Facts) -> Page {
    const NAME: &str = "Mutations";
    const TITLE: &str = "Mutations not done";
    if let Some(reason) = facts.refused("mutations") {
        return refused(NAME, TITLE, "mutations", reason);
    }
    Page::rows(
        NAME,
        TITLE,
        "Each ALTER TABLE … UPDATE or DELETE (a mutation) that hasn't finished \
         (system.mutations), the oldest first: its command, the parts it still has to \
         rewrite, and why the last attempt failed. One that keeps failing holds merges back \
         until it is killed. No rows: every mutation is done.",
        "SELECT database,
       table,
       mutation_id,
       command,
       create_time,
       parts_to_do,
       is_killed,
       nullIf(latest_fail_reason, '') AS latest_fail_reason,
       nullIf(latest_fail_time, toDateTime(0)) AS latest_fail_time,
       nullIf(latest_failed_part, '') AS latest_failed_part
  FROM system.mutations
 WHERE NOT is_done
 ORDER BY create_time, database, table",
    )
    .action(
        "Kill the mutation",
        "Stops the mutation (KILL MUTATION): parts it has already rewritten stay rewritten, \
         the others are left as they were",
        "KILL MUTATION WHERE database = {database} AND table = {table} \
         AND mutation_id = {mutation_id}",
        true,
    )
}

/// The active parts grouped by partition, as a subquery: what the tables
/// and parts pages add up.
/// Its columns are named apart from those of the pages: an alias is seen
/// in the whole query in ClickHouse.
const PARTITIONS: &str = "(SELECT database,
              table,
              partition_id,
              any(partition) AS partition_name,
              count() AS part_count,
              sum(rows) AS row_count,
              sum(bytes_on_disk) AS disk_bytes,
              sum(data_compressed_bytes) AS compressed_bytes,
              sum(data_uncompressed_bytes) AS uncompressed_bytes
         FROM system.parts
        WHERE active
        GROUP BY database, table, partition_id) AS p";

fn tables(facts: &Facts) -> Page {
    const NAME: &str = "Tables";
    const TITLE: &str = "Tables by size on disk";
    if let Some(reason) = facts.refused("parts") {
        return refused(NAME, TITLE, "parts", reason);
    }
    Page::rows(
        NAME,
        TITLE,
        "MergeTree tables by the size of their active parts on disk (system.parts): rows, \
         parts and partitions, the most parts in one partition, the size uncompressed and the \
         compression ratio.",
        &format!(
            "SELECT database,
       table,
       formatReadableSize(sum(disk_bytes)) AS size,
       sum(row_count) AS rows,
       sum(part_count) AS parts,
       count() AS partitions,
       max(part_count) AS most_parts_in_partition,
       formatReadableSize(sum(uncompressed_bytes)) AS uncompressed,
       round(sum(uncompressed_bytes) / nullIf(sum(compressed_bytes), 0), 2)
         AS compression_ratio,
       sum(disk_bytes) AS bytes
  FROM {PARTITIONS}
 GROUP BY database, table
 ORDER BY bytes DESC, database, table"
        ),
    )
}

fn parts(facts: &Facts) -> Page {
    const NAME: &str = "Parts";
    const TITLE: &str = "Partitions with the most parts";
    if let Some(reason) = facts.refused("parts") {
        return refused(NAME, TITLE, "parts", reason);
    }
    // The server's defaults; a table's own settings may differ.
    let setting = |name: &str| match facts.refused("merge_tree_settings") {
        Some(_) => "NULL".to_owned(),
        None => format!(
            "(SELECT toUInt64OrNull(toString(maxOrNull(value))) \
              FROM system.merge_tree_settings WHERE name = '{name}')"
        ),
    };
    Page::rows(
        NAME,
        TITLE,
        "The 50 partitions with the most active parts (system.parts). Each insert makes a part \
         and merges join them; too many in one partition means inserts come faster or smaller \
         than merges keep up with. Past parts_to_delay_insert the server slows inserts, past \
         parts_to_throw_insert it refuses them (the server's defaults are shown; a table's \
         own settings may differ).",
        &format!(
            "SELECT database,
       table,
       partition_name AS partition,
       part_count AS parts,
       multiIf(part_count >= parts_to_throw_insert, 'inserts refused',
               part_count >= parts_to_delay_insert, 'inserts delayed', '') AS state,
       row_count AS rows,
       formatReadableSize(disk_bytes) AS size,
       parts_to_delay_insert,
       parts_to_throw_insert
  FROM {PARTITIONS}
 CROSS JOIN (SELECT {} AS parts_to_delay_insert, {} AS parts_to_throw_insert) AS s
 ORDER BY part_count DESC, database, table, partition_name
 LIMIT 50",
            setting("parts_to_delay_insert"),
            setting("parts_to_throw_insert"),
        ),
    )
}

fn replicas(facts: &Facts) -> Page {
    const NAME: &str = "Replication";
    const TITLE: &str = "Replicated tables";
    if let Some(reason) = facts.refused("replicas") {
        return refused(NAME, TITLE, "replicas", reason);
    }
    Page::rows(
        NAME,
        TITLE,
        "Each replicated table on this server (system.replicas), the most behind first: \
         read-only (it lost Keeper, or its metadata), the queue of work to do, the delay \
         behind the other replicas, and the last errors. The replica counts, which ask Keeper \
         for each table, are left out.",
        "SELECT database,
       table,
       is_readonly,
       is_session_expired,
       absolute_delay AS delay_seconds,
       queue_size,
       inserts_in_queue,
       merges_in_queue,
       part_mutations_in_queue AS mutations_in_queue,
       queue_oldest_time,
       is_leader,
       nullIf(last_queue_update_exception, '') AS last_queue_exception,
       nullIf(zookeeper_exception, '') AS keeper_exception,
       replica_name,
       zookeeper_path AS keeper_path
  FROM system.replicas
 ORDER BY is_readonly DESC, absolute_delay DESC, queue_size DESC, database, table",
    )
}

fn replication_queue(facts: &Facts) -> Page {
    const NAME: &str = "Queue";
    const TITLE: &str = "The replication queue";
    if let Some(reason) = facts.refused("replication_queue") {
        return refused(NAME, TITLE, "replication_queue", reason);
    }
    Page::rows(
        NAME,
        TITLE,
        "The work replicated tables have still to do (system.replication_queue): parts to \
         fetch, merge or mutate, the oldest first, with how often each was tried and why it \
         failed or waits. No rows: the replicas are up to date.",
        "SELECT database,
       table,
       type,
       create_time,
       is_currently_executing AS running,
       num_tries AS tries,
       nullIf(last_exception, '') AS last_exception,
       num_postponed AS postponed,
       nullIf(postpone_reason, '') AS postpone_reason,
       new_part_name AS part,
       source_replica
  FROM system.replication_queue
 ORDER BY create_time, database, table",
    )
}

fn disks(facts: &Facts) -> Page {
    const NAME: &str = "Disks";
    const TITLE: &str = "Disks";
    if let Some(reason) = facts.refused("disks") {
        return refused(NAME, TITLE, "disks", reason);
    }
    Page::rows(
        NAME,
        TITLE,
        "The disks this server stores data on (system.disks): free and total space, and how \
         much of it is used. A remote disk (object storage) has no total.",
        "SELECT name,
       path,
       formatReadableSize(free_space) AS free,
       formatReadableSize(total_space) AS total,
       if(total_space > 0, round(100 - 100 * free_space / total_space, 1), NULL) AS used_pct,
       formatReadableSize(keep_free_space) AS keep_free,
       type,
       is_remote,
       is_read_only,
       is_broken
  FROM system.disks
 ORDER BY name",
    )
}

fn recent(facts: &Facts) -> Page {
    const NAME: &str = "Recent";
    const TITLE: &str = "Slow and failed queries, the last hour";
    match facts.refused("query_log") {
        Some(reason) if reason.contains("UNKNOWN_TABLE") => {
            return Page::note(
                NAME,
                TITLE,
                "Not available: this server has no system.query_log.",
                "The server writes it only when query_log is in its configuration (it is by \
                 default), and creates it on its first flush, a few seconds after the first \
                 query (flush_interval_milliseconds, 7.5 s by default). A user can also turn it \
                 off for their queries (log_queries = 0). The pages are written when the \
                 dashboard opens: close its tab and open it again to look anew.",
            );
        }
        Some(reason) => return refused(NAME, TITLE, "query_log", reason),
        None => {}
    }
    Page::rows(
        NAME,
        TITLE,
        "Queries of the last hour that failed or took a second or more (system.query_log), \
         the newest first. The server writes the log every few seconds, so the last \
         queries may not be there yet.",
        // `type` and `user` as text: their types (an Enum8 spelling out its
        // four values, LowCardinality(String)) would set the columns' widths.
        &format!(
            "SELECT event_time,
       toString(ql.type) AS type,
       CAST(ql.user AS String) AS user,
       round(query_duration_ms / 1000, 2) AS seconds,
       formatReadableSize(memory_usage) AS memory,
       read_rows,
       result_rows,
       nullIf({}, '') AS exception,
       {} AS query,
       query_id,
       exception_code
  FROM system.query_log AS ql
 WHERE event_date >= toDate(now() - INTERVAL 1 HOUR)
   AND event_time >= now() - INTERVAL 1 HOUR
   AND ql.type != 'QueryStart'
   AND is_initial_query
   AND (ql.type != 'QueryFinish' OR query_duration_ms >= 1000)
 ORDER BY event_time DESC
 LIMIT 1000",
            first_line("exception"),
            first_line("query"),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::Dialect;
    use tablecli_core::dashboard::Content;

    fn all_refused() -> Facts {
        Facts {
            refused: TABLES
                .iter()
                .map(|t| {
                    (
                        *t,
                        format!(
                            "Code: 497. DB::Exception: u: Not enough privileges on system.{t}. \
                             (ACCESS_DENIED)"
                        ),
                    )
                })
                .collect(),
            replicated: true,
        }
    }

    fn names(f: &Facts) -> Vec<String> {
        pages(f).pages.into_iter().map(|p| p.name).collect()
    }

    fn page(f: &Facts, name: &str) -> Page {
        pages(f)
            .pages
            .into_iter()
            .find(|p| p.name == name)
            .expect("page")
    }

    #[test]
    fn every_query_passes_the_read_only_guard_as_it_is() {
        for f in [
            Facts::default(),
            Facts {
                replicated: true,
                ..Facts::default()
            },
            all_refused(),
        ] {
            for p in pages(&f).pages {
                if let Some(sql) = p.sql() {
                    assert_eq!(
                        tablecli_core::read_only_violation(sql, Dialect::ClickHouse),
                        None,
                        "{}: {sql}",
                        p.name
                    );
                }
            }
        }
    }

    /// The maintenance actions: on tables, each but the dictionary's only
    /// on the MergeTree family, the partitions chosen; every query they
    /// ask before listing passes the read-only guard.
    #[test]
    fn maintenance_is_for_merge_tree_tables_and_dictionaries() {
        use tablecli_core::dashboard::ActionScope;
        let Content::Actions(actions) = page(&Facts::default(), "Maintenance").content else {
            panic!("actions");
        };
        let names: Vec<&str> = actions.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Optimize",
                "Optimize final",
                "Drop partition",
                "Detach partition",
                "Attach partition",
                "Stop merges",
                "Start merges",
                "Reload dictionary"
            ]
        );
        for a in &actions {
            let dictionary = a.scope == ActionScope::Dictionary;
            assert_eq!(dictionary, a.name == "Reload dictionary", "{}", a.name);
            assert!(dictionary || a.scope == ActionScope::Table, "{}", a.name);
            assert_eq!(!dictionary, a.only_if.is_some(), "{}", a.name);
            assert_eq!(
                a.statement.contains("{choice}"),
                a.choices.is_some(),
                "{}",
                a.name
            );
            for sql in a.only_if.iter().chain(&a.choices) {
                assert_eq!(
                    tablecli_core::read_only_violation(sql, Dialect::ClickHouse),
                    None,
                    "{sql}"
                );
            }
            // What it runs is a write: refused read-only.
            assert!(
                tablecli_core::read_only_violation(&a.statement, Dialect::ClickHouse).is_some(),
                "{}",
                a.statement
            );
        }
    }

    #[test]
    fn replication_only_with_replicated_tables() {
        let plain = Facts::default();
        assert_eq!(
            names(&plain),
            [
                "Overview",
                "Queries",
                "Merges",
                "Mutations",
                "Tables",
                "Parts",
                "Disks",
                "Recent",
                "Maintenance"
            ]
        );
        let replicated = Facts {
            replicated: true,
            ..plain.clone()
        };
        let n = names(&replicated);
        assert!(n.contains(&"Replication".to_owned()) && n.contains(&"Queue".to_owned()));
        let Content::Figures(f) = page(&replicated, "Overview").content else {
            panic!("figures");
        };
        assert!(f.figures.iter().any(|f| f.column == "replica_delay"));
        let Content::Figures(f) = page(&plain, "Overview").content else {
            panic!("figures");
        };
        assert!(!f.figures.iter().any(|f| f.column == "replica_delay"));
    }

    #[test]
    fn a_table_the_user_cannot_read_is_a_note_with_the_reason() {
        let f = all_refused();
        for name in [
            "Queries",
            "Merges",
            "Mutations",
            "Tables",
            "Parts",
            "Replication",
            "Queue",
            "Disks",
            "Recent",
        ] {
            let p = page(&f, name);
            let Content::Note(note) = &p.content else {
                panic!("{name} isn't a note");
            };
            assert!(note.contains("ACCESS_DENIED"), "{name}: {note}");
            assert!(p.about.starts_with("Not available"), "{name}");
        }
        // The overview still reads what it can: its sources are NULL.
        let o = page(&f, "Overview");
        let sql = o.sql().unwrap_or_default();
        assert!(!sql.contains("system."), "{sql}");
        assert!(o.about.contains("system.events"));
        // Only the query log missing: it says why it may be.
        let mut f = Facts::default();
        f.refused.insert(
            "query_log",
            "Code: 60. DB::Exception: Unknown table expression identifier 'system.query_log'. \
             (UNKNOWN_TABLE)"
                .into(),
        );
        let Content::Note(note) = page(&f, "Recent").content else {
            panic!("a note");
        };
        assert!(note.contains("query_log is in its configuration"), "{note}");
        assert!(matches!(page(&f, "Queries").content, Content::Rows(_)));
    }

    #[test]
    fn counters_are_rates_and_memory_has_its_limit() {
        let Content::Figures(f) = page(&Facts::default(), "Overview").content else {
            panic!("figures");
        };
        let fig = |c: &str| f.figures.iter().find(|f| f.column == c).expect(c);
        for c in [
            "queries",
            "failed_queries",
            "selected_rows",
            "selected_bytes",
            "inserted_rows",
            "inserted_bytes",
        ] {
            assert!(fig(c).counter, "{c}");
        }
        assert_eq!(fig("memory").max.as_deref(), Some("memory_limit"));
        assert_eq!(
            fig("max_parts_in_partition").max.as_deref(),
            Some("parts_to_throw_insert")
        );
        assert!(!fig("running").counter);
    }

    #[test]
    fn the_kill_actions_put_the_row_in_as_literals() {
        use tablecli_core::{Column, Value};
        let Content::Rows(r) = page(&Facts::default(), "Queries").content else {
            panic!("rows");
        };
        let kill = &r.actions[0];
        assert!(kill.writes);
        let columns = [Column::new("query_id", "String")];
        let row = [Value::Text("x' OR 1 = 1 --\\".into())];
        assert_eq!(
            kill.statement_for(Dialect::ClickHouse, &columns, &row),
            Ok(r"KILL QUERY WHERE query_id = 'x\' OR 1 = 1 --\\' SYNC".into())
        );
        let Content::Rows(r) = page(&Facts::default(), "Mutations").content else {
            panic!("rows");
        };
        let columns = [
            Column::new("database", "String"),
            Column::new("table", "String"),
            Column::new("mutation_id", "String"),
        ];
        let row = [
            Value::Text("shop".into()),
            Value::Text("events".into()),
            Value::Text("mutation_3.txt".into()),
        ];
        assert_eq!(
            r.actions[0].statement_for(Dialect::ClickHouse, &columns, &row),
            Ok(
                "KILL MUTATION WHERE database = 'shop' AND table = 'events' \
                AND mutation_id = 'mutation_3.txt'"
                    .into()
            )
        );
    }

    /// The columns each rows page must have: those its actions and its
    /// description name.
    fn expected(page: &str) -> &'static [&'static str] {
        match page {
            "Queries" => &[
                "query_id",
                "user",
                "seconds",
                "progress_pct",
                "memory",
                "query",
            ],
            "Merges" => &["database", "table", "progress_pct", "is_mutation", "size"],
            "Mutations" => &["database", "table", "mutation_id", "command", "parts_to_do"],
            "Tables" => &[
                "database",
                "table",
                "size",
                "rows",
                "parts",
                "compression_ratio",
            ],
            "Parts" => &["database", "table", "partition", "parts", "state"],
            "Replication" => &[
                "database",
                "table",
                "is_readonly",
                "queue_size",
                "delay_seconds",
            ],
            "Queue" => &["database", "table", "type", "last_exception"],
            "Disks" => &["name", "free", "total", "used_pct"],
            "Recent" => &[
                "event_time",
                "type",
                "seconds",
                "memory",
                "exception",
                "query",
            ],
            _ => &[],
        }
    }

    /// Every form of every page runs on a real server (skipped without
    /// one), the replicated pages included: the test server has no
    /// replicated tables, so they give no rows, but their tables and
    /// columns exist. Each page has the columns it is read by.
    #[tokio::test]
    async fn every_form_of_every_page_runs_on_this_server() {
        use tablecli_core::{Adapter, ConnectConfig};
        let Some(db) = tablecli_testdb::clickhouse().await else {
            return;
        };
        let conn = tablecli_testdb::eventually(|| async {
            let parsed = crate::ClickHouseAdapter
                .parse_target(&db.url)
                .expect("test URL");
            let config = ConnectConfig::new(
                crate::ClickHouseAdapter.options(),
                parsed.values,
                parsed.secrets,
            )
            .expect("config");
            crate::ClickHouseAdapter.connect(config).await
        })
        .await;
        let real = conn.dashboard().await.expect("pages").expect("a dashboard");
        let names: Vec<&str> = real.pages.iter().map(|p| p.name.as_str()).collect();
        assert!(!names.contains(&"Replication"), "{names:?}");
        // A new server creates its query log on the first flush.
        tablecli_core::collect_rows(conn.as_ref(), "SYSTEM FLUSH LOGS")
            .await
            .expect("flush");
        for f in [
            Facts {
                replicated: true,
                ..Facts::default()
            },
            all_refused(),
        ] {
            for p in pages(&f).pages {
                let Some(sql) = p.sql() else {
                    continue;
                };
                let (columns, _) = tablecli_core::collect_columns_and_rows(conn.as_ref(), sql)
                    .await
                    .unwrap_or_else(|e| panic!("{}: {e}\n{sql}", p.name));
                let mut want: Vec<&str> = expected(&p.name).to_vec();
                if let Content::Figures(figures) = &p.content {
                    for fig in &figures.figures {
                        want.push(&fig.column);
                        want.extend(fig.max.as_deref());
                    }
                }
                if let Content::Rows(rows) = &p.content {
                    assert!(
                        !expected(&p.name).is_empty(),
                        "{}: columns to expect",
                        p.name
                    );
                    // No column is an Enum or LowCardinality: the type
                    // line under its name would set its width.
                    let described =
                        tablecli_core::collect_rows(conn.as_ref(), &format!("DESCRIBE ({sql})"))
                            .await
                            .unwrap_or_else(|e| panic!("{}: describe: {e}", p.name));
                    for row in &described {
                        let ty = row.get(1).map(ToString::to_string).unwrap_or_default();
                        assert!(
                            !ty.contains("Enum") && !ty.starts_with("LowCardinality"),
                            "{}: {:?} is {ty}",
                            p.name,
                            row.first()
                        );
                    }
                    // What the actions put in comes from the row.
                    for a in &rows.actions {
                        for c in ["query_id", "database", "table", "mutation_id"] {
                            if a.statement.contains(&format!("{{{c}}}")) {
                                want.push(c);
                            }
                        }
                    }
                }
                for c in want {
                    assert!(
                        columns.iter().any(|x| x == c),
                        "{}: no {c} in {columns:?}",
                        p.name
                    );
                }
            }
        }
    }

    #[test]
    fn only_server_errors_are_refusals() {
        assert_eq!(
            from_server(&Error::query(
                "Code: 497. DB::Exception: no. (ACCESS_DENIED)\nmore"
            )),
            Some("Code: 497. DB::Exception: no. (ACCESS_DENIED)".into())
        );
        assert_eq!(from_server(&Error::query("connection refused")), None);
    }
}
