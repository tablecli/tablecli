use super::*;
use crate::schema_diff::{Snapshot, diff};
use crate::split_statements;

fn col(name: &str, ty: &str) -> ColumnInfo {
    ColumnInfo {
        name: name.into(),
        type_name: ty.into(),
        nullable: true,
        default: None,
        primary_key: false,
    }
}

fn pk(name: &str, ty: &str) -> ColumnInfo {
    ColumnInfo {
        nullable: false,
        primary_key: true,
        ..col(name, ty)
    }
}

fn index(name: &str, columns: &[&str], unique: bool) -> IndexInfo {
    IndexInfo {
        name: name.into(),
        columns: columns.iter().map(|c| (*c).into()).collect(),
        unique,
        ..IndexInfo::default()
    }
}

fn primary(name: &str, columns: &[&str]) -> IndexInfo {
    IndexInfo {
        primary: true,
        ..index(name, columns, true)
    }
}

fn fk(name: Option<&str>, columns: &[&str], table: &str, refs: &[&str]) -> ForeignKey {
    ForeignKey {
        name: name.map(Into::into),
        columns: columns.iter().map(|c| (*c).into()).collect(),
        ref_schema: None,
        ref_table: table.into(),
        ref_columns: refs.iter().map(|c| (*c).into()).collect(),
    }
}

fn snap(schema: &str, tables: Vec<(&str, TableInfo)>) -> Snapshot {
    Snapshot::new(
        schema,
        tables.into_iter().map(|(n, t)| (n.to_owned(), t)).collect(),
    )
}

/// Each step as one text: `RUN sql`, `-- why | sql`, `CANNOT text`.
fn steps(s: &Script) -> Vec<String> {
    s.steps
        .iter()
        .map(|st| match &st.kind {
            StepKind::Run(sql) => format!("RUN {sql}"),
            StepKind::Commented { why, sql } => format!("-- {why} | {sql}"),
            StepKind::Cannot(text) => format!("CANNOT {text}"),
        })
        .collect()
}

fn script_of(left: Vec<(&str, TableInfo)>, right: Vec<(&str, TableInfo)>, d: Dialect) -> Script {
    script(&diff(&snap("s", left), &snap("s2", right)), d).expect("a dialect with scripts")
}

/// The position of the first step containing `needle`.
fn at(steps: &[String], needle: &str) -> usize {
    steps
        .iter()
        .position(|s| s.contains(needle))
        .unwrap_or_else(|| panic!("no step with {needle}: {steps:#?}"))
}

/// The statements the splitter finds in the rendered script are exactly
/// the steps that run, in order.
fn splits_into_its_statements(s: &Script) {
    let text = s.render();
    let found: Vec<&str> = split_statements(&text, s.dialect)
        .iter()
        .map(|st| st.text(&text))
        .collect();
    let runs: Vec<&str> = s
        .steps
        .iter()
        .filter_map(|st| match &st.kind {
            StepKind::Run(sql) => Some(sql.trim_end_matches(';')),
            _ => None,
        })
        .collect();
    assert_eq!(found, runs, "{text}");
}

const DIALECTS: [Dialect; 4] = [
    Dialect::Postgres,
    Dialect::MySql,
    Dialect::Sqlite,
    Dialect::DuckDb,
];

fn users() -> TableInfo {
    TableInfo {
        columns: vec![pk("id", "integer"), col("email", "text")],
        indexes: vec![primary("users_pkey", &["id"])],
        rowid: true,
        ..TableInfo::default()
    }
}

/// A diff with something of every kind, on the tables `t` (changed),
/// `new_*` (added) and `old_*` (removed).
fn everything() -> SchemaDiff {
    let left_t = TableInfo {
        columns: vec![
            pk("id", "integer"),
            col("gone", "text"),
            col("ty", "integer"),
            ColumnInfo {
                default: Some("1".into()),
                ..col("dflt", "integer")
            },
            col("req", "text"),
            ColumnInfo {
                nullable: false,
                ..col("opt", "text")
            },
            col("ref", "integer"),
        ],
        indexes: vec![
            primary("t_pkey", &["id"]),
            index("t_gone", &["gone"], false),
            index("t_ty", &["ty"], false),
        ],
        foreign_keys: vec![fk(Some("t_ref"), &["ref"], "old_parent", &["id"])],
        checks: vec![("t_pos".into(), "CHECK ((ty > 0))".into())],
        triggers: vec![(
            "t_trg".into(),
            "CREATE TRIGGER t_trg AFTER INSERT ON t BEGIN SELECT 1; END".into(),
        )],
        comments: vec![("ty".into(), "old".into())],
        rowid: true,
        ..TableInfo::default()
    };
    let right_t = TableInfo {
        columns: vec![
            pk("id", "integer"),
            col("ty", "bigint"),
            ColumnInfo {
                default: Some("2".into()),
                ..col("dflt", "integer")
            },
            ColumnInfo {
                nullable: false,
                ..col("req", "text")
            },
            col("opt", "text"),
            col("ref", "integer"),
            col("added", "text"),
        ],
        indexes: vec![
            primary("t_pkey", &["id"]),
            index("t_ty", &["ty"], true),
            index("t_added", &["added"], false),
        ],
        foreign_keys: vec![fk(Some("t_ref"), &["ref"], "new_parent", &["id"])],
        checks: vec![("t_pos".into(), "CHECK ((ty >= 0))".into())],
        triggers: vec![(
            "t_trg".into(),
            "CREATE TRIGGER t_trg AFTER UPDATE ON t BEGIN SELECT 2; END".into(),
        )],
        comments: vec![("ty".into(), "new".into())],
        rowid: true,
        ..TableInfo::default()
    };
    let new_child = TableInfo {
        columns: vec![pk("id", "integer"), col("parent", "integer")],
        indexes: vec![primary("new_child_pkey", &["id"])],
        foreign_keys: vec![fk(Some("child_parent"), &["parent"], "new_parent", &["id"])],
        rowid: true,
        ..TableInfo::default()
    };
    let new_parent = TableInfo {
        columns: vec![pk("id", "integer")],
        indexes: vec![primary("new_parent_pkey", &["id"])],
        rowid: true,
        ..TableInfo::default()
    };
    let old_parent = new_parent.clone();
    let old_child = TableInfo {
        foreign_keys: vec![fk(Some("old_fk"), &["parent"], "old_parent", &["id"])],
        ..new_child.clone()
    };
    diff(
        &snap(
            "s",
            vec![
                ("t", left_t),
                ("old_child", old_child),
                ("old_parent", old_parent),
            ],
        ),
        &snap(
            "s2",
            vec![
                ("t", right_t),
                ("new_child", new_child),
                ("new_parent", new_parent),
            ],
        ),
    )
}

