//! The diagram as text: each table a box (name, then its columns with
//! their type and `PK`/`FK`), each foreign key a line from the referenced
//! table down to the one holding the key. The layout (levels, order within
//! a level, line routing) is `ascii-dag`'s (ADR 0014); this module sizes
//! and paints the boxes and keeps where each one landed, for colouring and
//! for finding a table. At a lower [`Detail`] the boxes hold less and are
//! smaller; the same layout places them, so the lines are the same.

use ascii_dag::render::engine::{NodePaintCtx, NodeRegion};
use ascii_dag::{CustomNode, Graph, RenderOptions};
use tablecli_core::erd::{Diagram, KeyMark};
use unicode_width::UnicodeWidthStr;

/// Longest column name and type shown in a box (cut with `…`).
const MAX_NAME: usize = 32;
const MAX_TYPE: usize = 20;
/// Most columns listed in a box; past it, key columns first, then `… N
/// more`.
const MAX_COLUMNS: usize = 24;

/// How much a box shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Detail {
    /// The table's name and its columns (up to [`MAX_COLUMNS`], keys
    /// first).
    #[default]
    Columns,
    /// The name, the primary key and the foreign key columns.
    Keys,
    /// The name only.
    Names,
}

impl Detail {
    pub(crate) const ALL: [Self; 3] = [Self::Columns, Self::Keys, Self::Names];

    /// As shown on the diagram's first row and saved with the tab.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Columns => "columns",
            Self::Keys => "keys",
            Self::Names => "names",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.name() == name)
    }

    /// What a box holds at this level, for the list.
    pub(crate) fn about(self) -> &'static str {
        match self {
            Self::Columns => "every column, keys first",
            Self::Keys => "primary and foreign keys",
            Self::Names => "the table's name",
        }
    }
}

/// A table's box in the drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placed {
    /// Index into [`Diagram::tables`].
    pub(crate) table: usize,
    pub(crate) label: String,
    pub(crate) x: usize,
    pub(crate) y: usize,
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// Columns (from the box's left border) where the column type and the
    /// key marks start, for colouring.
    pub(crate) type_x: usize,
    pub(crate) key_x: usize,
}

/// What a cell of the drawing shows, for colouring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cell {
    Blank,
    /// A line between tables.
    Line,
    /// An arrowhead or a self-reference mark.
    Arrow,
    /// A box's frame or the rule under its name.
    Frame,
    Name,
    Column,
    Type,
    Key,
    /// `… N more`.
    More,
}

/// The drawn diagram.
#[derive(Debug, Clone, Default)]
pub(crate) struct Drawing {
    /// One row of characters per line, all `width` long.
    pub(crate) rows: Vec<Vec<char>>,
    /// What each character is, same shape as `rows`.
    pub(crate) cells: Vec<Vec<Cell>>,
    pub(crate) width: usize,
    pub(crate) boxes: Vec<Placed>,
}

impl Drawing {
    pub(crate) fn height(&self) -> usize {
        self.rows.len()
    }

    /// The box covering (`x`, `y`), if any.
    pub(crate) fn box_at(&self, x: usize, y: usize) -> Option<&Placed> {
        self.boxes
            .iter()
            .find(|b| x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height)
    }
}

