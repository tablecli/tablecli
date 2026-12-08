//! Integration tests against a real SQL Server: a container when Docker is
//! running (amd64 image, emulated on Apple Silicon: slow to start), or
//! `TABLECLI_TEST_SQLSERVER_URL` (e.g.
//! `sqlserver://sa:pw@127.0.0.1:1433/master?trustServerCertificate=true`);
//! skipped otherwise. See `tablecli-testdb`.
//!
//! One test function runs every check in turn, so a run starts one server.

use std::sync::Arc;

use tablecli_core::{
    Adapter, CatalogEntry, Column, ConnectConfig, Connection, Error, ExecSummary, ObjectKind,
    ObjectPath, ResultEvent, RowSink, Value,
};
use tablecli_sqlserver::SqlServerAdapter;

async fn connect_to(url: &str, extra: &[(&str, &str)]) -> Result<Arc<dyn Connection>, Error> {
    let mut parsed = SqlServerAdapter.parse_target(url).expect("valid test URL");
    for (k, v) in extra {
        parsed.values.insert((*k).to_owned(), (*v).to_owned());
    }
    let config = ConnectConfig::new(SqlServerAdapter.options(), parsed.values, parsed.secrets)?;
    SqlServerAdapter.connect(config).await
}

async fn run(
    conn: &Arc<dyn Connection>,
    sql: &str,
    limit: Option<u64>,
) -> Result<(ExecSummary, Vec<Column>, Vec<Vec<Value>>), Error> {
    let (sink, mut rx) = RowSink::channel(limit);
    let collector = tokio::spawn(async move {
        let (mut cols, mut rows) = (Vec::new(), Vec::new());
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => cols = c,
                ResultEvent::Rows(r) => rows.extend(r.into_iter().map(Vec::from)),
                ResultEvent::ColumnsAdded(_) | ResultEvent::Message(_) => {}
            }
        }
        (cols, rows)
    });
    let summary = conn.execute(sql, sink).await?;
    let (cols, rows) = collector.await.expect("collector");
    Ok((summary, cols, rows))
}

