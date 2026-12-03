//! The server's messages (`NOTICE`, `WARNING`, the lines of
//! `VACUUM VERBOSE`) as the results pane shows them: one per line,
//! severity first, with control characters made harmless. A statement
//! without a result set shows them under its outcome; one with rows gets a
//! page of them after its rows (see `Tab::pages`).

use tablecli_core::Message;

/// `text` with control characters made harmless as in a cell
/// ([`crate::ui::printable`]), its line breaks kept: an escape sequence
/// from the server must not reach the terminal.
pub(crate) fn harmless(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| {
            if c == '\n' {
                c
            } else {
                crate::ui::printable(c)
            }
        })
        .collect()
}

/// `messages` as lines, `SEVERITY: text` (a message's detail and hint on
/// lines of their own), and a last line for those not kept.
pub(crate) fn lines(messages: &[Message], dropped: u64) -> String {
    let mut out = String::new();
    for m in messages {
        if !out.is_empty() {
            out.push('\n');
        }
        if !m.severity.is_empty() {
            out.push_str(&harmless(&m.severity));
            out.push_str(": ");
        }
        out.push_str(&harmless(&m.text));
    }
    if dropped > 0 {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("… and ");
        out.push_str(&not_kept(dropped));
    }
    out
}

/// "1 more message not kept (…)", for those a statement didn't keep.
pub(crate) fn not_kept(n: u64) -> String {
    format!(
        "{n} more message{} not kept (a statement keeps the first {} messages, at most {} KiB)",
        if n == 1 { "" } else { "s" },
        tablecli_core::MAX_MESSAGES,
        tablecli_core::MAX_MESSAGE_BYTES / 1024
    )
}

/// "1 message", "3 messages".
pub(crate) fn count(n: u64) -> String {
    format!("{n} message{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_say_the_severity_first_and_what_was_not_kept() {
        let messages = [
            Message::new("NOTICE", "hello\nDETAIL: more"),
            Message::new("WARNING", "careful"),
        ];
        assert_eq!(
            lines(&messages, 0),
            "NOTICE: hello\nDETAIL: more\nWARNING: careful"
        );
        let text = lines(&messages[..1], 99_000);
        assert!(text.ends_with("… and 99000 more messages not kept (a statement keeps the first 1000 messages, at most 1024 KiB)"), "{text}");
        assert_eq!(count(1), "1 message");
        assert!(
            lines(&[], 1).starts_with("… and 1 more message not kept ("),
            "{}",
            lines(&[], 1)
        );
    }

    #[test]
    fn control_characters_are_made_harmless_and_line_breaks_kept() {
        let text = harmless("a\x1b]0;PWNED\x07b\r\nc\td\u{9b}2J");
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{text:?}"
        );
        assert_eq!(text.lines().count(), 2);
    }
}