/// `text` with its control characters replaced as the grid replaces them
/// (escape sequences in a table's name must not reach the terminal), cut
/// to `width` columns, with `…` when cut. Every text of a box goes
/// through here before the layout measures it.
fn cut(text: &str, width: usize) -> String {
    let text: String = text.chars().map(crate::ui::printable).collect();
    if text.width() <= width {
        return text;
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) + 1 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// A box's contents: the column lines (aligned name, type, keys) and where
/// the type and keys start. At [`Detail::Keys`], only the key columns; at
/// [`Detail::Names`], none.
fn box_lines(diagram: &Diagram, i: usize, detail: Detail) -> (Vec<String>, usize, usize) {
    let mut columns = diagram.columns(i);
    match detail {
        Detail::Columns => {}
        Detail::Keys => columns.retain(|(_, m)| *m != KeyMark::None),
        Detail::Names => columns.clear(),
    }
    let shown: Vec<_> = if columns.len() > MAX_COLUMNS {
        // Keys first in their order, then the others, up to the cap.
        let keys = columns.iter().filter(|(_, m)| *m != KeyMark::None);
        let others = columns.iter().filter(|(_, m)| *m == KeyMark::None);
        let mut pick: Vec<usize> = keys
            .chain(others)
            .take(MAX_COLUMNS - 1)
            .map(|(c, _)| {
                columns
                    .iter()
                    .position(|(o, _)| o.name == c.name)
                    .unwrap_or(0)
            })
            .collect();
        pick.sort_unstable();
        pick.into_iter().map(|p| columns[p]).collect()
    } else {
        columns.clone()
    };
    let names: Vec<String> = shown.iter().map(|(c, _)| cut(&c.name, MAX_NAME)).collect();
    let types: Vec<String> = shown
        .iter()
        .map(|(c, _)| cut(&c.type_name.to_lowercase(), MAX_TYPE))
        .collect();
    let name_w = names.iter().map(|n| n.width()).max().unwrap_or(0);
    let type_w = types.iter().map(|t| t.width()).max().unwrap_or(0);
    let mut lines: Vec<String> = shown
        .iter()
        .zip(names.iter().zip(&types))
        .map(|((_, mark), (name, ty))| {
            let line = format!(
                "{name}{}  {ty}{}  {}",
                " ".repeat(name_w - name.width()),
                " ".repeat(type_w - ty.width()),
                mark.label()
            );
            line.trim_end().to_owned()
        })
        .collect();
    if columns.len() > shown.len() {
        lines.push(format!("… {} more", columns.len() - shown.len()));
    }
    // Inside the frame: one space of padding, so offsets start at 2.
    (lines, 2 + name_w + 2, 2 + name_w + 2 + type_w + 2)
}

/// Paints a table box: frame, name, a rule, then the payload's lines; a
/// box of three rows is the name alone, without the rule.
fn paint(region: &mut NodeRegion<'_, '_>, ctx: NodePaintCtx<'_>) {
    region.frame();
    region.write_str(2, 1, ctx.label);
    if region.height() > 3 {
        region.hrule(0, region.width() - 1, 2);
    }
    for (i, line) in ctx.payload.lines().enumerate() {
        region.write_str(2, 3 + i, line);
    }
}

/// Lays out and draws `diagram` at `detail`.
pub(crate) fn draw(diagram: &Diagram, detail: Detail) -> Drawing {
    let labels: Vec<String> = (0..diagram.tables.len())
        .map(|i| cut(&diagram.label(i), 48))
        .collect();
    let contents: Vec<(String, usize, usize, usize, usize)> = (0..diagram.tables.len())
        .map(|i| {
            let (lines, type_x, key_x) = box_lines(diagram, i, detail);
            let inner = lines
                .iter()
                .map(|l| l.width())
                .chain([labels[i].width()])
                .max()
                .unwrap_or(0);
            // Frame + one space each side; frame, name, rule, lines, frame
            // (a name alone, below Columns: frame, name, frame).
            let width = inner + 4;
            let height = if lines.is_empty() && detail != Detail::Columns {
                3
            } else {
                lines.len() + 4
            };
            (lines.join("\n"), width, height, type_x, key_x)
        })
        .collect();
    let mut graph = Graph::new();
    for (i, (payload, width, height, ..)) in contents.iter().enumerate() {
        graph.add_node(
            i,
            CustomNode {
                label: &labels[i],
                width: *width,
                height: *height,
                painter: Some(paint),
                payload,
            },
        );
    }
    let mut seen = std::collections::HashSet::new();
    for link in diagram.links() {
        // One line per pair of tables, however many keys join them.
        if seen.insert((link.from, link.to)) {
            graph.add_edge(link.from, link.to, None);
        }
    }
    let ir = graph.compute_layout();
    let text = ir.render_string(&RenderOptions::plain());
    let mut rows: Vec<Vec<char>> = text
        .lines()
        .map(|l| l.trim_end().chars().collect())
        .collect();
    while rows.last().is_some_and(Vec::is_empty) {
        rows.pop();
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    for r in &mut rows {
        r.resize(width, ' ');
    }
    let boxes: Vec<Placed> = ir
        .nodes()
        .iter()
        .filter(|n| n.id < contents.len() && matches!(n.kind, ascii_dag::ir::NodeKind::Explicit))
        .map(|n| Placed {
            table: n.id,
            label: labels[n.id].clone(),
            x: n.x,
            y: n.y,
            width: n.width,
            height: n.height,
            type_x: contents[n.id].3,
            key_x: contents[n.id].4,
        })
        .collect();
    let cells = classify(&rows, &boxes);
    Drawing {
        rows,
        cells,
        width,
        boxes,
    }
}

/// What each character of `rows` is.
fn classify(rows: &[Vec<char>], boxes: &[Placed]) -> Vec<Vec<Cell>> {
    let mut cells: Vec<Vec<Cell>> = rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|c| match c {
                    ' ' => Cell::Blank,
                    '↓' | '↑' | '←' | '→' | '↺' => Cell::Arrow,
                    _ => Cell::Line,
                })
                .collect()
        })
        .collect();
    for b in boxes {
        for ry in 0..b.height {
            let Some(row) = cells.get_mut(b.y + ry) else {
                break;
            };
            let more = rows[b.y + ry].get(b.x + 2) == Some(&'…');
            for rx in 0..b.width {
                let Some(cell) = row.get_mut(b.x + rx) else {
                    break;
                };
                *cell = if rx == 0 || rx + 1 == b.width || ry == 0 || ry == 2 || ry + 1 == b.height
                {
                    Cell::Frame
                } else if ry == 1 {
                    Cell::Name
                } else if more {
                    Cell::More
                } else if rx >= b.key_x {
                    Cell::Key
                } else if rx >= b.type_x {
                    Cell::Type
                } else {
                    Cell::Column
                };
            }
        }
    }
    cells
}

