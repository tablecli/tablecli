//! Catalog and DDL queries against `pg_catalog`.
//!
//! Tree: schemas → tables / views / materialized views / foreign tables, plus
//! "Functions" and "Sequences" folders → columns and an "Indexes" folder.
//! Object names are always passed as bind parameters (`to_regclass($1)`),
//! never interpolated.

use tablecli_core::{
    CatalogEntry, Dialect, Error, OTHER_DATABASES, ObjectKind, ObjectPath, Result,
};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Client, Row};

use crate::query_error;

const FUNCTIONS: &str = "Functions";
const SEQUENCES: &str = "Sequences";
const INDEXES: &str = "Indexes";

async fn query(client: &Client, sql: &str, params: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>> {
    client.query(sql, params).await.map_err(query_error)
}

fn text(row: &Row, i: usize) -> Result<String> {
    row.try_get::<_, Option<String>>(i)
        .map(Option::unwrap_or_default)
        .map_err(query_error)
}

fn flag(row: &Row, i: usize) -> Result<bool> {
    row.try_get::<_, Option<bool>>(i)
        .map(Option::unwrap_or_default)
        .map_err(query_error)
}

fn qualified(schema: &str, name: &str) -> String {
    format!(
        "{}.{}",
        Dialect::Postgres.quote_ident(schema),
        Dialect::Postgres.quote_ident(name)
    )
}

pub(crate) async fn children(client: &Client, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
    use ObjectKind::{Folder, Schema};
    match parent.segments() {
        [] => schemas(client).await,
        [f] if f.kind == Folder && f.name == OTHER_DATABASES => other_databases(client).await,
        [s] if s.kind == Schema => schema_objects(client, &s.name).await,
        [s, f] if s.kind == Schema && f.kind == Folder && f.name == FUNCTIONS => {
            functions(client, &s.name).await
        }
        [s, f] if s.kind == Schema && f.kind == Folder && f.name == SEQUENCES => {
            sequences(client, &s.name).await
        }
        [s, r] if s.kind == Schema && r.kind.is_relation() => {
            columns(client, &qualified(&s.name, &r.name), r.kind).await
        }
        [s, r, f] if s.kind == Schema && f.kind == Folder && f.name == INDEXES => {
            indexes(client, &qualified(&s.name, &r.name)).await
        }
        _ => Ok(Vec::new()),
    }
}

async fn schemas(client: &Client) -> Result<Vec<CatalogEntry>> {
    let rows = query(
        client,
        "SELECT nspname::text, \
                (nspname IN ('pg_catalog', 'information_schema')) AS system \
         FROM pg_namespace \
         WHERE nspname NOT LIKE 'pg\\_toast%' AND nspname NOT LIKE 'pg\\_temp\\_%' \
         ORDER BY system, nspname",
        &[],
    )
    .await?;
    let mut out = rows
        .iter()
        .map(|r| {
            let entry = CatalogEntry::branch(ObjectKind::Schema, text(r, 0)?);
            Ok(if flag(r, 1)? {
                entry.with_detail("system")
            } else {
                entry
            })
        })
        .collect::<Result<Vec<_>>>()?;
    // The server's other databases, each opened as its own connection.
    let others = query(
        client,
        "SELECT count(*) FROM pg_database \
         WHERE datallowconn AND NOT datistemplate AND datname <> current_database()",
        &[],
    )
    .await?;
    if others
        .first()
        .and_then(|r| r.try_get::<_, i64>(0).ok())
        .unwrap_or(0)
        > 0
    {
        out.push(CatalogEntry::branch(ObjectKind::Folder, OTHER_DATABASES));
    }
    Ok(out)
}

/// Databases on the server other than this connection's, as leaves: the
/// app opens one as a new connection.
async fn other_databases(client: &Client) -> Result<Vec<CatalogEntry>> {
    let rows = query(
        client,
        "SELECT datname::text FROM pg_database \
         WHERE datallowconn AND NOT datistemplate AND datname <> current_database() \
         ORDER BY datname",
        &[],
    )
    .await?;
    rows.iter()
        .map(|r| {
            Ok(CatalogEntry::leaf(ObjectKind::Database, text(r, 0)?).with_detail("open (Enter)"))
        })
        .collect()
}

async fn schema_objects(client: &Client, schema: &str) -> Result<Vec<CatalogEntry>> {
    let rows = query(
        client,
        "SELECT c.relname::text, c.relkind::text \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
           AND NOT c.relispartition \
         ORDER BY CASE c.relkind WHEN 'r' THEN 0 WHEN 'p' THEN 0 WHEN 'v' THEN 1 \
                  WHEN 'm' THEN 2 ELSE 3 END, c.relname",
        &[&schema],
    )
    .await?;
    let mut out = rows
        .iter()
        .map(|r| {
            let kind = match text(r, 1)?.as_str() {
                "v" => ObjectKind::View,
                "m" => ObjectKind::MaterializedView,
                "f" => ObjectKind::ForeignTable,
                _ => ObjectKind::Table,
            };
            Ok(CatalogEntry::branch(kind, text(r, 0)?))
        })
        .collect::<Result<Vec<_>>>()?;

    let extra = query(
        client,
        "SELECT \
           EXISTS (SELECT 1 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                   WHERE n.nspname = $1 AND p.prokind IN ('f', 'p')), \
           EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                   WHERE n.nspname = $1 AND c.relkind = 'S')",
        &[&schema],
    )
    .await?;
    if let Some(r) = extra.first() {
        if flag(r, 0)? {
            out.push(CatalogEntry::branch(ObjectKind::Folder, FUNCTIONS));
        }
        if flag(r, 1)? {
            out.push(CatalogEntry::branch(ObjectKind::Folder, SEQUENCES));
        }
    }
    Ok(out)
}

async fn columns(client: &Client, relation: &str, kind: ObjectKind) -> Result<Vec<CatalogEntry>> {
    let rows = query(
        client,
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
                EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = a.attrelid \
                        AND i.indisprimary AND a.attnum = ANY(i.indkey)) \
         FROM pg_attribute a \
         WHERE a.attrelid = to_regclass($1) AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
        &[&relation],
    )
    .await?;
    let mut out = rows
        .iter()
        .map(|r| {
            let mut detail = text(r, 1)?;
            if flag(r, 3)? {
                detail.push_str(" pk");
            }
            if flag(r, 2)? {
                detail.push_str(" not null");
            }
            Ok(CatalogEntry::leaf(ObjectKind::Column, text(r, 0)?).with_detail(detail))
        })
        .collect::<Result<Vec<_>>>()?;
    if matches!(kind, ObjectKind::Table | ObjectKind::MaterializedView) {
        let has = query(
            client,
            "SELECT EXISTS (SELECT 1 FROM pg_index WHERE indrelid = to_regclass($1))",
            &[&relation],
        )
        .await?;
        if has
            .first()
            .map(|r| flag(r, 0))
            .transpose()?
            .unwrap_or(false)
        {
            out.push(CatalogEntry::branch(ObjectKind::Folder, INDEXES));
        }
    }
    Ok(out)
}