async fn ok(conn: &Arc<dyn Connection>, sql: &str) -> (ExecSummary, Vec<Column>, Vec<Vec<Value>>) {
    run(conn, sql, None)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

#[tokio::test]
async fn sqlserver() {
    let Some(db) = tablecli_testdb::sqlserver().await else {
        return;
    };
    let conn = tablecli_testdb::eventually(|| connect_to(&db.url, &[])).await;
    let name = format!("tablecli_test_{}", std::process::id());
    ok(&conn, &format!("DROP DATABASE IF EXISTS [{name}]")).await;
    ok(&conn, &format!("CREATE DATABASE [{name}]")).await;
    ok(&conn, &format!("USE [{name}]")).await;

    types_and_dml(&conn).await;
    limits_and_result_sets(&conn).await;
    errors_and_transactions(&conn).await;
    transaction_state(&conn).await;
    encryption(&db.url).await;
    go_batches(&conn).await;
    plans(&conn).await;
    catalog_and_ddl(&conn, &name).await;
    structure(&conn, &name).await;
    keys_across_schemas(&conn, &name).await;
    cancel(&conn).await;
    lost_session(&db.url).await;
    plain_reads(&db.url).await;
    read_only(&db.url).await;

    ok(&conn, "USE master").await;
    ok(&conn, &format!("DROP DATABASE [{name}]")).await;
}

async fn types_and_dml(conn: &Arc<dyn Connection>) {
    ok(
        conn,
        "CREATE TABLE dbo.t (id int IDENTITY PRIMARY KEY, name nvarchar(20) NOT NULL, \
         price decimal(10,2), cash money, small smallmoney, ratio real, f float, \
         flag bit, tiny tinyint, big bigint, d date, t time(3), dt datetime, \
         dt2 datetime2, dto datetimeoffset(0), sdt smalldatetime, g uniqueidentifier, \
         raw varbinary(4), doc xml, legacy varchar(10))",
    )
    .await;
    let (s, cols, _) = ok(
        conn,
        "INSERT INTO dbo.t (name, price, cash, small, ratio, f, flag, tiny, big, d, t, dt, \
         dt2, dto, sdt, g, raw, doc, legacy) VALUES \
         (N'Zoë', 12.50, 922337203.5807, -1.25, 1.1, 2.5, 1, 255, 9007199254740993, \
          '2026-11-16', '10:17:01.234', '2026-11-16 10:00:00.500', \
          '2026-11-16 10:00:00.1234567', '2026-11-16 23:30:00 +01:00', \
          '2026-11-16 10:01', '6F9619FF-8B86-D011-B42D-00C04FC964FF', 0xDEADBEEF, \
          N'<a>1</a>', 'plain'), \
         (N'nulls', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, \
          NULL, NULL, NULL, NULL, NULL, NULL, NULL)",
    )
    .await;
    assert_eq!(s.rows_affected, Some(2));
    assert!(!s.has_result_set);
    assert!(cols.is_empty());

    let (s, cols, rows) = ok(conn, "SELECT * FROM dbo.t ORDER BY id").await;
    assert!(s.has_result_set);
    let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(&names[..3], ["id", "name", "price"]);
    assert_eq!(cols[1].type_name, "nvarchar");
    let r = &rows[0];
    assert_eq!(r[0], Value::Int(1));
    assert_eq!(r[1], Value::text("Zoë"));
    assert_eq!(r[2], Value::Decimal("12.50".into()));
    assert_eq!(r[3], Value::Decimal("922337203.5807".into()));
    assert_eq!(r[4], Value::Decimal("-1.2500".into()));
    assert_eq!(r[5], Value::Float(1.1));
    assert_eq!(r[6], Value::Float(2.5));
    assert_eq!(r[7], Value::Bool(true));
    assert_eq!(r[8], Value::Int(255));
    assert_eq!(r[9], Value::Int(9_007_199_254_740_993));
    assert_eq!(r[10], Value::Date("2026-11-16".into()));
    assert_eq!(r[11], Value::Time("10:17:01.234".into()));
    assert_eq!(r[12], Value::Timestamp("2026-11-16 10:00:00.500".into()));
    assert_eq!(
        r[13],
        Value::Timestamp("2026-11-16 10:00:00.1234567".into())
    );
    assert_eq!(
        r[14],
        Value::TimestampTz("2026-11-16 23:30:00 +01:00".into())
    );
    assert_eq!(r[15], Value::Timestamp("2026-11-16 10:01:00".into()));
    assert_eq!(
        r[16].to_string().to_ascii_uppercase(),
        "6F9619FF-8B86-D011-B42D-00C04FC964FF"
    );
    assert_eq!(r[17], Value::Bytes(vec![0xde, 0xad, 0xbe, 0xef].into()));
    assert_eq!(r[18], Value::text("<a>1</a>"));
    assert_eq!(r[19], Value::text("plain"));
    assert!(rows[1][2..].iter().all(Value::is_null), "{:?}", rows[1]);

    let (s, _, _) = ok(conn, "UPDATE dbo.t SET name = N'x' WHERE id = 2").await;
    assert_eq!(s.rows_affected, Some(1));
    let (_, cols, rows) = ok(conn, "SELECT 1 + 1, N'é' AS e").await;
    assert_eq!(cols[0].name, "(no column name)");
    assert_eq!(rows, vec![vec![Value::Int(2), Value::text("é")]]);
}

async fn limits_and_result_sets(conn: &Arc<dyn Connection>) {
    // Past the limit the rest is read and dropped, and the session takes
    // the next statement.
    let big = "SELECT TOP 200000 a.object_id FROM sys.all_columns a CROSS JOIN sys.all_columns b";
    let (s, _, rows) = run(conn, big, Some(10)).await.expect("limited");
    assert_eq!(rows.len(), 10);
    assert!(s.truncated);
    let (_, _, rows) = ok(conn, "SELECT 42").await;
    assert_eq!(rows, vec![vec![Value::Int(42)]]);

    // The row limit never changes an answer. `SET ROWCOUNT` would stop
    // the inserts in these functions' bodies at the limit and count 2
    // (ADR 0019).
    ok(conn, "CREATE TABLE dbo.hundred (id INT)").await;
    ok(
        conn,
        "INSERT INTO dbo.hundred SELECT TOP 100 ROW_NUMBER() OVER (ORDER BY (SELECT NULL)) \
         FROM sys.all_columns",
    )
    .await;
    ok(
        conn,
        "CREATE FUNCTION dbo.mstvf() RETURNS @r TABLE (id INT) AS \
         BEGIN INSERT INTO @r SELECT id FROM dbo.hundred; RETURN; END",
    )
    .await;
    ok(
        conn,
        "CREATE FUNCTION dbo.counted() RETURNS INT AS BEGIN DECLARE @n INT = 0; \
         SELECT @n = @n + 1 FROM dbo.hundred; RETURN @n; END",
    )
    .await;
    for sql in [
        "SELECT COUNT(*) FROM dbo.mstvf()",
        "SELECT dbo.counted()",
        "SELECT COUNT(*) FROM dbo.hundred",
    ] {
        let (_, _, rows) = run(conn, sql, Some(1))
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
        assert_eq!(rows, vec![vec![Value::Int(100)]], "{sql}");
    }

    // A procedure with two result sets shows the first.
    ok(
        conn,
        "CREATE PROCEDURE dbo.two AS BEGIN SET NOCOUNT ON; SELECT 1 AS a; SELECT 2 AS b; END",
    )
    .await;
    let (_, cols, rows) = ok(conn, "EXEC dbo.two").await;
    assert_eq!(cols[0].name, "a");
    assert_eq!(rows, vec![vec![Value::Int(1)]]);
    // An empty result still has columns.
    let (s, cols, rows) = ok(conn, "SELECT name FROM dbo.t WHERE 1 = 0").await;
    assert!(s.has_result_set && rows.is_empty());
    assert_eq!(cols.len(), 1);
}

async fn errors_and_transactions(conn: &Arc<dyn Connection>) {
    let err = run(conn, "SELECT * FROM nope", None)
        .await
        .expect_err("missing table");
    assert!(
        err.to_string().contains("Msg 208") && err.to_string().contains("nope"),
        "{err}"
    );
    // The session survives errors.
    ok(conn, "SELECT 1").await;

    // `BEGIN` (as the app sends it) opens a transaction.
    ok(conn, "BEGIN").await;
    ok(conn, "INSERT INTO dbo.t (name) VALUES (N'rolled back')").await;
    ok(conn, "ROLLBACK").await;
    let (_, _, rows) = ok(
        conn,
        "SELECT COUNT(*) FROM dbo.t WHERE name = N'rolled back'",
    )
    .await;
    assert_eq!(rows, vec![vec![Value::Int(0)]]);
}

/// The connection says whether a transaction is open after each batch,
/// from `@@TRANCOUNT`, whatever the batch's words say (26.2).
async fn transaction_state(conn: &Arc<dyn Connection>) {
    let open = || conn.transaction_open();
    ok(conn, "SELECT 1").await;
    assert_eq!(open(), Some(false));
    ok(
        conn,
        "BEGIN TRY SELECT 1 END TRY BEGIN CATCH SELECT 2 END CATCH",
    )
    .await;
    assert_eq!(open(), Some(false), "BEGIN TRY");
    ok(conn, "BEGIN UPDATE dbo.t SET name = name WHERE 1 = 0 END").await;
    assert_eq!(open(), Some(false), "BEGIN … END");
    ok(conn, "BEGIN TRANSACTION").await;
    assert_eq!(open(), Some(true));
    ok(conn, "BEGIN TRANSACTION").await;
    ok(conn, "COMMIT").await;
    assert_eq!(open(), Some(true), "one of two committed");
    ok(conn, "SELECT name FROM dbo.t").await;
    assert_eq!(open(), Some(true), "after a result set");
    ok(conn, "COMMIT").await;
    assert_eq!(open(), Some(false));
    ok(conn, "BEGIN TRANSACTION t1").await;
    ok(conn, "SAVE TRANSACTION sp1").await;
    ok(conn, "ROLLBACK TRANSACTION sp1").await;
    assert_eq!(open(), Some(true), "rolled back to a savepoint");
    ok(conn, "ROLLBACK TRANSACTION t1").await;
    assert_eq!(open(), Some(false), "the transaction's own name");
    // A batch that opens one in a block.
    ok(
        conn,
        "BEGIN TRY BEGIN TRANSACTION END TRY BEGIN CATCH END CATCH",
    )
    .await;
    assert_eq!(open(), Some(true));
    ok(conn, "ROLLBACK").await;

    // An error keeps the transaction, or with `XACT_ABORT ON` ends it.
    ok(conn, "BEGIN TRANSACTION").await;
    run(conn, "SELECT * FROM nope", None)
        .await
        .expect_err("missing table");
    assert_eq!(open(), Some(true));
    run(conn, "SELECT 1 / 0", None)
        .await
        .expect_err("divide by zero");
    assert_eq!(open(), Some(true));
    ok(conn, "SET XACT_ABORT ON").await;
    run(conn, "SELECT 1 / 0", None)
        .await
        .expect_err("divide by zero");
    assert_eq!(open(), Some(false), "XACT_ABORT rolled it back");
    ok(conn, "SET XACT_ABORT OFF").await;
    // Implicit transactions: the first statement that writes opens one.
    ok(conn, "SET IMPLICIT_TRANSACTIONS ON").await;
    ok(conn, "INSERT INTO dbo.t (name) VALUES (N'implicit')").await;
    assert_eq!(open(), Some(true));
    ok(conn, "ROLLBACK").await;
    ok(conn, "SET IMPLICIT_TRANSACTIONS OFF").await;
    assert_eq!(open(), Some(false));
}

async fn encryption(url: &str) {
    // A container's certificate is self-signed: verifying it fails (and
    // the test URL trusts it). No encryption at all works locally.
    if url.contains("trustServerCertificate=true") {
        let verify = connect_to(url, &[("trust_cert", "false")]).await;
        assert!(verify.is_err(), "a self-signed certificate was accepted");
    }
    let plain = connect_to(url, &[("encrypt", "disable")])
        .await
        .expect("unencrypted");
    let (_, _, rows) = ok(
        &plain,
        "SELECT encrypt_option FROM sys.dm_exec_connections WHERE session_id = @@SPID",
    )
    .await;
    assert_eq!(rows, vec![vec![Value::text("FALSE")]]);
}

/// A script cut by `GO`: the procedure body keeps its `;`, and `GO 2`
/// repeats a batch.
async fn go_batches(conn: &Arc<dyn Connection>) {
    let script = "CREATE TABLE dbo.go_log (n int);\nGO\n\
                  CREATE PROCEDURE dbo.go_twice AS\nBEGIN\n  \
                  INSERT INTO dbo.go_log VALUES (1);\n  INSERT INTO dbo.go_log VALUES (2);\nEND\n\
                  go -- the procedure ends here\nEXEC dbo.go_twice;\nGO 2\n";
    let batches = tablecli_core::split_statements(script, tablecli_core::Dialect::SqlServer);
    assert_eq!(batches.len(), 4, "{batches:?}");
    for batch in &batches {
        ok(conn, batch.text(script)).await;
    }
    let (_, _, rows) = ok(conn, "SELECT COUNT(*) FROM dbo.go_log").await;
    assert_eq!(rows, vec![vec![Value::Int(4)]]);
    ok(conn, "DROP PROCEDURE dbo.go_twice; DROP TABLE dbo.go_log").await;
}

/// Showplan XML on the user's session: estimated (nothing runs) and
/// actual; the session returns rows normally afterwards.
async fn plans(conn: &Arc<dyn Connection>) {
    ok(conn, "CREATE TABLE #plan_t (id int PRIMARY KEY, n int)").await;
    ok(conn, "INSERT INTO #plan_t VALUES (1, 10), (2, 20)").await;
    let sql = "SELECT a.n FROM #plan_t a JOIN #plan_t b ON b.id = a.n / 10 WHERE a.n > 5";
    let estimated = conn
        .plan(sql, false)
        .await
        .expect("plan")
        .expect("supported");
    assert_eq!(estimated.len(), 1, "{estimated:?}");
    assert!(estimated[0].contains("<RelOp"), "{}", estimated[0]);
    assert!(!estimated[0].contains("RunTimeCountersPerThread"));
    // Estimated plans don't run writes.
    conn.plan("DELETE FROM #plan_t", false)
        .await
        .expect("plan of a delete");
    let actual = conn
        .plan(sql, true)
        .await
        .expect("analyze")
        .expect("supported");
    assert!(
        actual
            .iter()
            .any(|d| d.contains("RunTimeCountersPerThread")),
        "{actual:?}"
    );
    let (_, cols, rows) = ok(conn, "SELECT COUNT(*) AS n FROM #plan_t").await;
    assert_eq!(cols[0].name, "n");
    assert_eq!(rows, vec![vec![Value::Int(2)]]);
    // A failing statement switches the setting off too.
    assert!(
        conn.plan("SELECT * FROM nope_missing", false)
            .await
            .is_err()
    );
    let (_, _, rows) = ok(conn, "SELECT 7").await;
    assert_eq!(rows, vec![vec![Value::Int(7)]]);
    ok(conn, "DROP TABLE #plan_t").await;
}

fn names(entries: &[CatalogEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

async fn catalog_and_ddl(conn: &Arc<dyn Connection>, db: &str) {
    ok(conn, "CREATE SCHEMA sales").await;
    ok(
        conn,
        "CREATE TABLE sales.customers (id int IDENTITY(1,1) NOT NULL, \
         email nvarchar(100) NOT NULL, region char(2) NULL CONSTRAINT df_region DEFAULT ('EU'), \
         CONSTRAINT pk_customers PRIMARY KEY CLUSTERED (id), \
         CONSTRAINT uq_email UNIQUE (email))",
    )
    .await;
    ok(
        conn,
        "CREATE TABLE sales.orders (id bigint NOT NULL PRIMARY KEY, customer_id int NOT NULL, \
         total decimal(12,2) NOT NULL, placed datetime2(3) NULL, \
         doubled AS (total * 2) PERSISTED, \
         CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) \
           REFERENCES sales.customers (id) ON DELETE CASCADE, \
         CONSTRAINT ck_total CHECK (total >= 0))",
    )
    .await;
    ok(
        conn,
        "CREATE INDEX ix_orders_placed ON sales.orders (placed DESC) INCLUDE (total) \
         WHERE placed IS NOT NULL",
    )
    .await;
    ok(
        conn,
        "CREATE VIEW sales.big_orders AS SELECT id, total FROM sales.orders WHERE total > 100",
    )
    .await;
    ok(
        conn,
        "CREATE FUNCTION sales.twice(@x int) RETURNS int AS BEGIN RETURN @x * 2 END",
    )
    .await;

    let root = conn.children(&ObjectPath::root()).await.expect("databases");
    let dbs = names(&root);
    assert!(dbs.contains(&db), "{dbs:?}");
    let master = root.iter().find(|e| e.name == "master").expect("master");
    assert_eq!(master.detail.as_deref(), Some("system"));
    assert!(
        dbs.iter().position(|n| *n == db) < dbs.iter().position(|n| *n == "master"),
        "user databases first: {dbs:?}"
    );

    let db_path = ObjectPath::root().child(ObjectKind::Database, db);
    let schemas = conn.children(&db_path).await.expect("schemas");
    let schema_names = names(&schemas);
    assert_eq!(schema_names[0], "dbo", "{schema_names:?}");
    assert!(schema_names.contains(&"sales"));
    assert!(!schema_names.contains(&"db_owner"), "{schema_names:?}");

    let sales = db_path.child(ObjectKind::Schema, "sales");
    let objects = conn.children(&sales).await.expect("objects");
    assert_eq!(
        names(&objects),
        ["customers", "orders", "big_orders", "Routines"]
    );
    assert_eq!(objects[2].kind, ObjectKind::View);
    let routines = conn
        .children(&sales.child(ObjectKind::Folder, "Routines"))
        .await
        .expect("routines");
    assert_eq!(names(&routines), ["twice"]);
    assert_eq!(routines[0].kind, ObjectKind::Function);

    let orders = sales.child(ObjectKind::Table, "orders");
    let columns = conn.children(&orders).await.expect("columns");
    assert_eq!(
        names(&columns),
        ["id", "customer_id", "total", "placed", "doubled", "Indexes"]
    );
    assert_eq!(columns[0].detail.as_deref(), Some("bigint pk not null"));
    assert_eq!(columns[2].detail.as_deref(), Some("decimal(12,2) not null"));
    assert_eq!(columns[3].detail.as_deref(), Some("datetime2(3)"));
    let indexes = conn
        .children(&orders.child(ObjectKind::Folder, "Indexes"))
        .await
        .expect("indexes");
    assert_eq!(indexes.len(), 2);
    assert!(
        indexes[0]
            .detail
            .as_deref()
            .unwrap_or("")
            .starts_with("primary")
    );
    assert_eq!(indexes[1].name, "ix_orders_placed");

    // Reconstructed CREATE TABLEs that run.
    let ddl = conn.ddl(&orders).await.expect("ddl").expect("some ddl");
    for part in [
        "CREATE TABLE [sales].[orders] (",
        "[id] bigint NOT NULL",
        "[total] decimal(12,2) NOT NULL",
        "[doubled] AS ([total]*(2)) PERSISTED",
        "CONSTRAINT [fk_orders_customer] FOREIGN KEY ([customer_id]) \
         REFERENCES [sales].[customers] ([id]) ON DELETE CASCADE",
        "CONSTRAINT [ck_total] CHECK ([total]>=(0))",
        "CREATE NONCLUSTERED INDEX [ix_orders_placed] ON [sales].[orders] ([placed] DESC) \
         INCLUDE ([total]) WHERE ([placed] IS NOT NULL);",
    ] {
        assert!(ddl.contains(part), "missing {part:?} in\n{ddl}");
    }
    let customers = conn
        .ddl(&sales.child(ObjectKind::Table, "customers"))
        .await
        .expect("ddl")
        .expect("some ddl");
    for part in [
        "[id] int IDENTITY(1,1) NOT NULL",
        "[region] char(2) NULL CONSTRAINT [df_region] DEFAULT ('EU')",
        "CONSTRAINT [pk_customers] PRIMARY KEY CLUSTERED ([id])",
        "CONSTRAINT [uq_email] UNIQUE NONCLUSTERED ([email])",
    ] {
        assert!(customers.contains(part), "missing {part:?} in\n{customers}");
    }
    // Constraint names are unique per schema: the same DDL runs in another.
    ok(conn, "CREATE SCHEMA copy").await;
    for script in [&customers, &ddl] {
        let script = script.replace("[sales].", "[copy].");
        for statement in tablecli_core::split_statements(&script, tablecli_core::Dialect::SqlServer)
        {
            ok(conn, statement.text(&script)).await;
        }
    }

    let view = conn
        .ddl(&sales.child(ObjectKind::View, "big_orders"))
        .await
        .expect("view ddl");
    assert_eq!(
        view.as_deref(),
        Some(
            "CREATE VIEW sales.big_orders AS SELECT id, total FROM sales.orders WHERE total > 100"
        )
    );
    let function = conn
        .ddl(
            &sales
                .child(ObjectKind::Folder, "Routines")
                .child(ObjectKind::Function, "twice"),
        )
        .await
        .expect("function ddl");
    assert!(function.is_some_and(|f| f.starts_with("CREATE FUNCTION sales.twice")));
}

/// Table structure (`I`) and foreign keys both ways, through the core's
/// dialect queries. Uses the tables `catalog_and_ddl` made.
async fn structure(conn: &Arc<dyn Connection>, db: &str) {
    use tablecli_core::{Dialect, referencing, table_info};
    ok(
        conn,
        "EXEC sp_addextendedproperty 'MS_Description', N'Order total', \
         'SCHEMA', 'sales', 'TABLE', 'orders', 'COLUMN', 'total'",
    )
    .await;
    ok(
        conn,
        "CREATE TRIGGER sales.orders_audit ON sales.orders AFTER INSERT, UPDATE AS SET NOCOUNT ON",
    )
    .await;
    let sales = ObjectPath::root()
        .child(ObjectKind::Database, db)
        .child(ObjectKind::Schema, "sales");
    let orders = sales.child(ObjectKind::Table, "orders");
    let info = table_info(conn.as_ref(), Dialect::SqlServer, &orders)
        .await
        .expect("structure")
        .expect("a table");
    let cols: Vec<(&str, &str, bool)> = info
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.type_name.as_str(), c.nullable))
        .collect();
    assert_eq!(
        cols,
        [
            ("id", "bigint", false),
            ("customer_id", "int", false),
            ("total", "decimal(12,2)", false),
            ("placed", "datetime2(3)", true),
            ("doubled", "decimal(14,2)", true),
        ]
    );
    assert_eq!(info.primary_key(), ["id"]);
    let fk = info.foreign_key_of("customer_id").expect("fk");
    assert_eq!(fk.ref_table, "customers");
    assert_eq!(fk.ref_schema, None, "same schema");
    assert_eq!(fk.ref_columns, ["id"]);
    assert!(
        info.indexes
            .iter()
            .any(|i| i.name == "ix_orders_placed" && !i.unique)
    );
    assert_eq!(
        info.comments,
        [("total".to_owned(), "Order total".to_owned())]
    );
    assert_eq!(
        info.checks,
        [("ck_total".to_owned(), "([total]>=(0))".to_owned())]
    );
    assert_eq!(
        info.triggers,
        [("orders_audit".to_owned(), "AFTER INSERT, UPDATE".to_owned())]
    );

    let customers = sales.child(ObjectKind::Table, "customers");
    let info = table_info(conn.as_ref(), Dialect::SqlServer, &customers)
        .await
        .expect("structure")
        .expect("a table");
    assert_eq!(
        info.columns[2].default.as_deref(),
        Some("('EU')"),
        "{:?}",
        info.columns
    );
    let incoming = referencing(conn.as_ref(), Dialect::SqlServer, &customers)
        .await
        .expect("incoming");
    assert_eq!(incoming.len(), 1, "{incoming:?}");
    assert_eq!(incoming[0].schema.as_deref(), Some("sales"));
    assert_eq!(incoming[0].table, "orders");
    assert_eq!(incoming[0].columns, ["customer_id"]);
    assert_eq!(incoming[0].ref_columns, ["id"]);
}

async fn cancel(conn: &Arc<dyn Connection>) {
    use std::time::Duration;
    let canceller = conn.canceller().expect("cancel");
    // Cancelling with nothing running does nothing.
    canceller.cancel().await.expect("idle cancel");
    ok(conn, "SELECT 1").await;

    // A statement still working on the server stops; the session is
    // reopened (see ADR 0012), and says so.
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "WAITFOR DELAY '00:00:30'", None).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("stops")
        .expect("task");
    match &result {
        Err(Error::Cancelled) => {}
        Err(Error::Query(m)) if m.contains("cancelled") && m.contains("reopened") => {}
        other => panic!("{other:?}"),
    }
    ok(conn, "SELECT 1").await;

    // Cancelled while rows stream (nobody reads them): the same.
    let (sink, rx) = RowSink::channel(None);
    let task = {
        let conn = conn.clone();
        tokio::spawn(async move {
            conn.execute(
                "SELECT a.object_id FROM sys.all_columns a CROSS JOIN sys.all_columns b",
                sink,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("stops")
        .expect("task");
    drop(rx);
    assert!(result.is_err(), "{result:?}");
    let (_, _, rows) = ok(conn, "SELECT 5").await;
    assert_eq!(rows, vec![vec![Value::Int(5)]]);
}

async fn read_only(url: &str) {
    let conn = connect_to(url, &[(tablecli_core::READ_ONLY_OPTION, "true")])
        .await
        .expect("read-only connection");
    ok(&conn, "SELECT 1").await;
    // The guard the app runs first; the server has no read-only session.
    for sql in [
        "INSERT INTO t VALUES (1)",
        "EXEC sp_who",
        "SELECT * INTO #copy FROM sys.objects",
        "DECLARE @x int",
        "WAITFOR DELAY '00:00:01'",
        "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
    ] {
        assert!(
            tablecli_core::read_only_violation(sql, tablecli_core::Dialect::SqlServer).is_some(),
            "{sql} allowed"
        );
    }
    for sql in ["SELECT [delete], [into] FROM t", "BEGIN TRAN", "USE master"] {
        assert!(
            tablecli_core::read_only_violation(sql, tablecli_core::Dialect::SqlServer).is_none(),
            "{sql} refused"
        );
    }
}

/// The id of the session that runs statements.
async fn spid(conn: &Arc<dyn Connection>) -> i64 {
    let (_, _, rows) = ok(conn, "SELECT CAST(@@SPID AS bigint)").await;
    match rows[0][0] {
        Value::Int(n) => n,
        ref other => panic!("@@SPID: {other:?}"),
    }
}

/// What tells one session from the next (a session id is reused at once).
async fn connection_id(conn: &Arc<dyn Connection>) -> String {
    let (_, _, rows) = ok(
        conn,
        "SELECT CAST(connection_id AS nvarchar(36)) FROM sys.dm_exec_connections \
         WHERE session_id = @@SPID",
    )
    .await;
    rows[0][0].to_string()
}

/// Ends the session `id` from `other` and waits, within a bound, until the
/// server no longer lists it.
async fn kill(other: &Arc<dyn Connection>, id: i64) {
    use std::time::{Duration, Instant};
    ok(other, &format!("KILL {id}")).await;
    let gone = format!("SELECT COUNT(*) FROM sys.dm_exec_sessions WHERE session_id = {id}");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (_, _, rows) = ok(other, &gone).await;
        if rows[0][0] == Value::Int(0) {
            break;
        }
        assert!(Instant::now() < deadline, "session {id} still there");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
}

/// The message of a statement that met a session lost inside a transaction.
fn is_transaction_lost(err: &Error) -> bool {
    let msg = err.to_string();
    matches!(err, Error::TransactionLost(_))
        && (msg.contains("session was lost") || msg.contains("reopened"))
        && msg.contains("rolled back")
}

/// A session ended inside a transaction (`KILL` here; a failover or the
/// network does the same) is reported by the statement that finds out,
/// which isn't run again; nothing of the transaction is committed, and the
/// statement after runs on a new session outside any transaction (26.1).
async fn lost_session(url: &str) {
    use std::time::Duration;
    let conn = connect_to(url, &[]).await.expect("connect");
    let other = connect_to(url, &[]).await.expect("second connection");
    let t = format!("tempdb.dbo.tablecli_lost_{}", std::process::id());
    ok(&other, &format!("DROP TABLE IF EXISTS {t}")).await;
    ok(&other, &format!("CREATE TABLE {t} (n int)")).await;
    let seen = async || ok(&other, &format!("SELECT n FROM {t} ORDER BY n")).await.2;

    ok(&conn, "BEGIN TRANSACTION").await;
    ok(&conn, &format!("INSERT INTO {t} VALUES (1)")).await;
    let before = connection_id(&conn).await;
    kill(&other, spid(&conn).await).await;
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (2)"), None)
        .await
        .expect_err("the transaction is gone");
    assert!(is_transaction_lost(&err), "{err}");
    assert_eq!(conn.transaction_open(), Some(false));
    assert_ne!(connection_id(&conn).await, before, "a new session");
    assert!(seen().await.is_empty(), "nothing of the transaction");
    ok(&conn, &format!("INSERT INTO {t} VALUES (3)")).await;
    assert_eq!(seen().await, vec![vec![Value::Int(3)]], "autocommit again");

    // Lost before `COMMIT`: whether it committed is not known.
    ok(&conn, "BEGIN TRANSACTION").await;
    ok(&conn, &format!("INSERT INTO {t} VALUES (4)")).await;
    kill(&other, spid(&conn).await).await;
    let err = run(&conn, "COMMIT", None)
        .await
        .expect_err("the session is gone");
    assert!(matches!(err, Error::TransactionLost(_)), "{err:?}");
    assert!(err.to_string().contains("not known"), "{err}");
    assert_eq!(seen().await, vec![vec![Value::Int(3)]]);

    // Lost while a statement inside the transaction runs.
    ok(&conn, "BEGIN TRANSACTION").await;
    ok(&conn, &format!("INSERT INTO {t} VALUES (5)")).await;
    let before = spid(&conn).await;
    let waiting = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "WAITFOR DELAY '00:00:30'", None).await })
    };
    let busy = format!(
        "SELECT COUNT(*) FROM sys.dm_exec_requests WHERE session_id = {before} \
         AND wait_type = 'WAITFOR'"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while ok(&other, &busy).await.2[0][0] != Value::Int(1) {
        assert!(
            std::time::Instant::now() < deadline,
            "WAITFOR never started"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    kill(&other, before).await;
    let err = tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("the statement returned")
        .expect("task")
        .expect_err("its session ended");
    assert!(is_transaction_lost(&err), "{err}");
    assert_eq!(seen().await, vec![vec![Value::Int(3)]]);

    // A cancel inside a transaction: either the acknowledgement was read
    // and the transaction is still open, or the session was dropped and
    // the error says the transaction went with it.
    ok(&conn, "BEGIN TRANSACTION").await;
    ok(&conn, &format!("INSERT INTO {t} VALUES (6)")).await;
    let canceller = conn.canceller().expect("cancel");
    let waiting = {
        let conn = conn.clone();
        tokio::spawn(async move { run(&conn, "WAITFOR DELAY '00:00:30'", None).await })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    canceller.cancel().await.expect("cancel");
    let result = tokio::time::timeout(Duration::from_secs(20), waiting)
        .await
        .expect("stops")
        .expect("task");
    match &result {
        Err(Error::Cancelled) => {
            assert_eq!(conn.transaction_open(), Some(true));
            ok(&conn, "ROLLBACK").await;
        }
        Err(e @ Error::TransactionLost(_)) => {
            assert!(is_transaction_lost(e), "{e}");
            assert_eq!(conn.transaction_open(), Some(false));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(seen().await, vec![vec![Value::Int(3)]]);

    // Outside a transaction the session is replaced without a word: the
    // statement that meets the closed one fails with its own error, and
    // the next runs on a new session.
    let before = connection_id(&conn).await;
    kill(&other, spid(&conn).await).await;
    let err = run(&conn, &format!("INSERT INTO {t} VALUES (7)"), None)
        .await
        .expect_err("met the closed session");
    assert!(matches!(err, Error::Query(_)), "{err:?}");
    ok(&conn, &format!("INSERT INTO {t} VALUES (8)")).await;
    assert_ne!(connection_id(&conn).await, before);
    assert_eq!(seen().await, vec![vec![Value::Int(3)], vec![Value::Int(8)]]);
    ok(&other, &format!("DROP TABLE {t}")).await;
}

/// Requests the server has read from the session `conn` runs on, as seen
/// from `other`: one per batch the adapter sends.
async fn requests(other: &Arc<dyn Connection>, connection: &str) -> i64 {
    let (_, _, rows) = ok(
        other,
        &format!(
            "SELECT CAST(num_reads AS bigint) FROM sys.dm_exec_connections \
             WHERE connection_id = '{connection}'"
        ),
    )
    .await;
    match rows.first().and_then(|r| r.first()) {
        Some(Value::Int(n)) => *n,
        other => panic!("num_reads: {other:?}"),
    }
}

/// How many batches the adapter sends for `sql` on `conn`.
async fn batches_for(conn: &Arc<dyn Connection>, other: &Arc<dyn Connection>, sql: &str) -> i64 {
    let connection = connection_id(conn).await;
    let before = requests(other, &connection).await;
    run(conn, sql, None)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    requests(other, &connection).await - before
}

/// A successful plain read is not followed by the `@@TRANCOUNT` question:
/// it costs one round trip, and `@@ROWCOUNT` in the next statement is the
/// read's. Whatever may change the transaction is still asked, and so is
/// a session whose `IMPLICIT_TRANSACTIONS` isn't known (26.2).
async fn plain_reads(url: &str) {
    let conn = connect_to(url, &[]).await.expect("connect");
    let other = connect_to(url, &[]).await.expect("second connection");
    let t = format!("tempdb.dbo.tablecli_reads_{}", std::process::id());
    ok(&other, &format!("DROP TABLE IF EXISTS {t}")).await;
    ok(&other, &format!("CREATE TABLE {t} (n int)")).await;
    ok(&other, &format!("INSERT INTO {t} VALUES (1), (2), (3)")).await;
    let read = format!("SELECT n FROM {t}");
    // The setting was learned when the session was opened: its first
    // statement is a read like any other.
    ok(&conn, &read).await;
    let (_, _, rows) = ok(&conn, "SELECT @@ROWCOUNT").await;
    assert_eq!(rows, vec![vec![Value::Int(3)]], "the read's row count");
    assert_eq!(batches_for(&conn, &other, &read).await, 1, "one round trip");
    assert_eq!(
        batches_for(&conn, &other, "with c as (select 1 as n) select n from c").await,
        1
    );
    assert_eq!(conn.transaction_open(), Some(false));

    // Asked: what may change the transaction, or isn't a read.
    for sql in [
        "with c as (select 1 as n) select n into #x from c",
        "SELECT 1 EXEC('SELECT 2')",
        &format!("UPDATE {t} SET n = n WHERE 1 = 0"),
        "DECLARE @a int = 1 SELECT @a",
        "select 1 begin transaction",
    ] {
        assert_eq!(batches_for(&conn, &other, sql).await, 2, "{sql}");
    }
    assert_eq!(
        conn.transaction_open(),
        Some(true),
        "select 1 begin transaction"
    );
    assert_eq!(batches_for(&conn, &other, &read).await, 1);
    ok(&conn, "COMMIT").await;
    assert_eq!(conn.transaction_open(), Some(false));

    // Implicit transactions: a read opens one, so reads are asked.
    ok(&conn, "SET IMPLICIT_TRANSACTIONS ON").await;
    assert_eq!(batches_for(&conn, &other, &read).await, 2);
    assert_eq!(conn.transaction_open(), Some(true), "the read opened one");
    ok(&conn, "SET IMPLICIT_TRANSACTIONS OFF").await;
    ok(&conn, "COMMIT").await;
    assert_eq!(conn.transaction_open(), Some(false));
    assert_eq!(batches_for(&conn, &other, &read).await, 1, "skipped again");

    // A procedure's SET is undone when it returns.
    let proc = format!("dbo.tablecli_implicit_{}", std::process::id());
    ok(&other, &format!("DROP PROCEDURE IF EXISTS {proc}")).await;
    ok(
        &other,
        &format!("CREATE PROCEDURE {proc} AS SET IMPLICIT_TRANSACTIONS ON"),
    )
    .await;
    ok(&conn, &format!("EXEC {proc}")).await;
    let (_, _, rows) = ok(&conn, "SELECT @@OPTIONS & 2").await;
    assert_eq!(rows, vec![vec![Value::Int(0)]], "restored on return");
    ok(&conn, &read).await;
    assert_eq!(conn.transaction_open(), Some(false));
    ok(&other, &format!("DROP PROCEDURE {proc}")).await;

    // A session opened again learns its setting as it is opened.
    kill(&other, spid(&conn).await).await;
    run(&conn, "SELECT 1", None)
        .await
        .expect_err("met the closed session");
    ok(&conn, &read).await;
    let (_, _, rows) = ok(&conn, "SELECT @@ROWCOUNT").await;
    assert_eq!(rows, vec![vec![Value::Int(3)]], "its first read too");
    assert_eq!(batches_for(&conn, &other, &read).await, 1);

    // A plan with actual counts runs the statement: the state follows.
    let plan = conn.plan("BEGIN TRANSACTION", true).await.expect("plan");
    assert!(plan.is_some());
    assert_eq!(
        conn.transaction_open(),
        Some(true),
        "the plan's statement ran"
    );
    ok(&conn, "ROLLBACK").await;
    assert_eq!(conn.transaction_open(), Some(false));
    ok(&other, &format!("DROP TABLE {t}")).await;
}

/// Keys across two schemas that each hold `customers`, `orders` and
/// `products`: a key into the other schema, a key of two columns declared
/// in another order than the primary key it references, and the
/// same-named tables that reference one table told apart by their schema.
async fn keys_across_schemas(conn: &Arc<dyn Connection>, db: &str) {
    use tablecli_core::{Dialect, IncomingKey, referencing, table_info};
    for sql in [
        "CREATE SCHEMA kcrm",
        "CREATE SCHEMA ksales",
        "CREATE TABLE kcrm.customers (id int PRIMARY KEY, name nvarchar(50))",
        "CREATE TABLE ksales.customers (id int PRIMARY KEY, name nvarchar(50))",
        "CREATE TABLE kcrm.products (region varchar(8) NOT NULL, sku varchar(8) NOT NULL, \
         name nvarchar(50), PRIMARY KEY (region, sku), UNIQUE (sku, region))",
        "CREATE TABLE ksales.products (region varchar(8) NOT NULL, sku varchar(8) NOT NULL, \
         name nvarchar(50), PRIMARY KEY (region, sku))",
        "CREATE TABLE kcrm.orders (id int PRIMARY KEY, \
         customer_id int REFERENCES kcrm.customers (id))",
        "CREATE TABLE ksales.orders (id int PRIMARY KEY, \
         customer_id int REFERENCES kcrm.customers (id))",
        "CREATE TABLE ksales.order_lines (order_id int NOT NULL, line int NOT NULL, \
         sku varchar(8), region varchar(8), PRIMARY KEY (order_id, line), \
         CONSTRAINT lines_order FOREIGN KEY (order_id) REFERENCES ksales.orders (id), \
         CONSTRAINT lines_product FOREIGN KEY (sku, region) \
         REFERENCES kcrm.products (sku, region))",
    ] {
        ok(conn, sql).await;
    }
    let table = |schema: &str, name: &str| {
        ObjectPath::root()
            .child(ObjectKind::Database, db)
            .child(ObjectKind::Schema, schema)
            .child(ObjectKind::Table, name)
    };
    let keys = async |schema: &str, name: &str| -> Vec<String> {
        table_info(conn.as_ref(), Dialect::SqlServer, &table(schema, name))
            .await
            .expect("structure")
            .expect("a table")
            .foreign_keys
            .iter()
            .map(|k| {
                let schema = k
                    .ref_schema
                    .as_ref()
                    .map_or(String::new(), |s| format!("{s}."));
                format!(
                    "({}) -> {schema}{}({})",
                    k.columns.join(", "),
                    k.ref_table,
                    k.ref_columns.join(", ")
                )
            })
            .collect()
    };
    assert_eq!(
        keys("ksales", "order_lines").await,
        [
            "(order_id) -> orders(id)",
            "(sku, region) -> kcrm.products(sku, region)",
        ]
    );
    assert_eq!(
        keys("ksales", "orders").await,
        ["(customer_id) -> kcrm.customers(id)"]
    );
    assert_eq!(
        keys("kcrm", "orders").await,
        ["(customer_id) -> customers(id)"]
    );

    let incoming = async |schema: &str, name: &str| -> Vec<IncomingKey> {
        referencing(conn.as_ref(), Dialect::SqlServer, &table(schema, name))
            .await
            .expect("incoming")
    };
    let key = |schema: &str, table: &str, columns: &[&str], refs: &[&str]| IncomingKey {
        schema: Some(schema.to_owned()),
        table: table.to_owned(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        ref_columns: refs.iter().map(|c| (*c).to_owned()).collect(),
    };
    assert_eq!(
        incoming("kcrm", "customers").await,
        [
            key("kcrm", "orders", &["customer_id"], &["id"]),
            key("ksales", "orders", &["customer_id"], &["id"]),
        ]
    );
    assert_eq!(incoming("ksales", "customers").await, []);
    assert_eq!(
        incoming("kcrm", "products").await,
        [key(
            "ksales",
            "order_lines",
            &["sku", "region"],
            &["sku", "region"]
        )]
    );
}