#[cfg(test)]
mod tests {
    use super::*;
    use tablecli_core::erd::DiagramTable;
    use tablecli_core::{ColumnInfo, ForeignKey, TableInfo};

    fn table(name: &str, refs: &[&str], extra: usize) -> DiagramTable {
        let mut columns = vec![ColumnInfo {
            name: "id".into(),
            type_name: "INTEGER".into(),
            nullable: false,
            default: None,
            primary_key: true,
        }];
        let mut foreign_keys = Vec::new();
        for r in refs {
            columns.push(ColumnInfo {
                name: format!("{r}_id"),
                type_name: "INTEGER".into(),
                nullable: false,
                default: None,
                primary_key: false,
            });
            foreign_keys.push(ForeignKey {
                name: None,
                columns: vec![format!("{r}_id")],
                ref_schema: None,
                ref_table: (*r).into(),
                ref_columns: vec!["id".into()],
            });
        }
        for n in 0..extra {
            columns.push(ColumnInfo {
                name: format!("note_{n}"),
                type_name: "TEXT".into(),
                nullable: true,
                default: None,
                primary_key: false,
            });
        }
        DiagramTable {
            database: None,
            schema: None,
            name: name.into(),
            path: tablecli_core::ObjectPath::root().child(tablecli_core::ObjectKind::Table, name),
            info: TableInfo {
                columns,
                foreign_keys,
                ..TableInfo::default()
            },
        }
    }

    fn text(d: &Drawing) -> String {
        d.rows
            .iter()
            .map(|r| r.iter().collect::<String>().trim_end().to_owned() + "\n")
            .collect()
    }

    #[test]
    fn boxes_land_where_recorded_and_parents_sit_above() {
        let diagram = Diagram {
            tables: vec![
                table("customers", &[], 2),
                table("orders", &["customers"], 1),
                table("products", &[], 1),
                table("order_items", &["orders", "products"], 0),
                table("orders_self", &["orders_self"], 0),
            ],
            skipped: 0,
        };
        let d = draw(&diagram, Detail::Columns);
        let t = text(&d);
        assert_eq!(d.boxes.len(), 5, "{t}");
        for b in &d.boxes {
            assert_eq!(d.rows[b.y][b.x], '┌', "{} at {},{}\n{t}", b.label, b.x, b.y);
            let name: String = d.rows[b.y + 1][b.x + 2..b.x + 2 + b.label.chars().count()]
                .iter()
                .collect();
            assert_eq!(name, b.label, "{t}");
        }
        let y = |name: &str| d.boxes.iter().find(|b| b.label == name).map(|b| b.y);
        assert!(y("customers") < y("orders"), "{t}");
        assert!(y("orders") < y("order_items"), "{t}");
        assert!(t.contains("customers_id  integer  FK"), "{t}");
        assert!(t.contains('↓'), "lines with arrows: {t}");
        assert_eq!(
            d.box_at(d.boxes[0].x + 1, d.boxes[0].y + 1)
                .map(|b| b.table),
            Some(d.boxes[0].table)
        );
    }

    #[test]
    fn control_characters_in_names_and_types_are_replaced_before_layout() {
        // A table named to set the window title, with a column and a type
        // carrying a colour change, a newline and a C1 CSI.
        let mut t = table("a\x1b]0;PWNED\x07b", &[], 0);
        t.info.columns.push(ColumnInfo {
            name: "c\x1b[31m\nd".into(),
            type_name: "TEXT\u{9b}2J\t\x7f".into(),
            nullable: true,
            default: None,
            primary_key: false,
        });
        let diagram = Diagram {
            tables: vec![t],
            skipped: 0,
        };
        let d = draw(&diagram, Detail::Columns);
        let t = text(&d);
        let controls: Vec<char> = d
            .rows
            .iter()
            .flatten()
            .copied()
            .filter(|c| c.is_control())
            .collect();
        assert!(controls.is_empty(), "{controls:?}\n{t}");
        assert_eq!(d.boxes[0].label, "a�]0;PWNED�b");
        assert!(t.contains("c�[31m↵d  text�2j �"), "{t}");
        // One line per column: the newline didn't add one.
        assert_eq!(d.boxes[0].height, 2 + 4, "{t}");
    }