#[test]
fn other_dialects_get_no_script() {
    for d in [
        Dialect::Ansi,
        Dialect::SqlServer,
        Dialect::ClickHouse,
        Dialect::MongoDb,
    ] {
        assert_eq!(script(&everything(), d), Err(NoScript(d)));
    }
    assert_eq!(
        NoScript(Dialect::SqlServer).to_string(),
        "no script is written for SQL Server (only for Postgres, MySQL, SQLite and DuckDB): \
         the differences are listed, not scripted"
    );
}

#[test]
fn alike_sides_have_nothing_to_do() {
    for d in DIALECTS {
        let s = script_of(vec![("users", users())], vec![("users", users())], d);
        assert!(s.is_empty());
        let text = s.render();
        assert!(text.contains("nothing to do"), "{text}");
        assert!(text.lines().all(|l| l.starts_with("--")), "{text}");
        splits_into_its_statements(&s);
    }
}

#[test]
fn every_dialect_splits_into_the_steps_that_run() {
    for d in DIALECTS {
        let s = script(&everything(), d).expect("a script");
        let c = s.counts();
        assert!(c.run > 0 && c.commented > 0, "{d:?}: {c:?}");
        splits_into_its_statements(&s);
        // Each statement that runs ends with `;`.
        for st in &s.steps {
            if let StepKind::Run(sql) = &st.kind {
                assert!(sql.ends_with(';'), "{sql}");
            }
        }
        // Nothing drops data unless uncommented.
        let text = s.render();
        for line in text.lines().filter(|l| !l.starts_with("--")) {
            let upper = line.to_ascii_uppercase();
            assert!(
                !upper.contains("DROP TABLE") && !upper.contains("DROP COLUMN"),
                "{d:?}: {line}"
            );
        }
    }
}

