//! Plans no server should send, for every reader: another database's
//! plan, an empty one, a list where an object should be, one cut short;
//! names and conditions carrying escape sequences; a plan of 5,000 steps
//! and one 500 levels deep. Each is an error message, the text as it came
//! or a tree, never a panic, a stack overflow or a hang.

use tablecli_core::{Dialect, Value};

use super::{mariadb_text, plan_text, showplan, tree_text};

/// The stack of a tokio worker thread, where plans are read.
const WORKER_STACK: usize = 2 * 1024 * 1024;

/// Runs `f` on a thread with a worker's stack: a recursion too deep for
/// it aborts the test run.
fn on_worker_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(WORKER_STACK)
        .spawn(f)
        .expect("a thread")
        .join()
        .expect("no panic")
}

fn postgres(json: &str, analyze: bool) -> Result<String, String> {
    plan_text(Dialect::Postgres, &[vec![Value::text(json)]], analyze)
}

fn sqlite_row(id: i64, parent: i64, detail: &str) -> Vec<Value> {
    vec![
        Value::Int(id),
        Value::Int(parent),
        Value::Int(0),
        Value::text(detail),
    ]
}

fn showplan_text(xml: &str, analyze: bool) -> Result<String, String> {
    showplan::nodes(&[xml.to_owned()], analyze).map(|n| tree_text(&n))
}

const PG_PLAN: &str = include_str!("postgres_plans/19-join3-analyzed.json");
const SQLSERVER_PLAN: &str = include_str!("sqlserver_plans/2022-join-actual.xml");
const MARIADB_PLAN: &str = include_str!("mariadb_plans/13.1-join3-analyzed.json");
const MYSQL_PLAN: &str = include_str!("mysql_plans/8.4-joinsort-analyzed.txt");

/// The first half of `text`, cut on a character boundary.
fn half(text: &str) -> &str {
    let mut at = text.len() / 2;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    &text[..at]
}

#[test]
fn postgres_plans_of_another_shape_are_errors() {
    for json in [
        MYSQL_PLAN,
        SQLSERVER_PLAN,
        MARIADB_PLAN,
        "",
        "[]",
        "{}",
        r#"[{"Plan": []}]"#,
        r#"[{"Plan": "Seq Scan"}]"#,
        r#"{"Plan": {"Node Type": "Seq Scan"}}"#,
        half(PG_PLAN),
    ] {
        for analyze in [false, true] {
            assert!(postgres(json, analyze).is_err(), "{json}");
        }
    }
    assert_eq!(
        plan_text(Dialect::Postgres, &[], false),
        Err("no plan".into())
    );
    assert_eq!(
        plan_text(Dialect::Postgres, &[vec![]], false),
        Err("no plan".into())
    );
    // A step whose fields are of the wrong kind, and a list of steps
    // holding things that aren't steps: what can be read is drawn.
    let json = r#"[{"Plan": {"Node Type": 5, "Total Cost": "x", "Actual Loops": "y",
        "Plans": [1, "two", null, [], {"Node Type": "Seq Scan", "Relation Name": "t",
        "Total Cost": 3, "Plan Rows": 2, "Actual Total Time": 1, "Actual Rows": 2,
        "Actual Loops": 1}]}}]"#;
    assert_eq!(
        postgres(json, false).expect("a plan"),
        "?  (cost 0.0)\n└─ Seq Scan on t  (cost 3.0 · ~2 rows)  ◀ most work"
    );
    assert_eq!(
        postgres(json, true).expect("a plan"),
        "?  (0.00 ms)\n└─ Seq Scan on t  (1.00 ms · 2 rows)  ◀ most work"
    );
}

