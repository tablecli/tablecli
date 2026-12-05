//! Following a key (`o`) and opening the rows that reference a row (`O`)
//! end to end: the real `App`, driven by key events, on tables with keys
//! of two columns and, on Postgres, tables of the same name in two
//! schemas. Each test checks the statement that was run and the rows that
//! came back.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tablecli_core::{ObjectKind, ObjectPath};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::{App, Msg, Overlay};
use crate::test_support::settle;

fn press(app: &mut App, code: KeyCode) {
    app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
}

/// Moves the cursor of the shown result to the first row whose values
/// (as shown) start with `row`, in `column`, with `j` and `l`.
fn select(app: &mut App, row: &[&str], column: &str) {
    let results = app.tabs[app.tab].results();
    let shown = results.shown_rows();
    let r = shown
        .iter()
        .position(|values| {
            row.iter()
                .zip(values.iter())
                .all(|(want, got)| *want == got.to_string())
        })
        .unwrap_or_else(|| panic!("no row {row:?} in {shown:?}"));
    let c = results
        .columns()
        .iter()
        .position(|c| c.name == column)
        .unwrap_or_else(|| panic!("no column {column}"));
    let results = app.tabs[app.tab].results_mut();
    results.first_row();
    results.first_col();
    for _ in 0..r {
        press(app, KeyCode::Char('j'));
    }
    for _ in 0..c {
        press(app, KeyCode::Char('l'));
    }
    let results = app.tabs[app.tab].results();
    assert_eq!(
        results.selected_column().map(|c| c.name.as_str()),
        Some(column)
    );
}

/// The statement the shown result came from, and its rows as text.
fn shown(app: &App) -> (String, Vec<Vec<String>>) {
    let results = app.tabs[app.tab].results();
    let rows = results
        .shown_rows()
        .iter()
        .map(|r| r.iter().map(ToString::to_string).collect())
        .collect();
    (results.sql.trim().to_owned(), rows)
}

/// The labels of the list `O` opened.
fn reference_labels(app: &App) -> Vec<String> {
    let Some(Overlay::References { items, .. }) = &app.overlay else {
        panic!("a list: {:?} {:?}", app.overlay, app.status);
    };
    items.iter().map(|i| i.label.clone()).collect()
}

async fn open(app: &mut App, rx: &mut UnboundedReceiver<Msg>, path: ObjectPath) -> usize {
    let session = app.active.expect("connected");
    let name = path.relation().expect("a table").name.clone();
    app.open_path_in_tab(session, path, name);
    settle(app, rx).await;
    app.tab
}