/// The app shows what the server said: under a statement's outcome, or as
/// a page after its rows.
#[cfg(test)]
mod app_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tablecli_core::{Column, Error, ExecSummary, Message, ResultEvent, Value};

    use crate::app::{App, Focus, Msg, QueryMsg};

    fn app() -> App {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        app.tabs[0].running = Some(crate::app::Running::of(5));
        app
    }

    fn send(app: &mut App, msg: QueryMsg) {
        let tab = app.tabs[0].id;
        let run = app.tabs[0].run_id;
        app.on_msg(Msg::Query { tab, run, msg });
    }

    fn done(index: usize, has_result_set: bool, rows: u64, messages_dropped: u64) -> QueryMsg {
        QueryMsg::StatementDone {
            index,
            result: Ok(ExecSummary {
                has_result_set,
                rows,
                truncated: false,
                rows_affected: None,
                memory_capped: false,
                messages_dropped,
            }),
            elapsed: Duration::from_millis(1),
            transaction: None,
        }
    }

    fn message(text: &str) -> QueryMsg {
        QueryMsg::Event(ResultEvent::Message(Message::new("NOTICE", text)))
    }

    /// Statement `index` returning one row, with `notices` raised.
    fn rows_and(app: &mut App, index: usize, notices: &[&str]) {
        send(app, QueryMsg::Started { index });
        send(
            app,
            QueryMsg::Event(ResultEvent::Columns(vec![Column::new("n", "int")])),
        );
        for text in notices {
            send(app, message(text));
        }
        send(
            app,
            QueryMsg::Event(ResultEvent::Rows(vec![vec![Value::Int(1)].into()])),
        );
        send(app, done(index, true, 1, 0));
    }

    /// The screen, row by row.
    fn screen(app: &mut App) -> (String, ratatui::buffer::Buffer) {
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("test terminal");
        term.draw(|f| crate::ui::draw(f, app)).expect("draw");
        let buf = term.backend().buffer().clone();
        let text = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (text, buf)
    }

    #[test]
    fn a_statement_with_rows_and_a_notice_has_both_pages() {
        let mut a = app();
        rows_and(&mut a, 0, &["first", "second"]);
        let tab = &a.tabs[0];
        assert_eq!(tab.page_count(), 2, "a strip even for one statement");
        assert_eq!(tab.page(), 0, "the rows are shown first");
        let (text, _) = screen(&mut a);
        assert!(text.contains("#1 · 1 row"), "{text}");
        assert!(text.contains("#1 · 2 messages"), "{text}");
        assert!(!text.contains("NOTICE: first"), "{text}");
        // K shows the messages, as text that `y` copies.
        a.set_focus(Focus::Results);
        a.on_key(KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE));
        assert_eq!(a.tabs[0].page(), 1);
        assert_eq!(
            a.tabs[0].message_text(),
            Some("NOTICE: first\nNOTICE: second")
        );
        assert_eq!(a.scope(), crate::actions::Scope::Message);
        let (text, _) = screen(&mut a);
        assert!(text.contains("NOTICE: first"), "{text}");
        assert!(text.contains("NOTICE: second"), "{text}");
        // A statement without messages after it: its page comes after the
        // messages of the first.
        rows_and(&mut a, 1, &[]);
        assert_eq!(a.tabs[0].page_count(), 3);
        let (text, _) = screen(&mut a);
        let first = text.find("#1 · 2 messages").expect("note label");
        let second = text.find("#2 · 1 row").expect("second set");
        assert!(first < second, "{text}");
    }

    /// A page of messages is not a result to chart: the switch belongs to
    /// the rows' page, and the rows keep their chart meanwhile.
    #[test]
    fn a_page_of_messages_offers_no_chart() {
        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let mut a = app();
        rows_and(&mut a, 0, &["first"]);
        a.set_focus(Focus::Results);
        let (text, _) = screen(&mut a);
        assert!(text.contains("Grid │ Chart"), "{text}");
        a.on_key(key('p'));
        assert!(a.tabs[0].chart_shown(), "the rows as a chart");
        // The messages: text, without the switch, and not a chart.
        a.on_key(key('K'));
        assert_eq!(a.scope(), crate::actions::Scope::Message);
        assert!(!a.tabs[0].chart_shown());
        let (text, _) = screen(&mut a);
        assert!(text.contains("NOTICE: first"), "{text}");
        assert!(!text.contains("Grid │ Chart"), "{text}");
        // The switch's key there leaves the rows' page as it was.
        a.on_key(key('p'));
        assert_eq!(a.scope(), crate::actions::Scope::Message);
        a.on_key(key('J'));
        assert!(a.tabs[0].chart_shown(), "the rows are still a chart");
    }

    #[test]
    fn a_statement_without_rows_shows_its_messages_under_its_outcome() {
        let mut a = app();
        send(&mut a, QueryMsg::Started { index: 0 });
        send(&mut a, message("hello"));
        send(&mut a, done(0, false, 0, 0));
        let shown = a.tabs[0].view.message().map(|m| m.text.clone());
        let shown = shown.expect("a message");
        assert!(shown.starts_with("Statement 1/5: OK · "), "{shown}");
        assert!(shown.ends_with("\nNOTICE: hello"), "{shown}");
        assert_eq!(a.tabs[0].page_count(), 1, "no strip");
        // A statement without messages after it: the first's stay.
        send(&mut a, QueryMsg::Started { index: 1 });
        send(&mut a, done(1, false, 0, 0));
        let shown = a.tabs[0].view.message().map(|m| m.text.clone());
        let shown = shown.expect("a message");
        assert!(shown.contains("NOTICE: hello"), "{shown}");
        // Rows after them: the messages become a page before the rows.
        rows_and(&mut a, 2, &[]);
        assert_eq!(a.tabs[0].page_count(), 2);
        assert_eq!(a.tabs[0].page(), 1, "the rows shown");
        a.tabs[0].show_result(0);
        assert!(
            a.tabs[0]
                .message_text()
                .is_some_and(|t| t.contains("NOTICE: hello"))
        );
    }

    #[test]
    fn messages_before_an_error_are_shown_with_it() {
        let mut a = app();
        send(&mut a, QueryMsg::Started { index: 0 });
        send(&mut a, message("first"));
        send(
            &mut a,
            QueryMsg::StatementDone {
                index: 0,
                result: Err(Error::Query("ERROR: then this".into())),
                elapsed: Duration::ZERO,
                transaction: None,
            },
        );
        let shown = a.tabs[0].view.message().map(|m| m.text.clone());
        assert_eq!(
            shown.as_deref(),
            Some("Statement 1/5 failed: ERROR: then this\n\nNOTICE: first")
        );
    }

    #[test]
    fn messages_not_kept_are_counted() {
        let mut a = app();
        send(&mut a, QueryMsg::Started { index: 0 });
        send(&mut a, message("kept"));
        send(&mut a, done(0, false, 0, 99_000));
        let shown = a.tabs[0].view.message().map(|m| m.text.clone());
        assert!(
            shown.is_some_and(|t| t.contains("… and 99000 more messages not kept")),
            "{:?}",
            a.tabs[0].view.message()
        );
    }

    /// An escape sequence in a notice is shown as a cell shows one: each
    /// control character as `�`, none on screen.
    #[test]
    fn a_notice_with_an_escape_sequence_is_shown_harmless() {
        let mut a = app();
        let nasty = "a\x1b]0;PWNED\x07b\x1b[31mc\x1b[2Jd\te\rf\u{9b}2Jg\u{85}h";
        send(&mut a, QueryMsg::Started { index: 0 });
        send(
            &mut a,
            QueryMsg::Event(ResultEvent::Message(Message::new(nasty, nasty))),
        );
        send(&mut a, done(0, false, 0, 0));
        rows_and(&mut a, 1, &[nasty]);
        for page in [0, 2] {
            a.tabs[0].show_result(page);
            let (text, buf) = screen(&mut a);
            let area = buf.area;
            for y in area.top()..area.bottom() {
                for x in area.left()..area.right() {
                    let symbol = buf[(x, y)].symbol();
                    assert!(
                        !symbol.chars().any(char::is_control),
                        "page {page}: {:?} at {x},{y}",
                        symbol
                    );
                }
            }
            assert!(text.contains("a�]0;PWNED�b�[31mc"), "page {page}:\n{text}");
        }
    }
}

