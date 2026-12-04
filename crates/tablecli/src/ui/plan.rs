//! A query plan in the overlay: the text is one line per step (what `c`
//! copies), drawn so that a step wider than the overlay goes on under its
//! own text, the tree's lines of the levels above carried down beside it,
//! instead of from the left margin through the tree.

use ratatui::text::Line;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The mark of the heaviest step, at the end of its line; it stays on the
/// step's first line.
const MARK: &str = "  ◀ most work";

/// The fewest columns a step's text keeps beside the tree. When the tree
/// leaves fewer (a plan hundreds of levels deep), the line wraps from the
/// left margin like plain text.
const MIN_TEXT: usize = 16;

/// The tree's part of `line` (its indentation and branch, or MySQL's
/// indentation and arrow) and what a line that continues the step puts in
/// its place: the vertical lines of the levels above, spaces elsewhere.
fn tree_part(line: &str) -> (&str, String) {
    let end = line
        .char_indices()
        .find(|(_, c)| !matches!(c, ' ' | '│' | '├' | '└' | '─'))
        .map_or(line.len(), |(i, _)| i);
    let end = if line[end..].starts_with("-> ") {
        end + "-> ".len()
    } else {
        end
    };
    let tree = &line[..end];
    let under = tree
        .chars()
        .map(|c| {
            if matches!(c, '│' | '├') {
                '│'
            } else {
                ' '
            }
        })
        .collect();
    (tree, under)
}

/// Where a line of `text` (wider than `budget` columns) ends, and where
/// the next starts: between figures (after a ` · `, or before the two
/// spaces that open a step's figures) when one fits, else at a space,
/// else after the last character that fits (at least one).
fn break_at(text: &str, budget: usize) -> (usize, usize) {
    let mut fit = 0;
    let mut width = 0;
    for (i, c) in text.char_indices() {
        width += c.width().unwrap_or(0);
        if width > budget {
            break;
        }
        fit = i + c.len_utf8();
    }
    // A separator may end just past the edge: what is drawn of it fits.
    let mut ext = (fit + " · ".len()).min(text.len());
    while !text.is_char_boundary(ext) {
        ext -= 1;
    }
    let head = &text[..ext];
    let between = [
        head.rfind(" · ").map(|i| (i + " ·".len(), i + " · ".len())),
        head.rfind("  (").map(|i| (i, i + "  ".len())),
    ];
    let at = between
        .into_iter()
        .flatten()
        .filter(|(end, _)| *end > 0 && *end <= fit)
        .max()
        .or_else(|| {
            let space = if text[fit..].starts_with(' ') {
                Some(fit)
            } else {
                text[..fit].rfind(' ')
            };
            space.filter(|i| *i > 0).map(|i| (i, i + 1))
        });
    let Some((end, next)) = at else {
        let end = if fit == 0 {
            text.chars().next().map_or(0, char::len_utf8)
        } else {
            fit
        };
        return (end, end);
    };
    // No spaces at the end of the line or at the start of the next.
    let end = text[..end].trim_end().len().max(1);
    let next = next + (text[next..].len() - text[next..].trim_start_matches(' ').len());
    (end, next)
}

/// What a drawn row of a step starts with.
#[derive(Clone, Copy)]
enum Lead {
    /// Nothing: the line as it is, or a piece of a line too deep to wrap
    /// beside its tree.
    Bare,
    /// The step's tree (its first row).
    Tree,
    /// The vertical lines carried down (the rows after).
    Under,
}

/// One drawn row: its lead, the bytes of the line it shows, and whether
/// the mark follows.
#[derive(Clone, Copy)]
struct Piece {
    lead: Lead,
    start: usize,
    end: usize,
    mark: bool,
}

/// `line` without control characters (drawn as symbols); borrowed when it
/// has none, as nearly every line.
fn printable(line: &str) -> std::borrow::Cow<'_, str> {
    if line.chars().any(char::is_control) {
        line.chars()
            .map(super::printable)
            .collect::<String>()
            .into()
    } else {
        line.into()
    }
}

/// The rows `line` is drawn in, `width` columns wide, into `out`. Returns
/// the length of the line's tree part.
fn layout(line: &str, width: usize, out: &mut Vec<Piece>) -> usize {
    out.clear();
    let whole = |out: &mut Vec<Piece>| {
        out.push(Piece {
            lead: Lead::Bare,
            start: 0,
            end: line.len(),
            mark: false,
        });
    };
    if width == 0 || line.width() <= width {
        whole(out);
        return 0;
    }
    let (tree, _) = tree_part(line);
    let indent = tree.width();
    if width < indent + MIN_TEXT {
        // Pieces of at most `width` columns (a character wider than that
        // alone).
        let (mut start, mut used) = (0, 0);
        for (i, c) in line.char_indices() {
            let w = c.width().unwrap_or(0);
            if used + w > width && i > start {
                out.push(Piece {
                    lead: Lead::Bare,
                    start,
                    end: i,
                    mark: false,
                });
                (start, used) = (i, 0);
            }
            used += w;
        }
        out.push(Piece {
            lead: Lead::Bare,
            start,
            end: line.len(),
            mark: false,
        });
        return 0;
    }
    let room = width - indent;
    let step_end = line.strip_suffix(MARK).map_or(line.len(), str::len);
    let marked = step_end < line.len();
    let mut start = tree.len();
    let mut first = true;
    while first || start < step_end {
        let rest = &line[start..step_end];
        let budget = if first && marked {
            room - MARK.width()
        } else {
            room
        };
        let (end, next) = if rest.width() <= budget {
            (rest.len(), rest.len())
        } else {
            break_at(rest, budget)
        };
        out.push(Piece {
            lead: if first { Lead::Tree } else { Lead::Under },
            start,
            end: start + end,
            mark: first && marked,
        });
        start += next;
        first = false;
    }
    tree.len()
}

