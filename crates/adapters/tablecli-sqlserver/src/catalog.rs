//! Catalog and DDL from the `sys` catalog views.
//!
//! Tree: databases → schemas → tables / views (+ a "Routines" folder) →
//! columns (+ an "Indexes" folder). Each database's views are read as
//! `[db].sys.…`, so one session browses every database; schema and object
//! names are bound as parameters (`OBJECT_ID(@P1)` takes the quoted,
//! qualified name), database names are bracket-quoted.

use std::fmt::Write as _;

use futures_util::TryStreamExt;
use tablecli_core::{CatalogEntry, Dialect, ObjectKind, ObjectPath, Result, Value};
use tiberius::{QueryItem, ToSql};

use crate::{Tds, query_error, value};

const ROUTINES: &str = "Routines";
const INDEXES: &str = "Indexes";
const SYSTEM_DATABASES: &[&str] = &["master", "model", "msdb", "tempdb"];
const SYSTEM_SCHEMAS: &[&str] = &["sys", "INFORMATION_SCHEMA"];

fn q(name: &str) -> String {
    Dialect::SqlServer.quote_ident(name)
}

/// `[db].[schema].[name]`, for `OBJECT_ID`.
fn qualified(db: &str, schema: &str, name: &str) -> String {
    format!("{}.{}.{}", q(db), q(schema), q(name))
}

/// Every row of `sql` (with `@P1`… bound to `params`), as values.
pub(crate) async fn rows(client: &mut Tds, sql: &str, params: &[&str]) -> Result<Vec<Vec<Value>>> {
    let params: Vec<&dyn ToSql> = params.iter().map(|p| p as &dyn ToSql).collect();
    let mut stream = client
        .query(sql, &params)
        .await
        .map_err(|e| query_error(&e))?;
    let mut out = Vec::new();
    let mut types = Vec::new();
    while let Some(item) = stream.try_next().await.map_err(|e| query_error(&e))? {
        match item {
            QueryItem::Metadata(m) => {
                types = m
                    .columns()
                    .iter()
                    .map(tiberius::Column::column_type)
                    .collect();
            }
            QueryItem::Row(r) => out.push(
                r.into_iter()
                    .zip(&types)
                    .map(|(d, t)| value::convert(d, *t))
                    .collect(),
            ),
        }
    }
    Ok(out)
}

fn text(row: &[Value], i: usize) -> String {
    match row.get(i) {
        None | Some(Value::Null) => String::new(),
        Some(v) => v.to_string(),
    }
}

fn opt(row: &[Value], i: usize) -> Option<String> {
    match row.get(i) {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.to_string()),
    }
}

fn flag(row: &[Value], i: usize) -> bool {
    match row.get(i) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Int(n)) => *n != 0,
        _ => false,
    }
}

fn int(row: &[Value], i: usize) -> i64 {
    match row.get(i) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    }
}

/// A column type as written in DDL: `nvarchar(50)`, `decimal(10,2)`,
/// `varbinary(max)`, `datetime2(3)`.
pub(crate) fn type_text(name: &str, max_length: i64, precision: i64, scale: i64) -> String {
    let len = |bytes: i64| {
        if bytes < 0 {
            "max".to_owned()
        } else {
            bytes.to_string()
        }
    };
    match name {
        "varchar" | "char" | "varbinary" | "binary" => format!("{name}({})", len(max_length)),
        "nvarchar" | "nchar" => format!(
            "{name}({})",
            if max_length < 0 {
                "max".to_owned()
            } else {
                (max_length / 2).to_string()
            }
        ),
        "decimal" | "numeric" => format!("{name}({precision},{scale})"),
        "datetime2" | "time" | "datetimeoffset" => format!("{name}({scale})"),
        "float" if precision != 53 => format!("float({precision})"),
        _ => name.to_owned(),
    }
}

pub(crate) async fn children(client: &mut Tds, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
    use ObjectKind::{Database, Folder, Schema};
    match parent.segments() {
        [] => databases(client).await,
        [d] if d.kind == Database => schemas(client, &d.name).await,
        [d, s] if d.kind == Database && s.kind == Schema => objects(client, &d.name, &s.name).await,
        [d, s, f] if s.kind == Schema && f.kind == Folder && f.name == ROUTINES => {
            routines(client, &d.name, &s.name).await
        }
        [d, s, r] if s.kind == Schema && r.kind.is_relation() => {
            columns(client, &qualified(&d.name, &s.name, &r.name), r.kind).await
        }
        [d, s, r, f] if s.kind == Schema && f.kind == Folder && f.name == INDEXES => {
            indexes(client, &qualified(&d.name, &s.name, &r.name)).await
        }
        _ => Ok(Vec::new()),
    }
}

