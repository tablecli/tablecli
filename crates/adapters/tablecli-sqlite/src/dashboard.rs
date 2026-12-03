//! The SQLite dashboard (milestone 28.7): no server, so it is about the
//! file of the `main` database (an attached one has its own Database
//! info in the catalog): what the catalog's Database info shows, its
//! tables by size, and maintenance.
//!
//! Every query is a `SELECT` over table-valued pragma functions and the
//! `dbstat` table, so it passes the read-only guard as it is (a `PRAGMA`
//! statement with an argument would not). Most of those functions take
//! no schema (`pragma_user_version('main')` is refused) and read `main`.
//! `dbstat` exists only in a SQLite built with
//! `SQLITE_ENABLE_DBSTAT_VTAB`, as the bundled one is; without it the
//! Tables page is a note.

use tablecli_core::Dialect;
use tablecli_core::dashboard::{Dashboard, Figure, Maintenance, Page, Unit};

/// The database the dashboard is about.
const SCHEMA: &str = "main";

/// The pages; `dbstat`: whether this SQLite has the `dbstat` table;
/// `file`: the main database's file (empty in memory).
pub(crate) fn pages(dbstat: bool, file: &str) -> Dashboard {
    Dashboard {
        pages: vec![overview(), tables(dbstat), maintenance(file)],
    }
}

fn overview() -> Page {
    let sql = format!(
        "SELECT coalesce(nullif((SELECT file FROM pragma_database_list WHERE name = '{SCHEMA}'), ''),
                '(in memory)') AS file,
       c.page_count * s.page_size AS size,
       c.page_count AS pages,
       f.freelist_count AS free_pages,
       f.freelist_count * s.page_size AS free_bytes,
       s.page_size AS page_size,
       j.journal_mode AS journal_mode,
       e.encoding AS encoding,
       u.user_version AS user_version,
       sqlite_version() AS sqlite_version
  FROM pragma_page_count() c,
       pragma_page_size() s,
       pragma_freelist_count() f,
       pragma_journal_mode() j,
       pragma_encoding() e,
       pragma_user_version() u"
    );
    Page::figures(
        "Overview",
        "The database file",
        "The main database: its file, its size in pages, the free pages Vacuum would give \
         back, and how it journals.",
        &sql,
        vec![
            Figure::new("file", "File", Unit::Text),
            Figure::new("size", "Size", Unit::Bytes),
            Figure::new("pages", "Pages", Unit::Count),
            Figure::new("free_pages", "Free pages", Unit::Count).of("pages"),
            Figure::new("free_bytes", "Free", Unit::Bytes),
            Figure::new("page_size", "Page size", Unit::Bytes),
            Figure::new("journal_mode", "Journal mode", Unit::Text),
            Figure::new("encoding", "Encoding", Unit::Text),
            Figure::new("user_version", "user_version", Unit::Count),
            Figure::new("sqlite_version", "SQLite", Unit::Text),
        ],
    )
}

fn tables(dbstat: bool) -> Page {
    const NAME: &str = "Tables";
    const TITLE: &str = "Tables by size";
    if !dbstat {
        return Page::note(
            NAME,
            TITLE,
            "This SQLite can't measure tables.",
            "Sizes are read from the dbstat table, which SQLite has only when built with \
             SQLITE_ENABLE_DBSTAT_VTAB, and this one wasn't. The database's size is on the \
             Overview.",
        );
    }
    let sql = format!(
        "SELECT m.tbl_name AS \"table\",
       sum(d.pgsize) AS bytes,
       sum(CASE WHEN m.type = 'table' THEN d.pgsize ELSE 0 END) AS table_bytes,
       sum(CASE WHEN m.type = 'index' THEN d.pgsize ELSE 0 END) AS index_bytes,
       sum(m.type = 'index') AS indexes,
       round(sum(d.pgsize) * 100.0 / (SELECT c.page_count * s.page_size
                                        FROM pragma_page_count() c,
                                             pragma_page_size() s), 1) AS percent_of_file
  FROM dbstat('{SCHEMA}', 1) d
  JOIN {schema}.sqlite_master m ON m.name = d.name
 GROUP BY m.tbl_name
 ORDER BY bytes DESC, m.tbl_name",
        schema = Dialect::Sqlite.quote_ident(SCHEMA)
    );
    Page::rows(
        NAME,
        TITLE,
        "Each table of the main database with its indexes, by the pages they take \
         (dbstat), the largest first.",
        &sql,
    )
}