#[test]
fn postgres_everything() {
    let s = script(&everything(), Dialect::Postgres).expect("a script");
    let st = steps(&s);
    let expected = [
        r#"RUN ALTER TABLE "s"."t" DROP CONSTRAINT "t_ref";"#,
        r#"RUN DROP TRIGGER "t_trg" ON "s"."t";"#,
        r#"RUN ALTER TABLE "s"."t" DROP CONSTRAINT "t_pos";"#,
        r#"RUN DROP INDEX "s"."t_gone";"#,
        r#"RUN DROP INDEX "s"."t_ty";"#,
        "RUN CREATE TABLE \"s\".\"new_child\" (\n    \"id\" integer NOT NULL,\n    \
         \"parent\" integer,\n    PRIMARY KEY (\"id\")\n);",
        "RUN CREATE TABLE \"s\".\"new_parent\" (\n    \"id\" integer NOT NULL,\n    \
         PRIMARY KEY (\"id\")\n);",
        r#"RUN ALTER TABLE "s"."t" ADD COLUMN "added" text;"#,
        r#"RUN ALTER TABLE "s"."t" ALTER COLUMN "dflt" SET DEFAULT 2;"#,
        r#"RUN ALTER TABLE "s"."t" ALTER COLUMN "opt" DROP NOT NULL;"#,
        &format!(r#"-- {NOT_NULL} | ALTER TABLE "s"."t" ALTER COLUMN "req" SET NOT NULL;"#),
        &format!(r#"-- {TYPE_CHANGE} | ALTER TABLE "s"."t" ALTER COLUMN "ty" TYPE bigint;"#),
        r#"-- Drops the column and its values. | ALTER TABLE "s"."t" DROP COLUMN "gone";"#,
        // Index columns as Postgres writes them (quoted where needed).
        r#"RUN CREATE INDEX "t_added" ON "s"."t" (added);"#,
        r#"RUN CREATE UNIQUE INDEX "t_ty" ON "s"."t" (ty);"#,
        r#"RUN ALTER TABLE "s"."t" ADD CONSTRAINT "t_pos" CHECK ((ty >= 0));"#,
        r#"RUN COMMENT ON COLUMN "s"."t"."ty" IS 'new';"#,
        r#"RUN ALTER TABLE "s"."new_child" ADD CONSTRAINT "child_parent" FOREIGN KEY ("parent") REFERENCES "s"."new_parent" ("id");"#,
        r#"RUN ALTER TABLE "s"."t" ADD CONSTRAINT "t_ref" FOREIGN KEY ("ref") REFERENCES "s"."new_parent" ("id");"#,
        "RUN CREATE TRIGGER t_trg AFTER UPDATE ON t BEGIN SELECT 2; END;",
        r#"-- Drops the table and its rows. | DROP TABLE "s"."old_child";"#,
        r#"-- Drops the table and its rows. | DROP TABLE "s"."old_parent";"#,
    ];
    assert_eq!(st, expected);
    // The steps name their table.
    assert_eq!(s.steps[0].table, "t");
    assert_eq!(s.steps[5].table, "new_child");
}

#[test]
fn commented_steps_render_as_comments() {
    let s = script(&everything(), Dialect::Postgres).expect("a script");
    let text = s.render();
    assert!(
        text.starts_with("-- Turns \"s\" into \"s2\" (Postgres)"),
        "{text}"
    );
    assert!(text.contains(
        "\n-- Drops the column and its values.\n-- ALTER TABLE \"s\".\"t\" DROP COLUMN \"gone\";\n"
    ));
    // A statement of several lines is commented line by line.
    let mut sqlite = script(&everything(), Dialect::Sqlite).expect("a script");
    sqlite.steps.push(Step {
        table: "x".into(),
        kind: StepKind::Commented {
            why: "Why.".into(),
            sql: "CREATE TABLE x (\n    a int\n);".into(),
        },
    });
    let text = sqlite.render();
    assert!(
        text.ends_with("-- Why.\n-- CREATE TABLE x (\n--     a int\n-- );\n"),
        "{text}"
    );
}

#[test]
fn keys_drop_before_tables_and_add_after_them() {
    for (d, drop) in [
        (Dialect::Postgres, "DROP CONSTRAINT \"t_ref\""),
        (Dialect::MySql, "DROP FOREIGN KEY"),
    ] {
        let s = script(&everything(), d).expect("a script");
        let st = steps(&s);
        let drop_key = at(&st, drop);
        let creates = [
            at(&st, "CREATE TABLE"),
            st.iter()
                .rposition(|s| s.contains("CREATE TABLE"))
                .unwrap_or(0),
        ];
        let add_key = at(&st, "FOREIGN KEY (");
        let drop_table = at(&st, "DROP TABLE");
        assert!(
            drop_key < creates[0] && creates[1] < add_key && add_key < drop_table,
            "{d:?}: {st:#?}"
        );
    }
}

#[test]
fn removed_tables_go_those_pointing_at_others_first() {
    let s = script(&everything(), Dialect::Postgres).expect("a script");
    let st = steps(&s);
    assert!(at(&st, "DROP TABLE \"s\".\"old_child\"") < at(&st, "DROP TABLE \"s\".\"old_parent\""));
    // Even when the names sort the other way.
    let parent = TableInfo {
        columns: vec![pk("id", "integer")],
        ..TableInfo::default()
    };
    let child = TableInfo {
        columns: vec![col("p", "integer")],
        foreign_keys: vec![fk(None, &["p"], "a", &["id"])],
        ..TableInfo::default()
    };
    let s = script_of(vec![("a", parent), ("b", child)], vec![], Dialect::Postgres);
    let st = steps(&s);
    assert!(at(&st, "\"b\";") < at(&st, "\"a\";"), "{st:#?}");
}

#[test]
fn mysql_everything() {
    let s = script(&everything(), Dialect::MySql).expect("a script");
    let st = steps(&s);
    let has = |needle: &str| {
        assert!(st.iter().any(|s| s == needle), "no {needle}: {st:#?}");
    };
    has("RUN ALTER TABLE `s`.`t` DROP FOREIGN KEY `t_ref`;");
    has("RUN DROP TRIGGER `s`.`t_trg`;");
    has("RUN ALTER TABLE `s`.`t` DROP CONSTRAINT `t_pos`;");
    has("RUN DROP INDEX `t_gone` ON `s`.`t`;");
    has("RUN ALTER TABLE `s`.`t` ALTER COLUMN `dflt` SET DEFAULT 2;");
    has(&format!(
        "-- {TYPE_CHANGE} {MYSQL_RESTATES} | ALTER TABLE `s`.`t` MODIFY COLUMN `ty` bigint COMMENT 'new';"
    ));
    has(&format!(
        "-- {NOT_NULL} {MYSQL_RESTATES} | ALTER TABLE `s`.`t` MODIFY COLUMN `req` text NOT NULL;"
    ));
    has(&format!(
        "-- {MYSQL_RESTATES} | ALTER TABLE `s`.`t` MODIFY COLUMN `opt` text;"
    ));
    has("RUN CREATE UNIQUE INDEX `t_ty` ON `s`.`t` (`ty`);");
    has("RUN ALTER TABLE `s`.`t` ADD CONSTRAINT `t_pos` CHECK ((ty >= 0));");
    has(
        "RUN ALTER TABLE `s`.`t` ADD CONSTRAINT `t_ref` FOREIGN KEY (`ref`) REFERENCES `s`.`new_parent` (`id`);",
    );
    // No COMMENT ON in MySQL: the comment went with its column.
    assert!(!st.iter().any(|s| s.contains("COMMENT ON")), "{st:#?}");
}

#[test]
fn mysql_defaults_are_values() {
    let t = |default: &str| TableInfo {
        columns: vec![ColumnInfo {
            default: Some(default.into()),
            ..col("c", "varchar(10)")
        }],
        ..TableInfo::default()
    };
    let one = |default: &str| {
        let s = script_of(vec![], vec![("t", t(default))], Dialect::MySql);
        let StepKind::Run(sql) = &s.steps[0].kind else {
            panic!("{s:?}")
        };
        sql.lines().nth(1).unwrap_or_default().trim().to_owned()
    };
    assert_eq!(one("abc"), "`c` varchar(10) DEFAULT 'abc'");
    assert_eq!(one("it's"), "`c` varchar(10) DEFAULT 'it''s'");
    assert_eq!(one("42"), "`c` varchar(10) DEFAULT 42");
    assert_eq!(one("-1.5"), "`c` varchar(10) DEFAULT -1.5");
    assert_eq!(
        one("CURRENT_TIMESTAMP"),
        "`c` varchar(10) DEFAULT CURRENT_TIMESTAMP"
    );
    assert_eq!(one("'quoted'"), "`c` varchar(10) DEFAULT 'quoted'");
    assert_eq!(one("NULL"), "`c` varchar(10) DEFAULT NULL");
    // Elsewhere a default is SQL as read.
    let s = script_of(vec![], vec![("t", t("'abc'::text"))], Dialect::Postgres);
    assert!(steps(&s)[0].contains("DEFAULT 'abc'::text"), "{s:?}");
}

#[test]
fn mysql_triggers_without_their_definition_are_written_by_hand() {
    let t = |triggers: Vec<(String, String)>| TableInfo {
        columns: vec![col("a", "int")],
        triggers,
        ..TableInfo::default()
    };
    let s = script_of(
        vec![("t", t(vec![("tr".into(), "BEFORE INSERT".into())]))],
        vec![("t", t(vec![("tr".into(), "AFTER INSERT".into())]))],
        Dialect::MySql,
    );
    // Not dropped: there is nothing to put back.
    assert_eq!(
        steps(&s),
        [
            "CANNOT t: trigger tr is read only as \"AFTER INSERT\", not its definition: \
          write it by hand."
        ]
    );
    let s = script_of(
        vec![("t", t(vec![("tr".into(), "BEFORE INSERT".into())]))],
        vec![("t", t(vec![]))],
        Dialect::MySql,
    );
    assert_eq!(steps(&s), ["RUN DROP TRIGGER `s`.`tr`;"]);
}

#[test]
fn mysql_comment_changed_alone_restates_its_column() {
    let t = |comment: &str| TableInfo {
        columns: vec![col("a", "int")],
        comments: vec![("a".into(), comment.into())],
        ..TableInfo::default()
    };
    let s = script_of(vec![("t", t("old"))], vec![("t", t("new"))], Dialect::MySql);
    assert_eq!(
        steps(&s),
        [format!(
            "-- {MYSQL_RESTATES} | ALTER TABLE `s`.`t` MODIFY COLUMN `a` int COMMENT 'new';"
        )]
    );
    let s = script_of(
        vec![("t", t("old"))],
        vec![("t", t("new"))],
        Dialect::Postgres,
    );
    assert_eq!(
        steps(&s),
        [r#"RUN COMMENT ON COLUMN "s"."t"."a" IS 'new';"#]
    );
    let s = script_of(
        vec![("t", t("old"))],
        vec![(
            "t",
            TableInfo {
                comments: vec![],
                ..t("")
            },
        )],
        Dialect::Postgres,
    );
    assert_eq!(steps(&s), [r#"RUN COMMENT ON COLUMN "s"."t"."a" IS NULL;"#]);
}

#[test]
fn sqlite_everything() {
    let s = script(&everything(), Dialect::Sqlite).expect("a script");
    let st = steps(&s);
    let expected = [
        "CANNOT t: SQLite can't drop a key of a table in place ((ref) -> old_parent(id)): \
         rebuild the table.",
        r#"RUN DROP TRIGGER "s"."t_trg";"#,
        "CANNOT t: SQLite can't drop or change a check of a table in place (t_pos): \
         rebuild the table.",
        r#"RUN DROP INDEX "s"."t_gone";"#,
        r#"RUN DROP INDEX "s"."t_ty";"#,
        // The table pointed to first, its key inline, no schema in REFERENCES.
        "RUN CREATE TABLE \"s\".\"new_parent\" (\n    \"id\" integer NOT NULL,\n    \
         PRIMARY KEY (\"id\")\n);",
        "RUN CREATE TABLE \"s\".\"new_child\" (\n    \"id\" integer NOT NULL,\n    \
         \"parent\" integer,\n    PRIMARY KEY (\"id\"),\n    \
         FOREIGN KEY (\"parent\") REFERENCES \"new_parent\" (\"id\")\n);",
        r#"RUN ALTER TABLE "s"."t" ADD COLUMN "added" text;"#,
        "CANNOT t.dflt: SQLite can't change a column in place (default): rebuild the table.",
        "CANNOT t.opt: SQLite can't change a column in place (nullability): rebuild the table.",
        "CANNOT t.req: SQLite can't change a column in place (nullability): rebuild the table.",
        "CANNOT t.ty: SQLite can't change a column in place (type): rebuild the table.",
        r#"-- Drops the column and its values. | ALTER TABLE "s"."t" DROP COLUMN "gone";"#,
        r#"RUN CREATE INDEX "s"."t_added" ON "t" ("added");"#,
        r#"RUN CREATE UNIQUE INDEX "s"."t_ty" ON "t" ("ty");"#,
        "CANNOT t.ty: SQLite has no comment statement tablecli writes: set the comment by hand.",
        "RUN CREATE TRIGGER t_trg AFTER UPDATE ON t BEGIN SELECT 2; END;",
        r#"-- Drops the table and its rows. | DROP TABLE "s"."old_child";"#,
        r#"-- Drops the table and its rows. | DROP TABLE "s"."old_parent";"#,
    ];
    assert_eq!(st, expected);
}

#[test]
fn sqlite_columns_it_cannot_add() {
    let base = || TableInfo {
        columns: vec![col("a", "int")],
        rowid: true,
        ..TableInfo::default()
    };
    let with = |c: ColumnInfo| {
        let mut t = base();
        t.columns.push(c);
        steps(&script_of(
            vec![("t", base())],
            vec![("t", t)],
            Dialect::Sqlite,
        ))
    };
    let cannot = |why: &str| {
        vec![format!(
            "CANNOT t.b: SQLite can't add this column in place ({why}): rebuild the table."
        )]
    };
    assert_eq!(
        with(ColumnInfo {
            nullable: false,
            ..col("b", "text")
        }),
        cannot("a new NOT NULL column needs a default")
    );
    assert_eq!(
        with(ColumnInfo {
            default: Some("CURRENT_TIMESTAMP".into()),
            ..col("b", "text")
        }),
        cannot("a new column's default must be a constant")
    );
    assert_eq!(
        with(ColumnInfo {
            nullable: false,
            default: Some("'x'".into()),
            ..col("b", "text")
        }),
        [r#"RUN ALTER TABLE "s"."t" ADD COLUMN "b" text NOT NULL DEFAULT 'x';"#]
    );
}

#[test]
fn sqlite_constraint_indexes_rowid_and_expressions() {
    let t = TableInfo {
        columns: vec![pk("k", "text"), col("u", "text"), col("e", "text")],
        indexes: vec![
            IndexInfo {
                primary: true,
                ..index("sqlite_autoindex_t_1", &["k"], true)
            },
            index("sqlite_autoindex_t_2", &["u"], true),
            index("t_expr", &["(expression)"], false),
        ],
        rowid: false,
        ..TableInfo::default()
    };
    let st = steps(&script_of(vec![], vec![("t", t.clone())], Dialect::Sqlite));
    assert_eq!(
        st,
        [
            "RUN CREATE TABLE \"s\".\"t\" (\n    \"k\" text NOT NULL,\n    \"u\" text,\n    \
             \"e\" text,\n    PRIMARY KEY (\"k\"),\n    UNIQUE (\"u\")\n) WITHOUT ROWID;",
            "CANNOT Index t_expr is on an expression, which isn't read: write it by hand.",
        ]
    );
    // On a table both sides have, a constraint's index can't come or go.
    let mut left = t.clone();
    left.indexes.truncate(1);
    left.rowid = true;
    let st = steps(&script_of(
        vec![("t", left)],
        vec![("t", t)],
        Dialect::Sqlite,
    ));
    assert_eq!(
        st,
        [
            "CANNOT t: a table can't be made WITHOUT ROWID in place: rebuild the table.",
            "CANNOT t: index sqlite_autoindex_t_2 belongs to a UNIQUE constraint, which SQLite \
             can't add or drop in place: rebuild the table.",
            "CANNOT Index t_expr is on an expression, which isn't read: write it by hand.",
        ]
    );
}

#[test]
fn duckdb_everything() {
    let s = script(&everything(), Dialect::DuckDb).expect("a script");
    let st = steps(&s);
    let has = |needle: &str| {
        assert!(st.iter().any(|s| s == needle), "no {needle}: {st:#?}");
    };
    has(
        "CANNOT t: DuckDB can't drop a key of a table in place ((ref) -> old_parent(id)): \
         rebuild the table.",
    );
    has(r#"RUN DROP INDEX "s"."t_gone";"#);
    // A changed index isn't dropped when it can't be written again.
    assert!(
        !st.iter().any(|s| s.contains("DROP INDEX \"s\".\"t_ty\"")),
        "{st:#?}"
    );
    has(
        "CANNOT DuckDB reads an index's columns as one text: write the index by hand \
         (unique, t_ty on ty).",
    );
    has(&format!(
        r#"-- {TYPE_CHANGE} | ALTER TABLE "s"."t" ALTER COLUMN "ty" TYPE bigint;"#
    ));
    has(&format!(
        r#"-- {NOT_NULL} | ALTER TABLE "s"."t" ALTER COLUMN "req" SET NOT NULL;"#
    ));
    has(r#"RUN ALTER TABLE "s"."t" ALTER COLUMN "opt" DROP NOT NULL;"#);
    has(
        "RUN CREATE TABLE \"s\".\"new_child\" (\n    \"id\" integer NOT NULL,\n    \
         \"parent\" integer,\n    PRIMARY KEY (\"id\"),\n    \
         FOREIGN KEY (\"parent\") REFERENCES \"s\".\"new_parent\" (\"id\")\n);",
    );
    assert!(at(&st, "TABLE \"s\".\"new_parent\"") < at(&st, "TABLE \"s\".\"new_child\""));
    // The key changed in place is said once.
    assert_eq!(
        st.iter().filter(|s| s.contains("(ref) ->")).count(),
        1,
        "{st:#?}"
    );
    assert_eq!(
        st.iter().filter(|s| s.contains("a check")).count(),
        1,
        "{st:#?}"
    );
}

/// A DuckDB side in an attached database: every name it writes there
/// carries the database too, so the script runs from the current one.
#[test]
fn duckdb_names_the_database_of_the_left_side() {
    let s = script_in(&everything(), Dialect::DuckDb, Some("other")).expect("a script");
    let st = steps(&s);
    let has = |needle: &str| {
        assert!(st.iter().any(|s| s == needle), "no {needle}: {st:#?}");
    };
    has(r#"RUN DROP INDEX "other"."s"."t_gone";"#);
    has(r#"RUN ALTER TABLE "other"."s"."t" ALTER COLUMN "opt" DROP NOT NULL;"#);
    assert!(
        at(&st, "TABLE \"other\".\"s\".\"new_parent\"")
            < at(&st, "TABLE \"other\".\"s\".\"new_child\"")
    );
    assert!(
        st.iter()
            .any(|s| s.contains(r#"REFERENCES "other"."s"."new_parent" ("id")"#)),
        "{st:#?}"
    );
    assert!(
        !st.iter().any(|s| s.contains(" \"s\".\"t\"")),
        "no name without its database: {st:#?}"
    );
    splits_into_its_statements(&s);
    // Without one, as before.
    assert_eq!(
        script_in(&everything(), Dialect::DuckDb, None),
        script(&everything(), Dialect::DuckDb)
    );
}

/// A DuckDB side in the current database (the file opened, whose name
/// comes from the file's): no statement names a database, so the script
/// runs on a copy of the file under any name. A key to another schema is
/// in the same database, and named in it when that one is named.
#[test]
fn duckdb_names_no_database_in_the_current_one() {
    let mut elsewhere = fk(None, &["parent"], "x", &["id"]);
    elsewhere.ref_schema = Some("s3".into());
    let mut diff = everything();
    for t in &mut diff.tables {
        if t.name == "new_child"
            && let Some(r) = t.right.as_mut()
        {
            r.foreign_keys.push(elsewhere.clone());
        }
    }
    let s = script_in(&diff, Dialect::DuckDb, None).expect("a script");
    let text = s.render();
    for statement in steps(&s) {
        // Every name is `"schema"."object"` at most.
        let three_part = statement
            .split([' ', '(', ')', ',', '\n'])
            .any(|word| word.matches(r#"".""#).count() > 1);
        assert!(!three_part, "a three-part name: {statement}");
    }
    for needle in [
        r#"RUN DROP INDEX "s"."t_gone";"#,
        r#"RUN ALTER TABLE "s"."t" ADD COLUMN "added" text;"#,
        r#"-- Drops the table and its rows. | DROP TABLE "s"."old_child";"#,
    ] {
        assert!(steps(&s).iter().any(|s| s == needle), "no {needle}: {text}");
    }
    assert!(
        text.contains(r#"REFERENCES "s"."new_parent" ("id")"#),
        "{text}"
    );
    assert!(text.contains(r#"REFERENCES "s3"."x" ("id")"#), "{text}");
    let s = script_in(&diff, Dialect::DuckDb, Some("other")).expect("a script");
    let text = s.render();
    assert!(
        text.contains(r#"REFERENCES "other"."s3"."x" ("id")"#),
        "{text}"
    );
    assert!(
        text.contains(r#"DROP TABLE "other"."s"."old_child";"#),
        "{text}"
    );
}

#[test]
fn primary_keys_changed() {
    let t = |pk_cols: &[&str], name: &str| TableInfo {
        columns: vec![col("a", "int"), col("b", "int")],
        indexes: if pk_cols.is_empty() {
            vec![]
        } else {
            vec![primary(name, pk_cols)]
        },
        ..TableInfo::default()
    };
    let one = |l: TableInfo, r: TableInfo, d: Dialect| {
        steps(&script_of(vec![("t", l)], vec![("t", r)], d))
    };
    assert_eq!(
        one(
            t(&["a"], "t_pkey"),
            t(&["a", "b"], "t_pkey"),
            Dialect::Postgres
        ),
        [r#"RUN ALTER TABLE "s"."t" DROP CONSTRAINT "t_pkey", ADD PRIMARY KEY ("a", "b");"#]
    );
    assert_eq!(
        one(t(&["a"], "t_pkey"), t(&[], ""), Dialect::Postgres),
        [r#"RUN ALTER TABLE "s"."t" DROP CONSTRAINT "t_pkey";"#]
    );
    assert_eq!(
        one(t(&[], ""), t(&["b"], "x"), Dialect::Postgres),
        [r#"RUN ALTER TABLE "s"."t" ADD PRIMARY KEY ("b");"#]
    );
    assert_eq!(
        one(t(&["a"], "PRIMARY"), t(&["b"], "PRIMARY"), Dialect::MySql),
        ["RUN ALTER TABLE `s`.`t` DROP PRIMARY KEY, ADD PRIMARY KEY (`b`);"]
    );
    assert_eq!(
        one(t(&[], ""), t(&["b"], "x"), Dialect::DuckDb),
        [r#"RUN ALTER TABLE "s"."t" ADD PRIMARY KEY ("b");"#]
    );
    assert_eq!(
        one(t(&["a"], "x"), t(&["b"], "x"), Dialect::DuckDb),
        [
            "CANNOT t: DuckDB can't change a table's primary key in place (a to b): rebuild the table."
        ]
    );
    assert_eq!(
        one(t(&["a"], "x"), t(&[], ""), Dialect::Sqlite),
        [
            "CANNOT t: SQLite can't change a table's primary key in place (a to none): rebuild the table."
        ]
    );
}

#[test]
fn unnamed_keys_and_other_schemas() {
    let mut elsewhere = fk(None, &["a"], "x", &["id"]);
    elsewhere.ref_schema = Some("other".into());
    let t = |keys: Vec<ForeignKey>| TableInfo {
        columns: vec![col("a", "int")],
        foreign_keys: keys,
        ..TableInfo::default()
    };
    let st = steps(&script_of(
        vec![("t", t(vec![fk(None, &["a"], "y", &["id"])]))],
        vec![("t", t(vec![elsewhere]))],
        Dialect::Postgres,
    ));
    assert_eq!(
        st,
        [
            "CANNOT t: the key (a) -> y(id) has no name to drop it by: drop it by hand.",
            r#"RUN ALTER TABLE "s"."t" ADD FOREIGN KEY ("a") REFERENCES "other"."x" ("id");"#,
        ]
    );
}

#[test]
fn postgres_index_expressions_go_in_brackets() {
    let t = |i: Vec<IndexInfo>| TableInfo {
        columns: vec![col("email", "text")],
        indexes: i,
        ..TableInfo::default()
    };
    let st = steps(&script_of(
        vec![("t", t(vec![]))],
        vec![(
            "t",
            t(vec![index(
                "i",
                &["lower(email)", "\"Mixed\"", "a_1"],
                false,
            )]),
        )],
        Dialect::Postgres,
    ));
    assert_eq!(
        st,
        [r#"RUN CREATE INDEX "i" ON "s"."t" ((lower(email)), "Mixed", a_1);"#]
    );
}

#[test]
fn checks_as_read_become_check_clauses() {
    assert_eq!(check_sql("CHECK ((a > 0))"), "CHECK ((a > 0))");
    assert_eq!(
        check_sql("check (a > 0) NOT VALID"),
        "check (a > 0) NOT VALID"
    );
    assert_eq!(check_sql("(`a` > 0)"), "CHECK (`a` > 0)");
    assert_eq!(check_sql("a > 0"), "CHECK (a > 0)");
    assert!(is_definition("  create trigger x"));
    assert!(!is_definition("BEFORE INSERT"));
    assert!(!is_definition("cr"));
    assert_eq!(
        statement("CREATE TRIGGER x END;  "),
        "CREATE TRIGGER x END;"
    );
}

#[test]
fn new_tables_with_checks_comments_and_no_schema() {
    let t = TableInfo {
        columns: vec![
            ColumnInfo {
                default: Some("0".into()),
                ..pk("id", "integer")
            },
            col("note", ""),
        ],
        checks: vec![("pos".into(), "CHECK ((id >= 0))".into())],
        comments: vec![("note".into(), "it's free text".into())],
        ..TableInfo::default()
    };
    let d = diff(&snap("", vec![]), &snap("", vec![("t", t)]));
    let st = steps(&script(&d, Dialect::Postgres).expect("a script"));
    assert_eq!(
        st,
        [
            "RUN CREATE TABLE \"t\" (\n    \"id\" integer NOT NULL DEFAULT 0,\n    \"note\",\n    \
             PRIMARY KEY (\"id\"),\n    CONSTRAINT \"pos\" CHECK ((id >= 0))\n);",
            r#"RUN COMMENT ON COLUMN "t"."note" IS 'it''s free text';"#,
        ]
    );
    let st = steps(&script(&d, Dialect::MySql).expect("a script"));
    assert_eq!(
        st,
        [
            "RUN CREATE TABLE `t` (\n    `id` integer NOT NULL DEFAULT 0,\n    \
          `note` COMMENT 'it''s free text',\n    PRIMARY KEY (`id`),\n    \
          CONSTRAINT `pos` CHECK ((id >= 0))\n);"
        ]
    );
}

/// An index read with its Postgres definition (`spec`).
fn pg_index(name: &str, columns: &[&str], unique: bool, spec: &str) -> IndexInfo {
    IndexInfo {
        spec: Some(spec.into()),
        ..index(name, columns, unique)
    }
}

#[test]
fn postgres_indexes_are_written_from_their_definition() {
    let t = |i: Vec<IndexInfo>| TableInfo {
        columns: vec![col("placed_at", "timestamp"), col("email", "text")],
        indexes: i,
        ..TableInfo::default()
    };
    let placed = |schema: &str, order: &str| {
        pg_index(
            "orders_placed",
            &["placed_at"],
            false,
            &format!("CREATE INDEX orders_placed ON {schema}.t USING btree (placed_at{order})"),
        )
    };
    let partial = |schema: &str| {
        pg_index(
            "live_email",
            &["email"],
            true,
            &format!(
                "CREATE UNIQUE INDEX live_email ON {schema}.t USING btree (email) \
                 WHERE (deleted_at IS NULL)"
            ),
        )
    };
    let st = steps(&script_of(
        vec![("t", t(vec![placed("s", "")]))],
        vec![("t", t(vec![placed("s2", " DESC"), partial("s2")]))],
        Dialect::Postgres,
    ));
    assert_eq!(
        st,
        [
            r#"RUN DROP INDEX "s"."orders_placed";"#,
            r#"RUN CREATE UNIQUE INDEX live_email ON "s".t USING btree (email) WHERE (deleted_at IS NULL);"#,
            r#"RUN CREATE INDEX orders_placed ON "s".t USING btree (placed_at DESC);"#,
        ]
    );
    // The same definitions in two schemas are alike.
    let d = diff(
        &snap(
            "s",
            vec![("t", t(vec![placed("s", " DESC"), partial("s")]))],
        ),
        &snap(
            "s2",
            vec![("t", t(vec![placed("s2", " DESC"), partial("s2")]))],
        ),
    );
    assert!(d.is_empty(), "{d:?}");
    // In a new table too.
    let d = diff(
        &snap("s", vec![]),
        &snap("s2", vec![("t", t(vec![partial("s2")]))]),
    );
    let st = steps(&script(&d, Dialect::Postgres).expect("a script"));
    assert_eq!(
        st[1],
        r#"RUN CREATE UNIQUE INDEX live_email ON "s".t USING btree (email) WHERE (deleted_at IS NULL);"#
    );
}

#[test]
fn postgres_constraint_indexes_are_constraints() {
    let t = |i: Vec<IndexInfo>| TableInfo {
        columns: vec![col("sku", "text"), col("code", "text")],
        indexes: i,
        ..TableInfo::default()
    };
    let sku = pg_index(
        "t_sku_key",
        &["sku"],
        true,
        "CONSTRAINT t_sku_key UNIQUE (sku)",
    );
    let code = |spec: &str| pg_index("t_code", &["code"], true, spec);
    let st = steps(&script_of(
        vec![(
            "t",
            t(vec![
                sku.clone(),
                code("CREATE UNIQUE INDEX t_code ON s.t USING btree (code)"),
            ]),
        )],
        vec![(
            "t",
            t(vec![code(
                "CONSTRAINT t_code UNIQUE NULLS NOT DISTINCT (code)",
            )]),
        )],
        Dialect::Postgres,
    ));
    assert_eq!(
        st,
        [
            r#"RUN DROP INDEX "s"."t_code";"#,
            r#"RUN ALTER TABLE "s"."t" DROP CONSTRAINT "t_sku_key";"#,
            r#"RUN ALTER TABLE "s"."t" ADD CONSTRAINT t_code UNIQUE NULLS NOT DISTINCT (code);"#,
        ]
    );
    // A new table has them inline.
    let d = diff(&snap("s", vec![]), &snap("s2", vec![("t", t(vec![sku]))]));
    let st = steps(&script(&d, Dialect::Postgres).expect("a script"));
    assert_eq!(
        st,
        [
            "RUN CREATE TABLE \"s\".\"t\" (\n    \"sku\" text,\n    \"code\" text,\n    \
          CONSTRAINT t_sku_key UNIQUE (sku)\n);"
        ]
    );
}

#[test]
fn mysql_indexes_keep_prefixes_order_and_type() {
    let t = |i: Vec<IndexInfo>| TableInfo {
        columns: vec![col("name", "text"), col("at", "datetime")],
        indexes: i,
        ..TableInfo::default()
    };
    let with = |name: &str, spec: &str| IndexInfo {
        spec: Some(spec.into()),
        ..index(name, &["name", "at"], false)
    };
    let st = steps(&script_of(
        vec![("t", t(vec![index("by_at", &["at"], false)]))],
        vec![(
            "t",
            t(vec![
                IndexInfo {
                    spec: Some("BTREE (`at` DESC)".into()),
                    ..index("by_at", &["at"], false)
                },
                with("both", "BTREE (`name`(10), `at` DESC)"),
                IndexInfo {
                    spec: Some("FULLTEXT (`name`)".into()),
                    ..index("words", &["name"], false)
                },
            ]),
        )],
        Dialect::MySql,
    ));
    assert_eq!(
        st,
        [
            "RUN DROP INDEX `by_at` ON `s`.`t`;",
            "RUN CREATE INDEX `both` ON `s`.`t` (`name`(10), `at` DESC);",
            "RUN CREATE INDEX `by_at` ON `s`.`t` (`at` DESC);",
            "RUN CREATE FULLTEXT INDEX `words` ON `s`.`t` (`name`);",
        ]
    );
}
