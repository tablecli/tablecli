//! The panel shown instead of a cell edit or a delete on a database whose
//! rows change by mutation (`crate::mutation`): a title saying what was
//! asked, why it isn't done in the grid, the statement to run instead
//! (coloured as the editor colours it, cut to the room there is), what to
//! know about its `WHERE`, and the keys.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Paragraph, Wrap};
use tablecli_core::Dialect;

use super::dashboard::wrap;
use super::modal::{Modal, Size, hint};
use crate::app::App;
use crate::mutation::Mutation;

/// The panel's widest: past it, lines get long to read.
const WIDTH: u16 = 78;

/// The panel's title.
pub(crate) fn title(m: &Mutation) -> String {
    let db = if m.database.is_empty() {
        "These".to_owned()
    } else {
        crate::messages::harmless(&m.database)
    };
    match m.column {
        Some(_) => format!("{db} rows aren't edited in place"),
        None => format!("{db} rows aren't deleted in place"),
    }
}

/// Why, in plain words.
fn why(m: &Mutation) -> String {
    let db = if m.database.is_empty() {
        "this database"
    } else {
        m.database.as_str()
    };
    format!(
        "An UPDATE or a DELETE on {db} is a mutation: in the background, it rewrites \
         every data part that holds a matching row. And a table's key doesn't make its \
         rows unique, so one row can't always be singled out."
    )
}

/// The lines under the statement, each with its style.
fn notes(m: &Mutation, theme: &super::theme::Theme) -> Vec<(String, Style)> {
    let w = &m.written;
    let mut out = Vec::new();
    if w.unnamed {
        out.push((
            "No value of the row can be compared as written: replace WHERE 0 with \
             conditions that name it."
                .to_owned(),
            theme.error,
        ));
    } else {
        let this = if m.rows == 1 {
            "this row"
        } else {
            "these rows"
        };
        let by = if w.by_key.is_empty() {
            "it names the row by every column shown, which needn't be unique".to_owned()
        } else {
            format!(
                "the sorting key ({}) doesn't make rows unique",
                w.by_key.join(", ")
            )
        };
        out.push((
            format!("It may match more than {this}: {by}."),
            theme.accent,
        ));
    }
    if !w.left_out.is_empty() {
        let list: Vec<String> = w
            .left_out
            .iter()
            .map(|(name, why)| format!("{} ({why})", crate::messages::harmless(name)))
            .collect();
        out.push((
            format!("Left out of the WHERE: {}.", list.join(", ")),
            theme.dim,
        ));
    }
    if w.key_column
        && let Some(c) = &m.column
    {
        out.push((
            format!(
                "{} is in the sorting key, which ClickHouse refuses to UPDATE.",
                crate::messages::harmless(c)
            ),
            theme.error,
        ));
    }
    out.push((
        "It runs in the background; the dashboard's Mutations page follows it.".to_owned(),
        theme.dim,
    ));
    out
}

pub(crate) fn draw(frame: &mut Frame<'_>, app: &mut App, m: &Mutation) {
    let theme = app.theme.clone();
    let screen = frame.area();
    let width = WIDTH.min(screen.width.saturating_sub(4)).max(20);
    // Inside the border, a column of margin on each side.
    let text_w = usize::from(width.saturating_sub(4));
    let why = wrap(&why(m), text_w);
    let label = match (&m.column, m.rows) {
        (Some(c), _) => format!("To change {} yourself, run:", crate::messages::harmless(c)),
        (None, 1) => "To delete this row yourself, run:".to_owned(),
        (None, n) => format!("To delete these {n} rows yourself, run:"),
    };
    let notes: Vec<(String, Style)> = notes(m, &theme)
        .into_iter()
        .flat_map(|(text, style)| {
            wrap(&text, text_w)
                .into_iter()
                .map(move |line| (line, style))
        })
        .collect();
    // The statement, indented two more columns, wrapped.
    let statement = Paragraph::new(super::editor::sql_text(
        &m.written.shown,
        Dialect::ClickHouse,
        &theme.syntax,
    ))
    .wrap(Wrap { trim: false });
    let statement_w = width.saturating_sub(6);
    let statement_rows = u16::try_from(statement.line_count(statement_w)).unwrap_or(u16::MAX);
    // Rows other than the statement's: the margin, why, a gap, the
    // label, a gap, the notes, and the border.
    let fixed = u16::try_from(why.len() + notes.len() + 4).unwrap_or(u16::MAX) + 2;
    let room = screen.height.saturating_sub(2).saturating_sub(fixed).max(1);
    let cut = statement_rows > room;
    let shown_rows = if cut {
        room.saturating_sub(1).max(1)
    } else {
        statement_rows
    };
    let height = fixed + shown_rows + u16::from(cut);
    let (_, inner) = Modal::new(title(m), Size::Fit(width, height))
        .hints(vec![
            hint("⏎", "open in a new tab").primary(),
            hint("c", "copy"),
            hint("Esc", "close"),
        ])
        .draw(frame, app);
    let x = inner.x + 1;
    let mut y = inner.y + 1;
    let buf = frame.buffer_mut();
    let put = |buf: &mut ratatui::buffer::Buffer, y: u16, text: &str, style: Style| {
        super::put_in(buf, inner, x, y, text, text_w, style);
    };
    for line in &why {
        put(buf, y, line, Style::default());
        y += 1;
    }
    y += 1;
    put(buf, y, &label, theme.dim);
    y += 1;
    let area = Rect::new(x + 2, y, statement_w, shown_rows).intersection(inner);
    frame.render_widget(statement, area);
    y += shown_rows;
    let buf = frame.buffer_mut();
    if cut {
        put(
            buf,
            y,
            "  … the whole statement goes to the tab and the clipboard",
            theme.dim,
        );
        y += 1;
    }
    y += 1;
    for (line, style) in &notes {
        put(buf, y, line, *style);
        y += 1;
    }
}