fn action(name: &str, about: &str, locks: &str, statement: String) -> Maintenance {
    Maintenance::new(name, about, locks, &statement)
}

/// Maintenance of the main database, said as SQLite's documentation says
/// it (the pages are named in the changelog).
fn maintenance(file: &str) -> Page {
    let q = Dialect::Sqlite.quote_ident(SCHEMA);
    let reads = "It only reads: in WAL mode other connections go on writing; with a \
                 rollback journal a write may have to wait for it to end before it commits.";
    let on = if file.is_empty() {
        "On the main database, in memory".to_owned()
    } else {
        format!("On the main database ({file})")
    };
    Page::actions(
        "Maintenance",
        "Maintenance of the file",
        &format!(
            "{on}: each action shows its statement and asks first, then runs in a tab on \
             this connection. A table's own Analyze is in its menu in the catalog \
             (Maintenance…)."
        ),
        vec![
            action(
                "Integrity check",
                "Checks the whole file: pages, records, index entries against their tables, \
                 and UNIQUE, CHECK and NOT NULL constraints (not foreign keys). It answers \
                 ok, or up to 100 errors.",
                reads,
                format!("PRAGMA {q}.integrity_check"),
            ),
            action(
                "Foreign key check",
                "Lists each row whose foreign key refers to no row: its table, its rowid, and \
                 the table it refers to. No rows: none. It checks also while foreign keys \
                 aren't enforced.",
                reads,
                format!("PRAGMA {q}.foreign_key_check"),
            ),
            action(
                "Analyze",
                "Gathers statistics on every table and index for the query planner (in \
                 sqlite_stat1), reading each index in full.",
                "Writes the statistics, so other connections' writes wait until it ends; \
                 in WAL mode they go on reading.",
                format!("ANALYZE {q}"),
            ),
            action(
                "Optimize",
                "Runs ANALYZE on the tables that may benefit, with a limit on how much it \
                 reads; usually it has nothing to do and is very fast.",
                "When it runs ANALYZE, other connections' writes wait until it ends.",
                format!("PRAGMA {q}.optimize"),
            ),
            action(
                "WAL checkpoint",
                "Copies the write-ahead log back into the database file and truncates the \
                 log to zero bytes. Does nothing outside WAL mode.",
                "Other connections' writes wait while it runs; reads go on.",
                format!("PRAGMA {q}.wal_checkpoint(TRUNCATE)"),
            )
            // SQLite refuses it ("database table is locked") in a
            // transaction that has written.
            .outside_transaction(),
            action(
                "Vacuum",
                "Rebuilds the file into the least space, giving the free pages back to the \
                 system. Needs up to twice the file's size free on disk, and may renumber \
                 the rowids of tables without an INTEGER PRIMARY KEY.",
                "A write: other connections' writes wait until it ends, and it fails if one \
                 holds a lock that prevents writing, or if a transaction is open on this \
                 connection.",
                format!("VACUUM {q}"),
            )
            // "cannot VACUUM from within a transaction".
            .outside_transaction(),
            action(
                "Analyze",
                "Gathers statistics on the table and its indexes for the query planner (in \
                 sqlite_stat1), reading each index in full.",
                "Writes the statistics, so other connections' writes wait until it ends; \
                 in WAL mode they go on reading.",
                "ANALYZE {object}".to_owned(),
            )
            .for_table(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::dashboard::Content;

    #[test]
    fn every_query_passes_the_read_only_guard_as_it_is() {
        for dbstat in [true, false] {
            for p in pages(dbstat, "").pages {
                if let Some(sql) = p.sql() {
                    assert_eq!(
                        tablecli_core::read_only_violation(sql, Dialect::Sqlite),
                        None,
                        "{}",
                        p.name
                    );
                }
            }
        }
    }

    #[test]
    fn without_dbstat_tables_is_a_note() {
        let d = pages(false, "");
        assert!(
            matches!(&d.pages[1].content, Content::Note(n) if n.contains("SQLITE_ENABLE_DBSTAT_VTAB"))
        );
        assert!(pages(true, "").pages[1].sql().is_some());
    }
}