/// SQLite: a key of two columns declared in another order than the
/// primary key it references, and the same key written without columns.
#[cfg(feature = "sqlite")]
#[tokio::test]
async fn sqlite_keys_of_two_columns() {
    use tablecli_core::{ConnectConfig, RowSink};
    let dir = std::env::temp_dir().join(format!(
        "tablecli-jump-{}-{}",
        std::process::id(),
        tablecli_store::new_profile_id()
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("j.db");
    let adapter = crate::registry::by_id("sqlite").expect("sqlite");
    let parsed = adapter
        .parse_target(&file.display().to_string())
        .expect("target");
    {
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let config =
            ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
        let conn = adapter.connect(config).await.expect("connect");
        for sql in [
            // Columns in one order, the primary key in the other.
            "create table products(sku text, region text, name text, primary key(region, sku))",
            "create table order_lines(id integer primary key, sku text, region text, qty int, \
             foreign key (sku, region) references products(sku, region))",
            "create table returns(id integer primary key, region text, sku text, \
             foreign key (region, sku) references products)",
            // Two products share sku A, two share region eu.
            "insert into products values ('A', 'eu', 'eu A'), ('A', 'us', 'us A'), \
             ('B', 'eu', 'eu B')",
            "insert into order_lines values (1, 'A', 'us', 3), (2, 'B', 'eu', 1), \
             (3, null, 'eu', 1), (4, 'A', 'eu', 2)",
            "insert into returns values (7, 'us', 'A'), (8, 'eu', 'A')",
        ] {
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        conn.close().await.expect("close");
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        None,
        std::sync::Arc::new(tablecli_store::MemoryStore::default()),
    );
    app.init_connections(Some(crate::connections::StartTarget::Adhoc(
        adapter, parsed,
    )));
    settle(&mut app, &mut rx).await;
    app.dismiss_overlays();
    let main = ObjectPath::root().child(ObjectKind::Database, "main");

    // `o` on either column of the key: both columns, by name.
    let lines = open(
        &mut app,
        &mut rx,
        main.child(ObjectKind::Table, "order_lines"),
    )
    .await;
    let marks = app.column_marks();
    assert_eq!(marks[1].as_deref(), Some("→ products"), "{marks:?}");
    assert_eq!(marks[2].as_deref(), Some("→ products"), "{marks:?}");
    select(&mut app, &["1"], "region");
    press(&mut app, KeyCode::Char('o'));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[app.tab].name, "products");
    assert_eq!(
        shown(&app),
        (
            "SELECT * FROM \"main\".\"products\" WHERE \"sku\" = 'A' AND \"region\" = 'us'".into(),
            vec![vec!["A".into(), "us".into(), "us A".into()]]
        )
    );
    // One column of the key NULL: nothing opens.
    app.tab = lines;
    select(&mut app, &["3"], "sku");
    let tabs = app.tabs.len();
    press(&mut app, KeyCode::Char('o'));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs.len(), tabs, "{:?}", app.status);

    // `REFERENCES products` without columns: its primary key, in key order.
    let returns = open(&mut app, &mut rx, main.child(ObjectKind::Table, "returns")).await;
    select(&mut app, &["8"], "sku");
    press(&mut app, KeyCode::Char('o'));
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            "SELECT * FROM \"main\".\"products\" WHERE \"region\" = 'eu' AND \"sku\" = 'A'".into(),
            vec![vec!["A".into(), "eu".into(), "eu A".into()]]
        )
    );
    assert!(returns < app.tab);

    // `O` on a product: both tables, each with both columns.
    open(&mut app, &mut rx, main.child(ObjectKind::Table, "products")).await;
    select(&mut app, &["A", "us"], "name");
    let products = app.tab;
    press(&mut app, KeyCode::Char('O'));
    settle(&mut app, &mut rx).await;
    assert_eq!(
        reference_labels(&app),
        ["order_lines.sku, region", "returns.region, sku"]
    );
    press(&mut app, KeyCode::Enter);
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            "SELECT * FROM \"main\".\"order_lines\" WHERE \"sku\" = 'A' AND \"region\" = 'us'"
                .into(),
            vec![vec!["1".into(), "A".into(), "us".into(), "3".into()]]
        )
    );
    app.tab = products;
    press(&mut app, KeyCode::Char('O'));
    settle(&mut app, &mut rx).await;
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            "SELECT * FROM \"main\".\"returns\" WHERE \"region\" = 'us' AND \"sku\" = 'A'".into(),
            vec![vec!["7".into(), "us".into(), "A".into()]]
        )
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Postgres: two schemas that each hold `customers`, `orders` and
/// `products`; keys from one to the other, one of two columns declared
/// in another order than the primary key it references.
#[cfg(feature = "postgres")]
#[tokio::test]
async fn postgres_keys_across_schemas() {
    use tablecli_core::RowSink;
    let Some((db, conn)) = crate::testdb::postgres().await else {
        return;
    };
    let c = format!("tablecli_jump_crm_{}", std::process::id());
    let s = format!("tablecli_jump_sales_{}", std::process::id());
    for sql in [
        format!("drop schema if exists {s} cascade"),
        format!("drop schema if exists {c} cascade"),
        format!("create schema {c}"),
        format!("create schema {s}"),
        format!("create table {c}.customers(id int primary key, name text)"),
        format!("create table {s}.customers(id int primary key, name text)"),
        format!(
            "create table {c}.products(region text, sku text, name text, primary key(region, sku))"
        ),
        format!(
            "create table {s}.products(region text, sku text, name text, primary key(region, sku))"
        ),
        format!(
            "create table {s}.orders(id int primary key, \
             customer_id int references {c}.customers(id), note text)"
        ),
        format!(
            "create table {c}.orders(id int primary key, \
             customer_id int references {c}.customers(id), note text)"
        ),
        format!(
            "create table {s}.order_lines(order_id int references {s}.orders(id), line int, \
             sku text, region text, qty int, primary key(order_id, line), \
             foreign key (sku, region) references {c}.products(sku, region))"
        ),
        format!("insert into {c}.customers values (1, 'crm one'), (2, 'crm two')"),
        format!("insert into {s}.customers values (1, 'sales one'), (2, 'sales two')"),
        format!(
            "insert into {c}.products values ('eu', 'A', 'crm eu A'), ('us', 'A', 'crm us A'), \
             ('eu', 'B', 'crm eu B')"
        ),
        format!(
            "insert into {s}.products values ('eu', 'A', 'sales eu A'), \
             ('us', 'A', 'sales us A'), ('eu', 'B', 'sales eu B')"
        ),
        format!("insert into {s}.orders values (10, 2, 'sales order'), (11, null, 'none')"),
        format!("insert into {c}.orders values (20, 2, 'crm order')"),
        format!(
            "insert into {s}.order_lines values (10, 1, 'A', 'us', 3), (10, 2, 'B', 'eu', 1), \
             (10, 3, null, 'eu', 1)"
        ),
    ] {
        let (sink, _rx) = RowSink::channel(None);
        conn.execute(&sql, sink).await.expect(&sql);
    }

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        tx,
        None,
        None,
        std::sync::Arc::new(tablecli_store::MemoryStore::default()),
    );
    let adapter = crate::registry::by_id("postgres").expect("postgres");
    let parsed = adapter.parse_target(&db.url).expect("target");
    app.init_connections(Some(crate::connections::StartTarget::Adhoc(
        adapter, parsed,
    )));
    settle(&mut app, &mut rx).await;
    app.dismiss_overlays();
    let table = |schema: &str, name: &str| {
        ObjectPath::root()
            .child(ObjectKind::Schema, schema)
            .child(ObjectKind::Table, name)
    };

    // A key of two columns into the other schema, where a `products` of
    // other rows sits beside the table.
    let lines = open(&mut app, &mut rx, table(&s, "order_lines")).await;
    let marks = app.column_marks();
    assert_eq!(marks[0].as_deref(), Some("→ orders"), "{marks:?}");
    let products_mark = format!("→ {c}.products");
    assert_eq!(marks[2].as_deref(), Some(products_mark.as_str()));
    assert_eq!(marks[3].as_deref(), Some(products_mark.as_str()));
    select(&mut app, &["10", "1"], "region");
    press(&mut app, KeyCode::Char('o'));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs[app.tab].name, "products");
    assert_eq!(
        shown(&app),
        (
            format!("SELECT * FROM \"{c}\".\"products\" WHERE \"sku\" = 'A' AND \"region\" = 'us'"),
            vec![vec!["us".into(), "A".into(), "crm us A".into()]]
        )
    );
    // One column of the key NULL: nothing opens.
    app.tab = lines;
    select(&mut app, &["10", "3"], "region");
    let tabs = app.tabs.len();
    press(&mut app, KeyCode::Char('o'));
    settle(&mut app, &mut rx).await;
    assert_eq!(app.tabs.len(), tabs, "{:?}", app.status);

    // A key into the other schema, with a `customers` beside the table.
    open(&mut app, &mut rx, table(&s, "orders")).await;
    let marks = app.column_marks();
    assert_eq!(
        marks[1].as_deref(),
        Some(format!("→ {c}.customers").as_str()),
        "{marks:?}"
    );
    select(&mut app, &["10"], "customer_id");
    press(&mut app, KeyCode::Char('o'));
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            format!("SELECT * FROM \"{c}\".\"customers\" WHERE \"id\" = 2"),
            vec![vec!["2".into(), "crm two".into()]]
        )
    );

    // `O`: the two `orders` tables, told apart, each opening its own.
    let customers = open(&mut app, &mut rx, table(&c, "customers")).await;
    select(&mut app, &["2"], "name");
    press(&mut app, KeyCode::Char('O'));
    settle(&mut app, &mut rx).await;
    assert_eq!(
        reference_labels(&app),
        [
            "orders.customer_id".to_owned(),
            format!("{s}.orders.customer_id")
        ]
    );
    press(&mut app, KeyCode::Enter);
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            format!("SELECT * FROM \"{c}\".\"orders\" WHERE \"customer_id\" = 2"),
            vec![vec!["20".into(), "2".into(), "crm order".into()]]
        )
    );
    app.tab = customers;
    press(&mut app, KeyCode::Char('O'));
    settle(&mut app, &mut rx).await;
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            format!("SELECT * FROM \"{s}\".\"orders\" WHERE \"customer_id\" = 2"),
            vec![vec!["10".into(), "2".into(), "sales order".into()]]
        )
    );

    // `O` on a product: the lines with both columns of its key, not those
    // that share one.
    open(&mut app, &mut rx, table(&c, "products")).await;
    select(&mut app, &["us", "A"], "name");
    press(&mut app, KeyCode::Char('O'));
    settle(&mut app, &mut rx).await;
    assert_eq!(
        shown(&app),
        (
            format!(
                "SELECT * FROM \"{s}\".\"order_lines\" WHERE \"sku\" = 'A' AND \"region\" = 'us'"
            ),
            vec![vec![
                "10".into(),
                "1".into(),
                "A".into(),
                "us".into(),
                "3".into()
            ]]
        )
    );

    for sql in [
        format!("drop schema {s} cascade"),
        format!("drop schema {c} cascade"),
    ] {
        let (sink, _rx) = RowSink::channel(None);
        conn.execute(&sql, sink).await.expect(&sql);
    }
}