async fn databases(client: &mut Tds) -> Result<Vec<CatalogEntry>> {
    let list = rows(
        client,
        "SELECT name FROM sys.databases \
         WHERE state_desc = 'ONLINE' AND HAS_DBACCESS(name) = 1 ORDER BY name",
        &[],
    )
    .await?;
    let (system, user): (Vec<String>, Vec<String>) = list
        .iter()
        .map(|r| text(r, 0))
        .partition(|n| SYSTEM_DATABASES.contains(&n.as_str()));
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

async fn schemas(client: &mut Tds, db: &str) -> Result<Vec<CatalogEntry>> {
    // Skips the fixed-role schemas (db_owner…, ids from 16384) and an
    // empty `guest`.
    let sql = format!(
        "SELECT s.name FROM {db}.sys.schemas s \
         WHERE (s.schema_id < 16384 AND s.name <> 'guest') \
            OR EXISTS (SELECT 1 FROM {db}.sys.objects o WHERE o.schema_id = s.schema_id) \
         ORDER BY CASE WHEN s.name IN ('sys', 'INFORMATION_SCHEMA') THEN 1 ELSE 0 END, \
                  CASE WHEN s.name = 'dbo' THEN 0 ELSE 1 END, s.name",
        db = q(db)
    );
    Ok(rows(client, &sql, &[])
        .await?
        .iter()
        .map(|r| {
            let name = text(r, 0);
            let entry = CatalogEntry::branch(ObjectKind::Schema, name.as_str());
            if SYSTEM_SCHEMAS.contains(&name.as_str()) {
                entry.with_detail("system")
            } else {
                entry
            }
        })
        .collect())
}

async fn objects(client: &mut Tds, db: &str, schema: &str) -> Result<Vec<CatalogEntry>> {
    // `all_objects` so that `sys` and `INFORMATION_SCHEMA` list their views.
    let sql = format!(
        "SELECT o.name, RTRIM(o.type) FROM {db}.sys.all_objects o \
         JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = @P1 AND o.type IN ('U', 'V') \
         ORDER BY CASE WHEN o.type = 'U' THEN 0 ELSE 1 END, o.name",
        db = q(db)
    );
    let mut out: Vec<CatalogEntry> = rows(client, &sql, &[schema])
        .await?
        .iter()
        .map(|r| {
            let kind = if text(r, 1) == "V" {
                ObjectKind::View
            } else {
                ObjectKind::Table
            };
            CatalogEntry::branch(kind, text(r, 0))
        })
        .collect();
    let sql = format!(
        "SELECT COUNT(*) FROM {db}.sys.objects o JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = @P1 AND o.type IN ('P', 'FN', 'IF', 'TF')",
        db = q(db)
    );
    let routines = rows(client, &sql, &[schema]).await?;
    if routines.first().is_some_and(|r| int(r, 0) > 0) {
        out.push(CatalogEntry::branch(ObjectKind::Folder, ROUTINES));
    }
    Ok(out)
}

async fn routines(client: &mut Tds, db: &str, schema: &str) -> Result<Vec<CatalogEntry>> {
    let sql = format!(
        "SELECT o.name, RTRIM(o.type) FROM {db}.sys.objects o \
         JOIN {db}.sys.schemas s ON s.schema_id = o.schema_id \
         WHERE s.name = @P1 AND o.type IN ('P', 'FN', 'IF', 'TF') ORDER BY o.name",
        db = q(db)
    );
    Ok(rows(client, &sql, &[schema])
        .await?
        .iter()
        .map(|r| {
            let (kind, detail) = match text(r, 1).as_str() {
                "P" => (ObjectKind::Procedure, "procedure"),
                "FN" => (ObjectKind::Function, "scalar"),
                _ => (ObjectKind::Function, "table-valued"),
            };
            CatalogEntry::leaf(kind, text(r, 0)).with_detail(detail)
        })
        .collect())
}

/// The database part of a qualified name, quoted, for `[db].sys.…`.
fn db_of(qualified: &str) -> &str {
    // `[db].[schema].[name]`: the first bracketed part (`]]` escapes).
    let bytes = qualified.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b']' {
            if bytes.get(i + 1) == Some(&b']') {
                i += 2;
                continue;
            }
            return &qualified[..=i];
        }
        i += 1;
    }
    qualified
}