async fn indexes(client: &Client, relation: &str) -> Result<Vec<CatalogEntry>> {
    let rows = query(
        client,
        "SELECT ic.relname::text, i.indisunique, i.indisprimary \
         FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
         WHERE i.indrelid = to_regclass($1) ORDER BY ic.relname",
        &[&relation],
    )
    .await?;
    rows.iter()
        .map(|r| {
            let detail = if flag(r, 2)? {
                "primary"
            } else if flag(r, 1)? {
                "unique"
            } else {
                ""
            };
            Ok(CatalogEntry::leaf(ObjectKind::Index, text(r, 0)?).with_detail(detail))
        })
        .collect()
}

async fn functions(client: &Client, schema: &str) -> Result<Vec<CatalogEntry>> {
    // The entry name includes the argument *types* (no parameter names), which
    // makes overloads distinct and lets `ddl` resolve it with to_regprocedure.
    let rows = query(
        client,
        "SELECT quote_ident(p.proname) || '(' || oidvectortypes(p.proargtypes) || ')', \
                p.prokind::text, pg_get_function_result(p.oid) \
         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
         WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') ORDER BY 1",
        &[&schema],
    )
    .await?;
    rows.iter()
        .map(|r| {
            let kind = if text(r, 1)? == "p" {
                ObjectKind::Procedure
            } else {
                ObjectKind::Function
            };
            Ok(CatalogEntry::leaf(kind, text(r, 0)?).with_detail(text(r, 2)?))
        })
        .collect()
}

async fn sequences(client: &Client, schema: &str) -> Result<Vec<CatalogEntry>> {
    let rows = query(
        client,
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relkind = 'S' ORDER BY 1",
        &[&schema],
    )
    .await?;
    rows.iter()
        .map(|r| Ok(CatalogEntry::leaf(ObjectKind::Sequence, text(r, 0)?)))
        .collect()
}