/// How many rows the plan `text` takes, drawn `width` columns wide.
pub(crate) fn rows(text: &str, width: usize) -> usize {
    let mut pieces = Vec::new();
    text.lines()
        .map(|raw| {
            layout(&printable(raw), width, &mut pieces);
            pieces.len()
        })
        .sum()
}

/// The rows of the plan `text` drawn `width` columns wide, from row
/// `skip`, at most `take` of them. Only those are built: a plan of
/// thousands of steps is laid out on every frame, not copied.
pub(crate) fn window(text: &str, width: usize, skip: usize, take: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    let mut pieces = Vec::new();
    let mut row = 0;
    for raw in text.lines() {
        if out.len() >= take {
            break;
        }
        let line = printable(raw);
        let tree_len = layout(&line, width, &mut pieces);
        if row + pieces.len() <= skip {
            row += pieces.len();
            continue;
        }
        let under = if tree_len > 0 {
            tree_part(&line).1
        } else {
            String::new()
        };
        for p in &pieces {
            if row >= skip && out.len() < take {
                let lead = match p.lead {
                    Lead::Bare => "",
                    Lead::Tree => &line[..tree_len],
                    Lead::Under => under.as_str(),
                };
                let mark = if p.mark { MARK } else { "" };
                out.push(Line::raw(format!("{lead}{}{mark}", &line[p.start..p.end])));
            }
            row += 1;
        }
    }
    out
}

/// Every row of the plan `text` drawn `width` columns wide.
#[cfg(test)]
fn lines(text: &str, width: usize) -> Vec<Line<'static>> {
    window(text, width, 0, usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(text: &str, width: usize) -> Vec<String> {
        lines(text, width)
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    /// The part of a step that goes over continues under the step's own
    /// text, with the vertical lines of the levels above, breaking
    /// between figures; the mark stays on the first line.
    #[test]
    fn a_long_step_wraps_under_itself() {
        let text = "Hash Join  (cost 30.0 · ~10 rows · Hash Cond: (a.id = b.a_id))\n\
                    ├─ Seq Scan on a  (cost 22.0 · ~1000 rows · Filter: (a.flag AND (a.n > 5)))  ◀ most work\n\
                    │  └─ Sort  (cost 1.0 · Sort Key: a.n)\n\
                    └─ Hash  (cost 5.0)";
        assert_eq!(
            drawn(text, 40),
            [
                "Hash Join  (cost 30.0 · ~10 rows ·",
                "Hash Cond: (a.id = b.a_id))",
                "├─ Seq Scan on a  ◀ most work",
                "│  (cost 22.0 · ~1000 rows ·",
                "│  Filter: (a.flag AND (a.n > 5)))",
                "│  └─ Sort  (cost 1.0 · Sort Key: a.n)",
                "└─ Hash  (cost 5.0)",
            ]
        );
        // The last step at its level: spaces where its branch was.
        assert_eq!(
            drawn(
                "x\n└─ Index Scan using t_pkey on t  (cost 8.3 · ~1 rows)",
                30
            ),
            [
                "x",
                "└─ Index Scan using t_pkey on",
                "   t  (cost 8.3 · ~1 rows)",
            ]
        );
    }

    /// A figure wider than the room breaks at a space, then anywhere; a
    /// line that fits is left alone.
    #[test]
    fn figures_break_at_spaces_then_anywhere() {
        let a = "a".repeat(29);
        let text = format!("└─ Seq Scan  (Filter: ((name)::text ~~ '{a}'::text))");
        assert_eq!(
            drawn(&text, 30),
            [
                "└─ Seq Scan".to_owned(),
                "   (Filter: ((name)::text ~~".to_owned(),
                format!("   '{}", &a[..26]),
                "   aaa'::text))".to_owned(),
            ]
        );
        assert_eq!(drawn("├─ short", 30), ["├─ short"]);
        assert_eq!(drawn("a\n\nExecution time: 1.00 ms", 30).len(), 3);
    }

    /// MySQL's tree: under the arrow. A tree too deep to leave room for
    /// the text: plain wrapping from the margin.
    #[test]
    fn mysql_arrows_and_deep_trees() {
        let text =
            "    -> Index lookup on o using customer_idx (customer_id=c.id)  (cost=2.51 rows=10)";
        assert_eq!(
            drawn(text, 40),
            [
                "    -> Index lookup on o using",
                "       customer_idx (customer_id=c.id)",
                "       (cost=2.51 rows=10)",
            ]
        );
        let deep = format!("{}└─ Seq Scan on t", "   ".repeat(20));
        let drawn = drawn(&deep, 30);
        assert_eq!(drawn.concat(), deep);
        assert!(drawn.iter().all(|l| l.width() <= 30));
    }

    /// Control characters are drawn as symbols; nothing is wider than
    /// asked, however narrow.
    #[test]
    fn nothing_goes_past_the_width() {
        let text = "├─ a\u{1b}[2J  (wide 漢字漢字漢字漢字 · x)  ◀ most work";
        for width in 1..40 {
            for line in drawn(text, width) {
                assert!(line.width() <= width.max(2), "{width}: {line}");
                assert!(!line.chars().any(char::is_control), "{line:?}");
            }
        }
    }
}