#[test]
fn sqlite_rows_of_another_shape_are_errors() {
    let text = |v: &str| vec![Value::text(v)];
    for rows in [
        vec![text(MYSQL_PLAN)],
        vec![text("SCAN t")],
        vec![vec![Value::Int(1), Value::Int(0), Value::Int(0)]],
        vec![vec![
            Value::text("a"),
            Value::Int(0),
            Value::Int(0),
            Value::text("SCAN t"),
        ]],
        vec![vec![]],
    ] {
        assert_eq!(
            plan_text(Dialect::Sqlite, &rows, false),
            Err("not a SQLite query plan".into()),
            "{rows:?}"
        );
    }
    assert_eq!(
        plan_text(Dialect::Sqlite, &[], false),
        Err("no plan".into())
    );
    // Ids as text (some drivers): read.
    let rows = [vec![
        Value::text("2"),
        Value::text("0"),
        Value::Int(0),
        Value::text("SCAN t"),
    ]];
    assert_eq!(
        plan_text(Dialect::Sqlite, &rows, false),
        Ok("SCAN t".into())
    );
    // A step that is its own parent, or its parent's parent: drawn once,
    // no endless tree. Steps whose parent isn't there aren't drawn.
    let rows = [
        sqlite_row(0, 0, "ZERO"),
        sqlite_row(2, 0, "SCAN a"),
        sqlite_row(3, 3, "SELF"),
        sqlite_row(4, 2, "UNDER a"),
        sqlite_row(2, 4, "LOOP"),
        sqlite_row(9, 7, "ORPHAN"),
    ];
    assert_eq!(
        plan_text(Dialect::Sqlite, &rows, false),
        Ok("SCAN a\n└─ UNDER a".into())
    );
}

#[test]
fn showplans_of_another_shape_are_errors() {
    for xml in [
        PG_PLAN,
        MYSQL_PLAN,
        "",
        "<ShowPlanXML/>",
        "<ShowPlanXML><BatchSequence/></ShowPlanXML>",
        half(SQLSERVER_PLAN),
        "<a><b></a>",
        "<a x=\"1></a>",
    ] {
        for analyze in [false, true] {
            assert!(showplan_text(xml, analyze).is_err(), "{xml}");
        }
    }
    // Figures that aren't numbers: the operator, without them.
    let xml = r#"<ShowPlanXML><RelOp PhysicalOp="Scan" EstimatedTotalSubtreeCost="x"
        EstimateRows="y"><RunTimeInformation><RunTimeCountersPerThread ActualRows="z"
        ActualElapsedms="-"/></RunTimeInformation></RelOp></ShowPlanXML>"#;
    assert_eq!(showplan_text(xml, false), Ok("Scan  (cost 0)".into()));
    assert_eq!(
        showplan_text(xml, true),
        Ok("Scan  (0 rows · cost 0)".into())
    );
}

#[test]
fn mariadb_plans_cut_short_are_shown_as_they_came() {
    let cut = half(MARIADB_PLAN);
    for analyze in [false, true] {
        assert_eq!(mariadb_text(cut, analyze), cut);
        assert_eq!(mariadb_text(PG_PLAN, analyze), {
            let v: serde_json::Value = serde_json::from_str(PG_PLAN).expect("JSON");
            serde_json::to_string_pretty(&v).expect("JSON")
        });
    }
}

/// Plans shown as they come (MySQL, DuckDB, ClickHouse): whatever the
/// rows hold, the last column of each, one a line.
#[test]
fn plans_shown_as_they_come_take_any_rows() {
    for dialect in [Dialect::MySql, Dialect::DuckDb, Dialect::ClickHouse] {
        assert_eq!(plan_text(dialect, &[], false), Ok(String::new()));
        let rows = [
            vec![],
            vec![Value::Int(1), Value::text("a")],
            vec![Value::Null],
        ];
        assert_eq!(plan_text(dialect, &rows, true), Ok("a\nNULL".into()));
    }
}