    fn shop() -> Diagram {
        Diagram {
            tables: vec![
                table("customers", &[], 3),
                table("orders", &["customers"], 2),
                table("products", &[], 2),
                table("items", &["orders", "products"], 1),
                table("notes", &[], 2),
            ],
            skipped: 0,
        }
    }

    /// Where each table's box is relative to the others: its layer (rank
    /// by row) and its order in the layer.
    fn arrangement(d: &Drawing) -> Vec<(usize, usize, usize)> {
        let mut ys: Vec<usize> = d.boxes.iter().map(|b| b.y).collect();
        ys.sort_unstable();
        ys.dedup();
        let mut out: Vec<(usize, usize, usize)> = d
            .boxes
            .iter()
            .map(|b| {
                let layer = ys.iter().position(|&y| y == b.y).unwrap_or(0);
                let order = d.boxes.iter().filter(|o| o.y == b.y && o.x < b.x).count();
                (b.table, layer, order)
            })
            .collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn keys_and_names_draw_smaller_boxes_in_the_same_layout() {
        let diagram = shop();
        let columns = draw(&diagram, Detail::Columns);
        let keys = draw(&diagram, Detail::Keys);
        let names = draw(&diagram, Detail::Names);
        let (tc, tk, tn) = (text(&columns), text(&keys), text(&names));
        // Keys: the name, the primary key and the foreign keys only.
        assert!(tc.contains("note_0") && !tk.contains("note_0"), "{tk}");
        assert!(tk.contains("customers_id  integer  FK"), "{tk}");
        assert!(tk.contains("id  integer  PK"), "{tk}");
        // Names: the name alone, in a box of three rows without a rule.
        assert!(!tn.contains("id  integer"), "{tn}");
        assert!(names.boxes.iter().all(|b| b.height == 3), "{tn}");
        for b in &names.boxes {
            let name: String = names.rows[b.y + 1][b.x + 2..b.x + 2 + b.label.chars().count()]
                .iter()
                .collect();
            assert_eq!(name, b.label, "{tn}");
        }
        // Smaller each time, the tables arranged the same, the same lines.
        assert!(names.height() < keys.height() && keys.height() < columns.height());
        assert!(names.width <= keys.width && keys.width <= columns.width);
        assert_eq!(arrangement(&columns), arrangement(&keys));
        assert_eq!(arrangement(&columns), arrangement(&names));
        let arrows = |t: &str| t.matches('↓').count();
        assert_eq!(arrows(&tc), arrows(&tk), "{tc}\n{tk}");
        assert_eq!(arrows(&tc), arrows(&tn), "{tc}\n{tn}");
        // A table without keys, at Keys: its name alone too.
        let notes = keys
            .boxes
            .iter()
            .find(|b| b.label == "notes")
            .expect("drawn");
        assert_eq!(notes.height, 5, "notes has an id primary key: {tk}");
        let mut lone = table("lone", &[], 2);
        lone.info.columns.retain(|c| c.name != "id");
        let d = draw(
            &Diagram {
                tables: vec![lone],
                skipped: 0,
            },
            Detail::Keys,
        );
        assert_eq!(d.boxes[0].height, 3, "{}", text(&d));
    }

    #[test]
    fn hostile_names_are_cleaned_and_cut_at_every_level() {
        let long = "x".repeat(200);
        let mut t = table(&format!("a\x1b]0;PWNED\x07{long}"), &[], 0);
        t.info.columns[0].name = format!("id\x1b[31m{long}");
        let diagram = Diagram {
            tables: vec![t],
            skipped: 0,
        };
        for detail in Detail::ALL {
            let d = draw(&diagram, detail);
            let controls = d.rows.iter().flatten().filter(|c| c.is_control()).count();
            assert_eq!(controls, 0, "{detail:?}\n{}", text(&d));
            // Names are cut at 48 columns, column names at 32.
            assert!(d.width <= 48 + 4 + 32 + 30, "{detail:?}: {}", d.width);
            assert!(d.boxes[0].label.ends_with('…'));
        }
    }

    #[test]
    fn wide_tables_list_keys_and_say_how_many_more() {
        let diagram = Diagram {
            tables: vec![table("parent", &[], 0), table("wide", &["parent"], 60)],
            skipped: 0,
        };
        let d = draw(&diagram, Detail::Columns);
        let t = text(&d);
        assert!(t.contains("parent_id"), "{t}");
        assert!(t.contains("… 39 more"), "{t}");
    }
}
