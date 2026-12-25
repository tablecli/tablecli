//! `:diff`: its arguments, and the way through the app on SQLite: the
//! page, its keys, the script's tab, another saved connection, errors.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{Side, parse_side_arg, parse_sides};
use crate::app::{Focus, Outcome};
use crate::erd::tests::Screen;
use crate::view::View;

fn here(schema: &str) -> Side {
    Side::Schema {
        connection: None,
        schema: schema.into(),
    }
}

fn there(connection: &str, schema: &str) -> Side {
    Side::Schema {
        connection: Some(connection.into()),
        schema: schema.into(),
    }
}

#[test]
fn sides_as_typed() {
    assert_eq!(parse_sides("public"), Ok((None, here("public"))));
    assert_eq!(
        parse_sides("  public   staging:public "),
        Ok((Some(here("public")), there("staging", "public")))
    );
    assert_eq!(
        parse_sides(r#""my db":main "a:b":"odd schema""#),
        Ok((Some(there("my db", "main")), there("a:b", "odd schema")))
    );
    assert_eq!(
        parse_sides(r#""say ""hi""":x"#),
        Ok((None, there(r#"say "hi""#, "x")))
    );
    for (bad, says) in [
        ("", "Compare two schemas"),
        ("a b c", "Compare two schemas"),
        ("staging:", "after the colon"),
        (":public", "before the colon"),
        ("a:b:c", "One colon"),
        ("\"open", "not closed"),
        ("\"\"", "Name the schema"),
    ] {
        let e = parse_sides(bad).expect_err(bad);
        assert!(e.contains(says), "{bad:?}: {e}");
    }
    // A label reads back as the side.
    for side in [here("public"), there("my db", "main"), there("a:b", "x\"y")] {
        assert_eq!(parse_sides(&side.label()), Ok((None, side.clone())));
    }
    // One command-line argument is one side: a space is part of a name.
    assert_eq!(parse_side_arg("my db:main"), Ok(there("my db", "main")));
    assert_eq!(parse_side_arg(r#""a:b":x"#), Ok(there("a:b", "x")));
    assert_eq!(parse_side_arg(" public "), Ok(here("public")));
    assert!(parse_side_arg("").is_err());
    // SQL files: a path, quoted when it has a space.
    let files = |p: &str| Side::Files(p.into());
    assert_eq!(
        parse_sides(r#"main ./schema/"#),
        Ok((Some(here("main")), files("./schema/")))
    );
    assert_eq!(
        parse_sides(r#""./my schema/" init.sql"#),
        Ok((Some(files("./my schema/")), files("init.sql")))
    );
    assert_eq!(
        parse_sides("staging:a/b"),
        Ok((None, there("staging", "a/b")))
    );
    assert_eq!(parse_side_arg("./a b/c.sql"), Ok(files("./a b/c.sql")));
    assert_eq!(
        parse_sides(&files("./my schema/").label()),
        Ok((None, files("./my schema/")))
    );
    // The command.
    assert!(matches!(
        crate::files::parse_command(":diff public other"),
        Ok(crate::files::Command::SchemaDiff { left: Some(_), .. })
    ));
    assert!(crate::files::parse_command(":diff").is_err());
    assert!(matches!(
        crate::files::parse_command(":compare"),
        Ok(crate::files::Command::Compare { .. })
    ));
}

/// `main` and an attached `next` that differ: a table each side lacks,
/// one changed (a column added, one made nullable, an index).
const SCHEMA: &[&str] = &[
    "create table users(id integer primary key, email text not null, legacy integer)",
    "create table orders(id integer primary key, user_id integer references users(id))",
    "create table gone(id integer)",
    "attach database ':memory:' as next",
    "create table next.users(id integer primary key, email text, name text default 'x')",
    "create index next.users_name on users(name)",
    "create table next.orders(id integer primary key, user_id integer references users(id))",
    "create table next.audit(at text not null)",
];

fn status(s: &Screen) -> String {
    match &s.app.status {
        Some(Outcome::Info(m) | Outcome::Error(m)) => m.clone(),
        _ => String::new(),
    }
}

fn typed(s: &mut Screen, text: &str) {
    for c in text.chars() {
        s.key(KeyCode::Char(c));
    }
}

#[tokio::test]
async fn diff_of_two_sqlite_databases_in_the_app() {
    let mut s = Screen::new(120, 40, SCHEMA).await;
    s.app.set_focus(Focus::Results);
    // Typed in the palette, as a user would.
    s.key(KeyCode::Char(':'));
    typed(&mut s, "diff main next");
    s.key(KeyCode::Enter);
    s.settle().await;
    s.draw();
    assert!(
        matches!(s.app.tabs[s.app.tab].view, View::SchemaDiff(_)),
        "{}",
        status(&s)
    );
    assert_eq!(s.app.tabs[s.app.tab].name, "diff next");
    assert!(
        s.app.tabs[s.app.tab]
            .editor
            .text()
            .contains("run :diff main next to read it again"),
        "kept after a restart"
    );
    assert_eq!(s.app.focus, Focus::Results);
    let st = status(&s);
    assert!(
        st.contains("main → next: 1 added, 1 removed, 1 changed, 1 alike"),
        "{st}"
    );
    let screen = s.screen();
    for want in [
        "Schema diff · main → next · 3 tables differ",
        "main → next  ·  1 added · 1 removed · 1 changed · 1 alike (u lists them)",
        "+ audit",
        "- gone",
        "~ users",
        "~ users   +2 -1 ~1",
        // The first table's details: added, shown whole.
        "Only in next: added",
        "at TEXT NOT NULL",
    ] {
        assert!(screen.contains(want), "{want:?} not on the page:\n{screen}");
    }
    assert!(
        !screen.contains("= orders"),
        "alike tables hidden:\n{screen}"
    );
    // Down to users: each change, left above right.
    s.key(KeyCode::Char('j'));
    s.key(KeyCode::Char('j'));
    let screen = s.screen();
    for want in [
        "left: main · right: next · 2 added, 1 removed, 1 changed",
        "Columns",
        "  + name TEXT DEFAULT 'x'",
        "  - legacy INTEGER",
        "  ~ email: nullability",
        "      left   email TEXT NOT NULL",
        "      right  email TEXT",
        "Indexes",
        "  + users_name (name)",
    ] {
        assert!(screen.contains(want), "{want:?} not on the page:\n{screen}");
    }
    // `u` lists the alike ones; `/` filters by name.
    s.key(KeyCode::Char('u'));
    assert!(s.screen().contains("= orders"), "{}", s.screen());
    assert!(s.screen().contains("(u hides them)"));
    s.key(KeyCode::Char('/'));
    typed(&mut s, "ord");
    s.key(KeyCode::Enter);
    let screen = s.screen();
    assert!(
        screen.contains("= orders") && !screen.contains("~ users"),
        "{screen}"
    );
    assert!(screen.contains("Alike on both sides."), "{screen}");
    s.key(KeyCode::Esc);
    assert!(s.screen().contains("~ users"), "Esc clears the filter");
    // Tab and Shift+Tab switch between the list and the details; the
    // keys stay on the page.
    for k in [
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::BackTab,
        KeyCode::Tab,
    ] {
        s.key(k);
        assert_eq!(s.app.focus, Focus::Results, "{k:?}");
    }
    // `?` lists the page's keys first.
    s.key(KeyCode::Char('?'));
    let keys = s.screen();
    assert!(keys.contains("Schema diff"), "{keys}");
    assert!(keys.contains("Show or hide the tables alike"), "{keys}");
    s.app.dismiss_overlays();
    // `s`: the script, in a new tab for this connection, not run.
    let tabs = s.app.tabs.len();
    s.app.set_focus(Focus::Results);
    s.key(KeyCode::Char('s'));
    assert_eq!(s.app.tabs.len(), tabs + 1, "{}", status(&s));
    let tab = &s.app.tabs[s.app.tab];
    assert_eq!(tab.name, "script next");
    assert_eq!(tab.session, Some(0));
    assert!(tab.running.is_none(), "nothing runs");
    let text = tab.editor.text();
    for want in [
        "-- Turns \"main\" into \"next\" (SQLite)",
        "CREATE TABLE \"main\".\"audit\"",
        "ALTER TABLE \"main\".\"users\" ADD COLUMN \"name\" TEXT DEFAULT 'x';",
        "CREATE INDEX \"main\".\"users_name\" ON \"users\" (\"name\");",
        "SQLite can't change a column in place (nullability)",
        "-- DROP TABLE \"main\".\"gone\";",
    ] {
        assert!(text.contains(want), "{want:?} not in the script:\n{text}");
    }
    assert!(status(&s).contains("Nothing has run"), "{}", status(&s));
}

#[tokio::test]
async fn alike_sides_errors_and_cancelling() {
    let mut s = Screen::new(120, 40, &["create table t(id integer primary key)"]).await;
    s.app.run(vec![
        "attach database ':memory:' as copy".into(),
        "create table copy.t(id integer primary key)".into(),
    ]);
    s.settle().await;
    // One side: the schema in view (the catalog's selection is on `main`).
    s.expand_catalog().await;
    s.select("main");
    s.app.run_command(":diff copy");
    s.settle().await;
    s.draw();
    let st = status(&s);
    assert!(
        st.contains("main and copy are alike: 1 table, no differences"),
        "{st}"
    );
    let screen = s.screen();
    assert!(screen.contains("main and copy are alike."), "{screen}");
    assert!(
        screen.contains("1 table on the left, 1 table on the right"),
        "{screen}"
    );
    // Its script says there is nothing to do.
    s.app.set_focus(Focus::Results);
    s.key(KeyCode::Char('s'));
    assert!(
        s.app.tabs[s.app.tab]
            .editor
            .text()
            .contains("nothing to do"),
        "{}",
        status(&s)
    );
    // Errors are messages.
    s.app.run_command(":diff main nowhere");
    s.settle().await;
    let st = status(&s);
    assert!(
        st.contains("Schema diff: nowhere: No schema named nowhere; there are: main, copy"),
        "{st}"
    );
    s.app.run_command(":diff nobody:main");
    assert!(
        status(&s).contains("No connection named nobody"),
        "{}",
        status(&s)
    );
    s.app.run_command(":diff a b c");
    assert!(status(&s).contains("Compare two schemas"), "{}", status(&s));
    // The script key outside a diff's tab.
    s.app.new_tab(None);
    s.app.perform(crate::actions::Action::SchemaDiffScript);
    assert!(
        status(&s).contains("No schema diff in this tab"),
        "{}",
        status(&s)
    );
    // Esc while reading: cancelled, no tab.
    let tabs = s.app.tabs.len();
    s.app.run_command(":diff main copy");
    assert!(s.app.schema_diff_job.is_some());
    s.app.run_command(":diff main copy");
    assert!(status(&s).contains("being read"), "one at a time");
    s.app.on_event(crossterm::event::Event::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    s.settle().await;
    assert!(s.app.schema_diff_job.is_none());
    assert_eq!(s.app.tabs.len(), tabs, "{}", status(&s));
    assert_eq!(status(&s), "Schema diff cancelled");
}

#[tokio::test]
async fn a_saved_connection_is_opened_for_the_reading_and_closed() {
    let dir = std::env::temp_dir().join(format!("tablecli-diff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("staging.db");
    let _ = std::fs::remove_file(&file);
    let mut s = Screen::new(120, 40, &["create table users(id integer primary key)"]).await;
    let path = file.display().to_string().replace('\'', "''");
    s.app.run(vec![
        format!("attach database '{path}' as st"),
        "create table st.users(id integer primary key, email text)".into(),
        "detach database st".into(),
    ]);
    s.settle().await;
    let adapter = crate::registry::by_id("sqlite").expect("sqlite");
    let mut values = tablecli_core::OptionValues::new();
    values.insert("path".into(), file.display().to_string());
    let id = s.app.add_session(
        crate::app::Session {
            adapter,
            label: "staging: db".into(),
            profile_id: Some("staging-test".into()),
            values,
            adhoc_secrets: Default::default(),
            conn: None,
            connecting: false,
            removed: false,
            tabs_restored: false,
            prefetched: 0,
            prefetched_all: false,
            password_command: None,
            secrets_of: None,
        },
        false,
    );
    s.app.catalog.select_session(0);
    s.app.run_command(r#":diff main "staging: db":main"#);
    s.settle().await;
    let st = status(&s);
    assert!(
        st.contains("main → \"staging: db\":main: 0 added, 0 removed, 1 changed"),
        "{st}"
    );
    assert!(
        s.app.sessions[id].conn.is_none(),
        "opened for the reading only, not in the catalog"
    );
    // Case doesn't matter when only one connection has the name.
    s.app.run_command(r#":diff "STAGING: DB":main"#);
    s.settle().await;
    assert!(status(&s).contains("1 changed"), "{}", status(&s));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder of SQL files as a side, in the app: applied in name order to
/// an in-memory database and compared with `main`; one side alone is
/// compared with the schema in view.
#[tokio::test]
async fn a_folder_of_sql_files_as_a_side() {
    let dir = std::env::temp_dir().join(format!("tablecli-diff-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(
        dir.join("1.sql"),
        "create table users(id integer primary key, email text not null);",
    )
    .expect("write");
    std::fs::write(dir.join("2.sql"), "alter table users add column name text;").expect("write");
    let mut s = Screen::new(
        120,
        40,
        &["create table users(id integer primary key, email text not null)"],
    )
    .await;
    let folder = dir.display().to_string().replace('"', "\"\"");
    s.app.run_command(&format!(r#":diff main "{folder}""#));
    s.settle().await;
    let st = status(&s);
    assert!(st.contains("0 added, 0 removed, 1 changed"), "{st}");
    assert!(
        matches!(s.app.tabs[s.app.tab].view, View::SchemaDiff(_)),
        "{st}"
    );
    // The script adds the column the second file adds.
    s.app.set_focus(Focus::Results);
    s.key(KeyCode::Char('s'));
    let text = s.app.tabs[s.app.tab].editor.text();
    assert!(
        text.contains("ALTER TABLE \"main\".\"users\" ADD COLUMN \"name\" TEXT;"),
        "{text}"
    );
    // One side: the schema in view against the first file alone.
    s.app.run_command(&format!(r#":diff "{folder}/1.sql""#));
    s.settle().await;
    let st = status(&s);
    assert!(st.contains("are alike"), "{st}");
    // A failing file is a message naming it.
    std::fs::write(dir.join("3.sql"), "create table users(id integer);").expect("write");
    s.app.run_command(&format!(r#":diff main "{folder}""#));
    s.settle().await;
    let st = status(&s);
    assert!(st.contains("3.sql: statement 1 (line 1): "), "{st}");
    let _ = std::fs::remove_dir_all(&dir);
}