pub(crate) async fn ddl(client: &Client, path: &ObjectPath) -> Result<Option<String>> {
    let Some(schema) = path.find(ObjectKind::Schema) else {
        return Ok(None);
    };
    let Some(last) = path.last() else {
        return Ok(None);
    };
    match last.kind {
        ObjectKind::Index => {
            let rows = query(
                client,
                "SELECT pg_get_indexdef(to_regclass($1))",
                &[&qualified(schema, &last.name)],
            )
            .await?;
            Ok(first_text(&rows)?.map(|s| format!("{s};")))
        }
        ObjectKind::Function | ObjectKind::Procedure => {
            let signature = format!("{}.{}", Dialect::Postgres.quote_ident(schema), last.name);
            let rows = query(
                client,
                "SELECT pg_get_functiondef(to_regprocedure($1))",
                &[&signature],
            )
            .await?;
            first_text(&rows)
        }
        ObjectKind::Sequence => {
            let rows = query(
                client,
                "SELECT format('CREATE SEQUENCE %s AS %s START %s INCREMENT %s MINVALUE %s \
                        MAXVALUE %s%s;', $3::text, data_type, start_value, increment_by, \
                        min_value, max_value, CASE WHEN cycle THEN ' CYCLE' ELSE '' END) \
                 FROM pg_sequences WHERE schemaname = $1 AND sequencename = $2",
                &[&schema, &last.name, &qualified(schema, &last.name)],
            )
            .await?;
            first_text(&rows)
        }
        _ => match path.relation() {
            Some(rel) => relation_ddl(client, &qualified(schema, &rel.name), rel.kind).await,
            None => Ok(None),
        },
    }
}

fn first_text(rows: &[Row]) -> Result<Option<String>> {
    rows.first()
        .map(|r| text(r, 0))
        .transpose()
        .map(|o| o.filter(|s| !s.is_empty()))
}

async fn relation_ddl(client: &Client, name: &str, kind: ObjectKind) -> Result<Option<String>> {
    match kind {
        ObjectKind::View | ObjectKind::MaterializedView => {
            let keyword = if kind == ObjectKind::View {
                "VIEW"
            } else {
                "MATERIALIZED VIEW"
            };
            let rows = query(
                client,
                "SELECT pg_get_viewdef(to_regclass($1), true)",
                &[&name],
            )
            .await?;
            Ok(first_text(&rows)?.map(|def| format!("CREATE {keyword} {name} AS\n{def}")))
        }
        ObjectKind::Table => table_ddl(client, name).await.map(Some),
        _ => Err(Error::Unsupported("DDL for this object type")),
    }
}

/// Reconstructs `CREATE TABLE` from the catalog: columns, constraints, then
/// indexes that don't back a constraint.
async fn table_ddl(client: &Client, name: &str) -> Result<String> {
    let cols = query(
        client,
        "SELECT '    ' || quote_ident(a.attname) || ' ' || format_type(a.atttypid, a.atttypmod) \
                || CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END \
                || COALESCE(' DEFAULT ' || pg_get_expr(d.adbin, d.adrelid), '') \
         FROM pg_attribute a \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = to_regclass($1) AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
        &[&name],
    )
    .await?;
    // contype 'n' (not-null constraints, Postgres 18+) is already in the
    // column lines.
    let cons = query(
        client,
        "SELECT '    CONSTRAINT ' || quote_ident(conname) || ' ' || pg_get_constraintdef(oid) \
         FROM pg_constraint WHERE conrelid = to_regclass($1) AND contype <> 'n' \
         ORDER BY contype = 'p' DESC, conname",
        &[&name],
    )
    .await?;
    let idx = query(
        client,
        "SELECT pg_get_indexdef(i.indexrelid) || ';' FROM pg_index i \
         WHERE i.indrelid = to_regclass($1) \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = i.indexrelid) \
         ORDER BY 1",
        &[&name],
    )
    .await?;
    let lines = cols
        .iter()
        .chain(cons.iter())
        .map(|r| text(r, 0))
        .collect::<Result<Vec<_>>>()?;
    let mut out = format!("CREATE TABLE {name} (\n{}\n);", lines.join(",\n"));
    for r in &idx {
        out.push('\n');
        out.push_str(&text(r, 0)?);
    }
    Ok(out)
}