/// Against a real Postgres (`crate::testdb`; skipped without one): what
/// the server says reaches the screen.
#[cfg(all(test, feature = "postgres"))]
mod postgres_tests {
    use std::sync::Arc;

    use tokio::sync::mpsc::UnboundedReceiver;

    use crate::app::{App, Msg};

    async fn open() -> Option<(tablecli_testdb::TestDb, App, UnboundedReceiver<Msg>)> {
        let db = tablecli_testdb::postgres().await?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            Arc::new(tablecli_store::MemoryStore::default()),
        );
        let adapter = crate::registry::by_id("postgres").expect("adapter built in");
        let parsed = adapter.parse_target(&db.url).expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        crate::test_support::pump_until(&mut app, &mut rx, "the connection", |a| {
            a.active
                .and_then(|s| a.sessions.get(s))
                .is_some_and(|s| s.conn.is_some())
        })
        .await;
        crate::test_support::settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        Some((db, app, rx))
    }

    async fn run(app: &mut App, rx: &mut UnboundedReceiver<Msg>, sql: &[&str]) {
        app.run(sql.iter().map(|s| (*s).to_owned()).collect());
        crate::test_support::settle(app, rx).await;
    }

    fn shown(app: &App) -> String {
        app.tabs[app.tab]
            .view
            .message()
            .map(|m| m.text.clone())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn notices_vacuum_verbose_and_a_query_that_raises_them() {
        let Some((_db, mut app, mut rx)) = open().await else {
            return;
        };
        // A DO block: under its outcome.
        run(
            &mut app,
            &mut rx,
            &["DO $$ BEGIN RAISE NOTICE 'hello from %', 'plpgsql'; END $$"],
        )
        .await;
        let text = shown(&app);
        assert!(text.starts_with("OK · "), "{text}");
        assert!(text.contains("\nNOTICE: hello from plpgsql"), "{text}");
        // VACUUM VERBOSE: its lines.
        let table = format!("tablecli_app_vacuum_{}", std::process::id());
        run(
            &mut app,
            &mut rx,
            &[
                &format!("DROP TABLE IF EXISTS {table}"),
                &format!("CREATE TABLE {table} AS SELECT generate_series(1, 10) AS n"),
            ],
        )
        .await;
        run(&mut app, &mut rx, &[&format!("VACUUM VERBOSE {table}")]).await;
        let text = shown(&app);
        assert!(text.contains("\nINFO: "), "{text}");
        assert!(text.contains(&table), "{text}");
        // A query whose rows raise notices: its rows, then a page of them.
        let function = format!("tablecli_app_noisy_{}", std::process::id());
        run(
            &mut app,
            &mut rx,
            &[&format!(
                "CREATE OR REPLACE FUNCTION {function}(i int) RETURNS int LANGUAGE plpgsql AS \
                 $$ BEGIN RAISE NOTICE 'row %', i; RETURN i; END $$"
            )],
        )
        .await;
        run(
            &mut app,
            &mut rx,
            &[&format!(
                "SELECT {function}(i) FROM generate_series(1, 3) AS i"
            )],
        )
        .await;
        let tab = &mut app.tabs[app.tab];
        assert_eq!(tab.results().loaded_rows(), 3);
        assert_eq!(tab.page_count(), 2);
        tab.show_result(1);
        assert_eq!(
            tab.message_text(),
            Some("NOTICE: row 1\nNOTICE: row 2\nNOTICE: row 3")
        );
        run(
            &mut app,
            &mut rx,
            &[
                &format!("DROP FUNCTION {function}(int)"),
                &format!("DROP TABLE {table}"),
            ],
        )
        .await;
    }

    /// 100,000 notices: the first 1,000, then how many more came.
    #[tokio::test]
    async fn a_loop_of_notices_ends_with_the_count() {
        let Some((_db, mut app, mut rx)) = open().await else {
            return;
        };
        run(
            &mut app,
            &mut rx,
            &["DO $$ BEGIN FOR i IN 1..100000 LOOP RAISE NOTICE 'n %', i; END LOOP; END $$"],
        )
        .await;
        let text = shown(&app);
        assert_eq!(
            text.lines().filter(|l| l.starts_with("NOTICE: ")).count(),
            1000
        );
        assert!(
            text.contains("NOTICE: n 1000\n"),
            "{}",
            &text[text.len() - 200..]
        );
        assert!(text.ends_with("… and 99000 more messages not kept (a statement keeps the first 1000 messages, at most 1024 KiB)"), "{}", &text[text.len() - 200..]);
    }
}