/// Every tree reader: names and conditions with escape sequences and
/// line breaks are drawn as text, one line a step.
#[test]
fn escape_sequences_in_plans_are_drawn_as_text() {
    const NASTY: &str = "a\u{1b}]0;owned\u{7}b\u{1b}[2Jc\nd\re\u{9b}31m";
    let escaped = serde_json::to_string(NASTY).expect("JSON");
    let json = format!(
        r#"[{{"Plan": {{"Node Type": {escaped}, "Relation Name": {escaped}, "Alias": "x",
        "Filter": {escaped}, "Total Cost": 2, "Plans": [{{"Node Type": "Seq Scan",
        "Index Cond": [{escaped}], "Total Cost": 1}}]}}}}]"#
    );
    let pg = postgres(&json, false).expect("a plan");
    let sqlite = plan_text(
        Dialect::Sqlite,
        &[sqlite_row(1, 0, NASTY), sqlite_row(2, 1, NASTY)],
        false,
    )
    .expect("a plan");
    let xml_text = NASTY
        .chars()
        .map(|c| format!("&#{};", u32::from(c)))
        .collect::<String>();
    let xml = format!(
        r#"<ShowPlanXML><RelOp PhysicalOp="{xml_text}" EstimatedTotalSubtreeCost="2">
        <IndexScan><Object Table="{xml_text}"/><Predicate><ScalarOperator ScalarString="{xml_text}"/>
        </Predicate></IndexScan><RelOp PhysicalOp="Scan" EstimatedTotalSubtreeCost="1"/>
        </RelOp></ShowPlanXML>"#
    );
    let sqlserver = showplan_text(&xml, false).expect("a plan");
    for text in [pg, sqlite, sqlserver] {
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert!(text.contains("a�]0;owned�b�[2Jc↵d↵e�31m"), "{text}");
    }
}