/// Columns: name, type, nullable, primary key, identity, default,
/// computed definition, persisted, identity seed and increment.
async fn column_rows(client: &mut Tds, qualified: &str) -> Result<Vec<Vec<Value>>> {
    let sql = format!(
        "SELECT c.name, t.name, CAST(c.max_length AS int), CAST(c.precision AS int), \
                CAST(c.scale AS int), c.is_nullable, \
                CAST(CASE WHEN EXISTS (SELECT 1 FROM {db}.sys.index_columns ic \
                    JOIN {db}.sys.indexes i ON i.object_id = ic.object_id AND i.index_id = ic.index_id \
                    WHERE i.is_primary_key = 1 AND ic.object_id = c.object_id \
                      AND ic.column_id = c.column_id) THEN 1 ELSE 0 END AS bit), \
                c.is_identity, dc.definition, dc.name, cc.definition, \
                CAST(ISNULL(cc.is_persisted, 0) AS bit), \
                CAST(idc.seed_value AS nvarchar(40)), CAST(idc.increment_value AS nvarchar(40)) \
         FROM {db}.sys.all_columns c \
         JOIN {db}.sys.types t ON t.user_type_id = c.user_type_id \
         LEFT JOIN {db}.sys.default_constraints dc ON dc.object_id = c.default_object_id \
         LEFT JOIN {db}.sys.computed_columns cc \
           ON cc.object_id = c.object_id AND cc.column_id = c.column_id \
         LEFT JOIN {db}.sys.identity_columns idc \
           ON idc.object_id = c.object_id AND idc.column_id = c.column_id \
         WHERE c.object_id = OBJECT_ID(@P1) ORDER BY c.column_id",
        db = db_of(qualified)
    );
    rows(client, &sql, &[qualified]).await
}

async fn columns(client: &mut Tds, qualified: &str, kind: ObjectKind) -> Result<Vec<CatalogEntry>> {
    let mut out: Vec<CatalogEntry> = column_rows(client, qualified)
        .await?
        .iter()
        .map(|r| {
            let mut detail = type_text(&text(r, 1), int(r, 2), int(r, 3), int(r, 4));
            if flag(r, 6) {
                detail.push_str(" pk");
            }
            if !flag(r, 5) {
                detail.push_str(" not null");
            }
            CatalogEntry::leaf(ObjectKind::Column, text(r, 0)).with_detail(detail)
        })
        .collect();
    if kind == ObjectKind::Table {
        let sql = format!(
            "SELECT COUNT(*) FROM {}.sys.indexes \
             WHERE object_id = OBJECT_ID(@P1) AND index_id > 0 AND is_hypothetical = 0",
            db_of(qualified)
        );
        let has = rows(client, &sql, &[qualified]).await?;
        if has.first().is_some_and(|r| int(r, 0) > 0) {
            out.push(CatalogEntry::branch(ObjectKind::Folder, INDEXES));
        }
    }
    Ok(out)
}

async fn indexes(client: &mut Tds, qualified: &str) -> Result<Vec<CatalogEntry>> {
    let sql = format!(
        "SELECT name, is_primary_key, is_unique, LOWER(type_desc) FROM {}.sys.indexes \
         WHERE object_id = OBJECT_ID(@P1) AND index_id > 0 AND is_hypothetical = 0 \
         ORDER BY is_primary_key DESC, name",
        db_of(qualified)
    );
    Ok(rows(client, &sql, &[qualified])
        .await?
        .iter()
        .map(|r| {
            let mut detail = if flag(r, 1) {
                "primary ".to_owned()
            } else if flag(r, 2) {
                "unique ".to_owned()
            } else {
                String::new()
            };
            detail.push_str(&text(r, 3));
            CatalogEntry::leaf(ObjectKind::Index, text(r, 0)).with_detail(detail)
        })
        .collect())
}

