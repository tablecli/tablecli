//! Catalog and DDL via `information_schema` and `SHOW CREATE`.
//!
//! Tree: databases → tables / views (+ "Routines" folder) → columns (+
//! "Indexes" folder). Names are bound as parameters in `information_schema`
//! queries and backtick-quoted in `SHOW CREATE`.

use mysql_async::Conn;
use mysql_async::prelude::Queryable;
use tablecli_core::{CatalogEntry, Dialect, ObjectKind, ObjectPath, Result};

use crate::query_error;

const ROUTINES: &str = "Routines";
const INDEXES: &str = "Indexes";
const SYSTEM_DATABASES: &[&str] = &["information_schema", "mysql", "performance_schema", "sys"];

type Row4 = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn rows(conn: &mut Conn, sql: &str, params: Vec<String>) -> Result<Vec<Row4>> {
    // Every query below selects four text columns (padding with NULL,
    // casting numbers to CHAR) so one row type serves them all.
    conn.exec(sql, params).await.map_err(query_error)
}

fn s(v: Option<String>) -> String {
    v.unwrap_or_default()
}

pub(crate) async fn children(conn: &mut Conn, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
    use ObjectKind::{Database, Folder};
    match parent.segments() {
        [] => databases(conn).await,
        [d] if d.kind == Database => relations(conn, &d.name).await,
        [d, f] if d.kind == Database && f.kind == Folder && f.name == ROUTINES => {
            routines(conn, &d.name).await
        }
        [d, r] if d.kind == Database && r.kind.is_relation() => {
            columns(conn, &d.name, &r.name, r.kind).await
        }
        [d, r, f] if d.kind == Database && f.kind == Folder && f.name == INDEXES => {
            indexes(conn, &d.name, &r.name).await
        }
        _ => Ok(Vec::new()),
    }
}

async fn databases(conn: &mut Conn) -> Result<Vec<CatalogEntry>> {
    let list = rows(
        conn,
        "SELECT SCHEMA_NAME, NULL, NULL, NULL FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME",
        vec![],
    )
    .await?;
    let (system, user): (Vec<_>, Vec<_>) = list
        .into_iter()
        .map(|r| s(r.0))
        .partition(|n| SYSTEM_DATABASES.contains(&n.to_ascii_lowercase().as_str()));
    Ok(user
        .into_iter()
        .map(|n| CatalogEntry::branch(ObjectKind::Database, n))
        .chain(
            system
                .into_iter()
                .map(|n| CatalogEntry::branch(ObjectKind::Database, n).with_detail("system")),
        )
        .collect())
}

async fn relations(conn: &mut Conn, db: &str) -> Result<Vec<CatalogEntry>> {
    let list = rows(
        conn,
        "SELECT TABLE_NAME, TABLE_TYPE, NULL, NULL FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? ORDER BY TABLE_TYPE = 'VIEW', TABLE_NAME",
        vec![db.to_owned()],
    )
    .await?;
    let mut out: Vec<CatalogEntry> = list
        .into_iter()
        .map(|r| {
            let kind = if s(r.1).contains("VIEW") {
                ObjectKind::View
            } else {
                ObjectKind::Table
            };
            CatalogEntry::branch(kind, s(r.0))
        })
        .collect();
    let routines = rows(
        conn,
        "SELECT CAST(COUNT(*) AS CHAR), NULL, NULL, NULL FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ?",
        vec![db.to_owned()],
    )
    .await?;
    if routines.first().is_some_and(|r| s(r.0.clone()) != "0") {
        out.push(CatalogEntry::branch(ObjectKind::Folder, ROUTINES));
    }
    Ok(out)
}

async fn columns(
    conn: &mut Conn,
    db: &str,
    table: &str,
    kind: ObjectKind,
) -> Result<Vec<CatalogEntry>> {
    let list = rows(
        conn,
        "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY FROM information_schema.COLUMNS \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
        vec![db.to_owned(), table.to_owned()],
    )
    .await?;
    let mut out: Vec<CatalogEntry> = list
        .into_iter()
        .map(|r| {
            let mut detail = s(r.1);
            if s(r.3) == "PRI" {
                detail.push_str(" pk");
            }
            if s(r.2) == "NO" {
                detail.push_str(" not null");
            }
            CatalogEntry::leaf(ObjectKind::Column, s(r.0)).with_detail(detail)
        })
        .collect();
    if kind == ObjectKind::Table {
        let has = rows(
            conn,
            "SELECT CAST(COUNT(*) AS CHAR), NULL, NULL, NULL FROM information_schema.STATISTICS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
            vec![db.to_owned(), table.to_owned()],
        )
        .await?;
        if has.first().is_some_and(|r| s(r.0.clone()) != "0") {
            out.push(CatalogEntry::branch(ObjectKind::Folder, INDEXES));
        }
    }
    Ok(out)
}

async fn indexes(conn: &mut Conn, db: &str, table: &str) -> Result<Vec<CatalogEntry>> {
    let list = rows(
        conn,
        "SELECT INDEX_NAME, CAST(MIN(NON_UNIQUE) AS CHAR), NULL, NULL FROM information_schema.STATISTICS \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? GROUP BY INDEX_NAME ORDER BY INDEX_NAME",
        vec![db.to_owned(), table.to_owned()],
    )
    .await?;
    Ok(list
        .into_iter()
        .map(|r| {
            let name = s(r.0);
            let detail = if name == "PRIMARY" {
                "primary"
            } else if s(r.1) == "0" {
                "unique"
            } else {
                ""
            };
            CatalogEntry::leaf(ObjectKind::Index, name).with_detail(detail)
        })
        .collect())
}

async fn routines(conn: &mut Conn, db: &str) -> Result<Vec<CatalogEntry>> {
    let list = rows(
        conn,
        "SELECT ROUTINE_NAME, ROUTINE_TYPE, DTD_IDENTIFIER, NULL FROM information_schema.ROUTINES \
         WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME",
        vec![db.to_owned()],
    )
    .await?;
    Ok(list
        .into_iter()
        .map(|r| {
            let kind = if s(r.1) == "PROCEDURE" {
                ObjectKind::Procedure
            } else {
                ObjectKind::Function
            };
            CatalogEntry::leaf(kind, s(r.0)).with_detail(s(r.2).to_lowercase())
        })
        .collect())
}

pub(crate) async fn ddl(conn: &mut Conn, path: &ObjectPath) -> Result<Option<String>> {
    let Some(db) = path.find(ObjectKind::Database) else {
        return Ok(None);
    };
    let q = |n: &str| Dialect::MySql.quote_ident(n);
    let Some(last) = path.last() else {
        return Ok(None);
    };
    // (statement, column holding the DDL)
    let (sql, col) = match last.kind {
        ObjectKind::Procedure => (
            format!("SHOW CREATE PROCEDURE {}.{}", q(db), q(&last.name)),
            2,
        ),
        ObjectKind::Function => (
            format!("SHOW CREATE FUNCTION {}.{}", q(db), q(&last.name)),
            2,
        ),
        _ => match path.relation() {
            Some(rel) if rel.kind == ObjectKind::View => {
                (format!("SHOW CREATE VIEW {}.{}", q(db), q(&rel.name)), 1)
            }
            Some(rel) => (format!("SHOW CREATE TABLE {}.{}", q(db), q(&rel.name)), 1),
            None => return Ok(None),
        },
    };
    let row: Option<mysql_async::Row> = conn.query_first(sql).await.map_err(query_error)?;
    Ok(row
        .and_then(|mut r| r.take::<Option<String>, _>(col).flatten())
        .map(|s| format!("{s};")))
}