/// A plan of 5,000 steps under one, as a tree with one marked.
#[test]
fn a_plan_of_five_thousand_steps_draws() {
    let steps = 5_000;
    let check = |text: &str| {
        assert_eq!(text.lines().count(), steps + 1, "{}", half(text));
        assert_eq!(text.matches("◀ most work").count(), 1);
        assert!(text.lines().last().is_some_and(|l| l.starts_with("└─ ")));
    };
    let children: Vec<String> = (0..steps)
        .map(|i| {
            format!(r#"{{"Node Type": "Seq Scan", "Relation Name": "t{i}", "Total Cost": {i}}}"#)
        })
        .collect();
    let json = format!(
        r#"[{{"Plan": {{"Node Type": "Append", "Total Cost": 1, "Plans": [{}]}}}}]"#,
        children.join(",")
    );
    check(&on_worker_stack(move || postgres(&json, false)).expect("a plan"));
    let rows: Vec<Vec<Value>> = (1..=steps as i64)
        .map(|i| sqlite_row(i, 0, &format!("SCAN t{i}")))
        .collect();
    let text = on_worker_stack(move || plan_text(Dialect::Sqlite, &rows, false)).expect("a plan");
    assert_eq!(text.lines().count(), steps);
    let tables: Vec<String> = (0..steps)
        .map(|i| format!(r#"{{"table": {{"table_name": "t{i}", "access_type": "ALL", "rows": {i}, "loops": 1}}}}"#))
        .collect();
    let json = format!(
        r#"{{"query_block": {{"select_id": 1, "nested_loop": [{}]}}}}"#,
        tables.join(",")
    );
    let text = on_worker_stack(move || mariadb_text(&json, false));
    assert_eq!(text.lines().count(), steps + 2, "{}", half(&text));
    assert_eq!(text.matches("◀ most work").count(), 1);
    let ops: String = (0..steps)
        .map(|i| format!(r#"<RelOp PhysicalOp="Scan" EstimatedTotalSubtreeCost="{i}"/>"#))
        .collect();
    let xml = format!(
        r#"<ShowPlanXML><RelOp PhysicalOp="Concatenation" EstimatedTotalSubtreeCost="99999">{ops}</RelOp></ShowPlanXML>"#
    );
    check(&on_worker_stack(move || showplan_text(&xml, false)).expect("a plan"));
}

/// A plan 500 levels deep: drawn where the reader allows that depth, an
/// error (or the text as it came) where its format can't be read that
/// deep; never a stack overflow. Deeper than the readers allow: refused.
#[test]
fn a_plan_five_hundred_levels_deep_draws_or_is_refused() {
    let depth = 500;
    // The last step, indented under all the others.
    let check = |text: &str| {
        assert_eq!(text.lines().count(), depth, "{}", half(text));
        let last = text.lines().last().unwrap_or_default();
        assert!(
            last.starts_with(&format!("{}└─ ", "   ".repeat(depth - 2))),
            "{last}"
        );
        assert_eq!(text.matches("◀ most work").count(), 1);
    };
    let rows: Vec<Vec<Value>> = (1..=depth as i64)
        .map(|i| sqlite_row(i, i - 1, "SCAN t"))
        .collect();
    let text = on_worker_stack(move || plan_text(Dialect::Sqlite, &rows, false)).expect("a plan");
    // SQLite gives no figures: nothing is marked.
    assert_eq!(text.lines().count(), depth);
    assert!(text.ends_with(&format!("{}└─ SCAN t", "   ".repeat(depth - 2))));
    let open = (0..depth)
        .map(|i| {
            format!(
                r#"<RelOp PhysicalOp="Filter" EstimatedTotalSubtreeCost="{}"><Filter>"#,
                depth * 2 - i
            )
        })
        .collect::<String>();
    let xml = format!(
        "<ShowPlanXML><BatchSequence><Batch><Statements><StmtSimple StatementType=\"SELECT\">\
         <QueryPlan>{open}{}</QueryPlan></StmtSimple></Statements></Batch></BatchSequence>\
         </ShowPlanXML>",
        "</Filter></RelOp>".repeat(depth)
    );
    check(&on_worker_stack(move || showplan_text(&xml, false)).expect("a plan"));
    // JSON is read no deeper than 128 levels.
    let json = format!(
        r#"[{{"Plan": {}{{"Node Type": "Result"}}{}}}]"#,
        r#"{"Node Type": "Limit", "Plans": ["#.repeat(depth),
        "]}".repeat(depth)
    );
    assert!(on_worker_stack(move || postgres(&json, false)).is_err());
    let json = format!(
        r#"{{"query_block": {}1{}}}"#,
        r#"{"materialized": {"query_block": "#.repeat(depth),
        "}}".repeat(depth)
    );
    let shown = json.clone();
    assert_eq!(on_worker_stack(move || mariadb_text(&json, false)), shown);
    // As deep as the readers draw, on a worker's stack.
    let rows: Vec<Vec<Value>> = (1..=1_000)
        .map(|i| sqlite_row(i, i - 1, "SCAN t"))
        .collect();
    let text = on_worker_stack(move || plan_text(Dialect::Sqlite, &rows, false));
    assert_eq!(text.map(|t| t.lines().count()), Ok(1_000));
    let nested = |ops: usize| {
        format!(
            "<ShowPlanXML>{}{}</ShowPlanXML>",
            r#"<RelOp PhysicalOp="Filter"><Filter>"#.repeat(ops),
            "</Filter></RelOp>".repeat(ops)
        )
    };
    let xml = nested(607);
    let text = on_worker_stack(move || showplan_text(&xml, true));
    assert_eq!(text.map(|t| t.lines().count()), Ok(607));
    // Deeper than any reader draws: refused, not overflowed.
    let xml = nested(608);
    let refused = on_worker_stack(move || showplan_text(&xml, true));
    assert_eq!(refused, Err("the plan is nested too deeply".into()));
    let rows: Vec<Vec<Value>> = (1..=1_001)
        .map(|i| sqlite_row(i, i - 1, "SCAN t"))
        .collect();
    let refused = on_worker_stack(move || plan_text(Dialect::Sqlite, &rows, false));
    assert_eq!(
        refused,
        Err("the plan is more than 1000 levels deep".into())
    );
    let rows: Vec<Vec<Value>> = (1..=100_000)
        .map(|i| sqlite_row(i, i - 1, "SCAN t"))
        .collect();
    let refused = on_worker_stack(move || plan_text(Dialect::Sqlite, &rows, false));
    assert_eq!(
        refused,
        Err("the plan is more than 1000 levels deep".into())
    );
    let xml = format!(
        "<ShowPlanXML>{}{}</ShowPlanXML>",
        r#"<RelOp PhysicalOp="Filter"><Filter>"#.repeat(100_000),
        "</Filter></RelOp>".repeat(100_000)
    );
    let refused = on_worker_stack(move || showplan_text(&xml, false));
    assert_eq!(refused, Err("the plan is nested too deeply".into()));
}
