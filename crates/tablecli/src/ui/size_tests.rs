//! Sizes past what 16-bit screen arithmetic holds: a result wider than
//! 65,535 columns of text, a tab name as long, a very wide terminal.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use tablecli_core::{Column, Value};

use super::results::Results;
use super::theme::Theme;

/// `n` columns with 40-character names, one row.
fn wide_result(n: usize) -> Results {
    let mut r = Results::default();
    r.set_columns(
        (0..n)
            .map(|i| Column::new(format!("{:_<40}", format!("column_{i:04}")), "text"))
            .collect(),
    );
    r.append(vec![
        (0..n)
            .map(|i| Value::text(format!("{:x<40}", i)))
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    ]);
    r
}

/// Draws `r` and returns its first line (the column names).
fn header(r: &mut Results, width: u16) -> String {
    let area = Rect::new(0, 0, width, 10);
    let mut buf = Buffer::empty(area);
    r.render(area, &mut buf, &Theme::default());
    (0..width).map(|x| buf[(x, 0)].symbol()).collect()
}

/// The selected column is among those drawn, and its name is on screen.
fn assert_selected_shown(r: &mut Results, width: u16) {
    let line = header(r, width);
    let col = r.cursor_col();
    let (_, offset, visible) = r.col_scroll();
    assert!(
        (offset..offset + visible).contains(&col),
        "column {col} not in the {visible} drawn from {offset}"
    );
    let name = format!("column_{col:04}");
    assert!(line.contains(&name), "{name} not in {line:?}");
}

#[test]
fn many_wide_columns_keep_the_selected_one_on_screen() {
    // 1,700 columns of 40 characters: 71,400 columns of text with the gaps.
    let mut r = wide_result(1_700);
    assert_selected_shown(&mut r, 120);
    r.last_col();
    assert_selected_shown(&mut r, 120);
    assert_eq!(r.cursor_col(), 1_699);
    r.move_by(0, -1);
    assert_selected_shown(&mut r, 120);
    r.first_col();
    assert_selected_shown(&mut r, 120);
    for _ in 0..5 {
        r.move_by(0, 1);
        assert_selected_shown(&mut r, 120);
    }
    // Far to the right by steps, then a jump back to the middle.
    r.move_by(0, 1_640);
    assert_selected_shown(&mut r, 120);
    r.jump_to(0, 850);
    assert_selected_shown(&mut r, 120);
    // A terminal too narrow for even one whole column.
    r.last_col();
    assert_selected_shown(&mut r, 30);
}

#[test]
fn a_terminal_wider_than_1191_columns_draws_its_status_bar() {
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = crate::app::App::new(
        tx,
        None,
        None,
        std::sync::Arc::new(tablecli_store::MemoryStore::default()),
    );
    app.dismiss_overlays();
    // The status bar gave its message 55% of the width, computed in 16 bits.
    app.status = Some(crate::app::Outcome::Info("x".repeat(3_000)));
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(2_000, 20))
        .expect("test terminal");
    term.draw(|f| super::draw(f, &mut app)).expect("draw");
    let buf = term.backend().buffer();
    let last: String = (0..2_000).map(|x| buf[(x, 19)].symbol()).collect();
    assert!(last.contains("xxxx"), "{}", last.trim_end());
    assert!(
        last.contains("Next pane"),
        "the hints too: {}",
        last.trim_end()
    );
}

#[test]
fn a_tab_named_past_65535_columns_is_drawn_cut() {
    use super::tabstrip::{TabLabel, TabStrip};
    let long = "t".repeat(70_000);
    let labels = vec![TabLabel::new(long), TabLabel::new(" next ")];
    let strip = TabStrip {
        labels: &labels,
        active: 1,
        close: true,
        add: true,
    };
    let area = Rect::new(0, 0, 80, 1);
    let mut buf = Buffer::empty(area);
    let hits = strip.render(area, &mut buf, &Theme::default());
    assert!(!hits.is_empty());
    let line: String = (0..80).map(|x| buf[(x, 0)].symbol()).collect();
    assert!(line.contains("next"), "{line}");
}

#[test]
fn the_completion_popup_stays_on_a_short_screen() {
    use super::complete::{Candidate, Completion};
    let c = Completion {
        items: (0..10)
            .map(|i| Candidate {
                text: format!("candidate_{i}"),
                label: "col",
            })
            .collect(),
        selected: 9,
        prefix_chars: 0,
    };
    for (w, h) in [(1, 1), (20, 3), (80, 7), (2_000, 50)] {
        let screen = Rect::new(0, 0, w, h);
        for y in [0, h / 2, h - 1] {
            for x in [0, w / 2, w - 1] {
                let mut buf = Buffer::empty(screen);
                c.render(x, y, screen, &mut buf, &Theme::default());
                if h >= 7 {
                    let text: String = (0..h)
                        .flat_map(|y| (0..w).map(move |x| (x, y)))
                        .map(|p| buf[p].symbol().to_owned())
                        .collect();
                    assert!(
                        text.contains("candidate_9"),
                        "the selected one, {w}×{h} at {x},{y}"
                    );
                }
            }
        }
    }
}