/// Definition of the object at `path`: a reconstructed `CREATE TABLE`
/// (with constraints and indexes) for tables, the stored source for
/// views, procedures and functions.
pub(crate) async fn ddl(client: &mut Tds, path: &ObjectPath) -> Result<Option<String>> {
    let (Some(db), Some(schema), Some(last)) = (
        path.find(ObjectKind::Database),
        path.find(ObjectKind::Schema),
        path.last(),
    ) else {
        return Ok(None);
    };
    let object = match last.kind {
        ObjectKind::Procedure | ObjectKind::Function => last,
        _ => match path.relation() {
            Some(rel) => rel,
            None => return Ok(None),
        },
    };
    let qualified = qualified(db, schema, &object.name);
    if object.kind == ObjectKind::Table {
        return table_ddl(client, schema, &object.name, &qualified)
            .await
            .map(Some);
    }
    let sql = format!(
        "SELECT definition FROM {}.sys.sql_modules WHERE object_id = OBJECT_ID(@P1)",
        q(db)
    );
    Ok(rows(client, &sql, &[qualified.as_str()])
        .await?
        .first()
        .and_then(|r| opt(r, 0))
        .map(|d| d.trim().to_owned()))
}

async fn table_ddl(client: &mut Tds, schema: &str, table: &str, qualified: &str) -> Result<String> {
    let db = db_of(qualified).to_owned();
    let mut lines: Vec<String> = Vec::new();
    for r in column_rows(client, qualified).await? {
        let name = q(&text(&r, 0));
        if let Some(expr) = opt(&r, 10) {
            let persisted = if flag(&r, 11) { " PERSISTED" } else { "" };
            lines.push(format!("{name} AS {expr}{persisted}"));
            continue;
        }
        let mut line = format!(
            "{name} {}",
            type_text(&text(&r, 1), int(&r, 2), int(&r, 3), int(&r, 4))
        );
        if flag(&r, 7) {
            let seed = opt(&r, 12).unwrap_or_else(|| "1".into());
            let step = opt(&r, 13).unwrap_or_else(|| "1".into());
            let _ = write!(line, " IDENTITY({seed},{step})");
        }
        line.push_str(if flag(&r, 5) { " NULL" } else { " NOT NULL" });
        if let Some(default) = opt(&r, 8) {
            let _ = write!(line, " CONSTRAINT {} DEFAULT {default}", q(&text(&r, 9)));
        }
        lines.push(line);
    }

    // Primary keys and unique constraints.
    let keys = rows(
        client,
        &format!(
            "SELECT kc.name, kc.type, i.type_desc, c.name, ic.is_descending_key \
             FROM {db}.sys.key_constraints kc \
             JOIN {db}.sys.indexes i \
               ON i.object_id = kc.parent_object_id AND i.index_id = kc.unique_index_id \
             JOIN {db}.sys.index_columns ic \
               ON ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.key_ordinal > 0 \
             JOIN {db}.sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE kc.parent_object_id = OBJECT_ID(@P1) \
             ORDER BY kc.type, kc.name, ic.key_ordinal"
        ),
        &[qualified],
    )
    .await?;
    for group in groups(&keys) {
        let first = group[0];
        let kind = if text(first, 1).trim() == "PK" {
            "PRIMARY KEY"
        } else {
            "UNIQUE"
        };
        lines.push(format!(
            "CONSTRAINT {} {kind} {} ({})",
            q(&text(first, 0)),
            text(first, 2),
            key_columns(&group, 3, 4)
        ));
    }

    // Foreign keys.
    let fks = rows(
        client,
        &format!(
            "SELECT fk.name, rs.name, rt.name, pc.name, rc.name, \
                    fk.delete_referential_action_desc, fk.update_referential_action_desc \
             FROM {db}.sys.foreign_keys fk \
             JOIN {db}.sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
             JOIN {db}.sys.columns pc \
               ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
             JOIN {db}.sys.columns rc \
               ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
             JOIN {db}.sys.objects rt ON rt.object_id = fk.referenced_object_id \
             JOIN {db}.sys.schemas rs ON rs.schema_id = rt.schema_id \
             WHERE fk.parent_object_id = OBJECT_ID(@P1) \
             ORDER BY fk.name, fkc.constraint_column_id"
        ),
        &[qualified],
    )
    .await?;
    for group in groups(&fks) {
        let first = group[0];
        let cols = |i: usize| {
            group
                .iter()
                .map(|r| q(&text(r, i)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut line = format!(
            "CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {}.{} ({})",
            q(&text(first, 0)),
            cols(3),
            q(&text(first, 1)),
            q(&text(first, 2)),
            cols(4)
        );
        for (i, on) in [(5, "DELETE"), (6, "UPDATE")] {
            let action = text(first, i).replace('_', " ");
            if action != "NO ACTION" && !action.is_empty() {
                let _ = write!(line, " ON {on} {action}");
            }
        }
        lines.push(line);
    }

    // CHECK constraints.
    let checks = rows(
        client,
        &format!(
            "SELECT name, definition FROM {db}.sys.check_constraints \
             WHERE parent_object_id = OBJECT_ID(@P1) ORDER BY name"
        ),
        &[qualified],
    )
    .await?;
    for r in &checks {
        lines.push(format!(
            "CONSTRAINT {} CHECK {}",
            q(&text(r, 0)),
            text(r, 1)
        ));
    }

    let target = format!("{}.{}", q(schema), q(table));
    let mut out = format!("CREATE TABLE {target} (\n    {}\n);", lines.join(",\n    "));

    // Indexes that aren't constraints (rowstore and columnstore).
    let indexes = rows(
        client,
        &format!(
            "SELECT i.name, i.is_unique, i.type_desc, c.name, ic.is_descending_key, \
                    ic.is_included_column, i.filter_definition \
             FROM {db}.sys.indexes i \
             JOIN {db}.sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
             JOIN {db}.sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
             WHERE i.object_id = OBJECT_ID(@P1) AND i.index_id > 0 AND i.is_hypothetical = 0 \
               AND i.is_primary_key = 0 AND i.is_unique_constraint = 0 \
               AND i.type IN (1, 2, 5, 6) \
             ORDER BY i.name, ic.is_included_column, ic.key_ordinal, ic.index_column_id"
        ),
        &[qualified],
    )
    .await?;
    for group in groups(&indexes) {
        let first = group[0];
        let kind = text(first, 2);
        let unique = if flag(first, 1) { "UNIQUE " } else { "" };
        let _ = write!(
            out,
            "\nCREATE {unique}{kind} INDEX {} ON {target}",
            q(&text(first, 0))
        );
        let (keys, included): (Vec<&Vec<Value>>, Vec<&Vec<Value>>) =
            group.iter().partition(|r| !flag(r, 5));
        if kind == "CLUSTERED COLUMNSTORE" {
            // Covers every column; no list.
        } else if kind.contains("COLUMNSTORE") {
            let all: Vec<String> = group.iter().map(|r| q(&text(r, 3))).collect();
            let _ = write!(out, " ({})", all.join(", "));
        } else {
            let _ = write!(out, " ({})", key_columns(&keys, 3, 4));
            if !included.is_empty() {
                let names: Vec<String> = included.iter().map(|r| q(&text(r, 3))).collect();
                let _ = write!(out, " INCLUDE ({})", names.join(", "));
            }
        }
        if let Some(filter) = opt(first, 6) {
            let _ = write!(out, " WHERE {filter}");
        }
        out.push(';');
    }
    Ok(out)
}

/// Consecutive rows with the same first column (a constraint or index
/// name).
fn groups(rows: &[Vec<Value>]) -> Vec<Vec<&Vec<Value>>> {
    let mut out: Vec<Vec<&Vec<Value>>> = Vec::new();
    for r in rows {
        match out.last_mut() {
            Some(g) if text(g[0], 0) == text(r, 0) => g.push(r),
            _ => out.push(vec![r]),
        }
    }
    out
}

/// `[a], [b] DESC` from rows with a column name at `name` and a
/// descending flag at `desc`.
fn key_columns(rows: &[&Vec<Value>], name: usize, desc: usize) -> String {
    rows.iter()
        .map(|r| {
            let mut c = q(&text(r, name));
            if flag(r, desc) {
                c.push_str(" DESC");
            }
            c
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_as_written() {
        assert_eq!(type_text("nvarchar", 100, 0, 0), "nvarchar(50)");
        assert_eq!(type_text("nvarchar", -1, 0, 0), "nvarchar(max)");
        assert_eq!(type_text("varbinary", 16, 0, 0), "varbinary(16)");
        assert_eq!(type_text("decimal", 9, 10, 2), "decimal(10,2)");
        assert_eq!(type_text("datetime2", 8, 27, 7), "datetime2(7)");
        assert_eq!(type_text("float", 8, 53, 0), "float");
        assert_eq!(type_text("float", 4, 24, 0), "float(24)");
        assert_eq!(type_text("int", 4, 10, 0), "int");
    }

    #[test]
    fn database_of_a_qualified_name() {
        assert_eq!(db_of("[shop].[dbo].[t]"), "[shop]");
        assert_eq!(db_of("[we]]ird].[dbo].[t]"), "[we]]ird]");
    }
}
