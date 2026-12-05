//! Reading Mermaid `erDiagram` text back into a [`Diagram`], to draw text
//! written by hand or by [`mermaid`](super::mermaid) without a database.
//!
//! Understood: entity blocks (`name {` … `}`, `name["alias"] {`), their
//! attributes (`type name [PK|FK|UK, …] ["comment"]`), entities named on
//! their own line, and relationships written with symbols (`a ||--o{ b :
//! label`, `--` or `..`, any of the cardinalities). Comments (`%%`), a
//! front matter block and styling lines (`style`, `classDef`, `class`,
//! `direction`, `title`, `accTitle`, `accDescr`) are skipped.
//!
//! A relationship becomes a foreign key on its "many" side (the right one
//! when both sides are alike), named by its label's comma-separated words:
//! the columns, for text that [`mermaid`](super::mermaid) wrote.

use std::fmt;

use crate::catalog::{ObjectKind, ObjectPath};
use crate::structure::{ColumnInfo, ForeignKey, TableInfo};

use super::{Diagram, DiagramTable};

/// Why text couldn't be read, and on which line (1-based).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// Whether `text` is a Mermaid ER diagram: its first line that isn't
/// blank, a comment or front matter is `erDiagram`.
pub fn is_er_diagram(text: &str) -> bool {
    body(text).is_some_and(|(_, mut lines)| {
        lines
            .next()
            .is_some_and(|(_, l)| keyword_rest(l, "erDiagram").is_some())
    })
}

/// Lines with their numbers, after any front matter; comments and blank
/// lines dropped, the rest trimmed. `None` when front matter isn't closed.
fn body(text: &str) -> Option<(usize, impl Iterator<Item = (usize, &str)>)> {
    let all = text.lines().enumerate().map(|(i, l)| (i + 1, l.trim()));
    let mut skip = 0;
    let first = all
        .clone()
        .find(|(_, l)| !l.is_empty() && !l.starts_with("%%"));
    if let Some((n, "---")) = first {
        let close = all.clone().skip(n).find(|(_, l)| *l == "---")?;
        skip = close.0;
    }
    let rest = all
        .skip(skip)
        .filter(|(_, l)| !l.is_empty() && !l.starts_with("%%"));
    Some((skip, rest))
}

/// What follows `keyword` on `line` when the line starts with it as a
/// whole word.
fn keyword_rest<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(keyword)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim_start())
}

/// An entity being read: its name, columns, and where it was first seen.
#[derive(Debug, Default)]
struct Entity {
    name: String,
    columns: Vec<ColumnInfo>,
    /// Columns marked `FK`.
    foreign: Vec<String>,
    comments: Vec<(String, String)>,
}

/// A relationship: (referenced entity, holding entity, label, optional).
type Relation = (usize, usize, String, bool);

#[derive(Debug, Default)]
struct Reader {
    entities: Vec<Entity>,
    relations: Vec<Relation>,
}

impl Reader {
    /// The index of entity `name`, declared on first sight.
    fn entity(&mut self, name: &str) -> usize {
        if let Some(i) = self.entities.iter().position(|e| e.name == name) {
            return i;
        }
        self.entities.push(Entity {
            name: name.to_owned(),
            ..Entity::default()
        });
        self.entities.len() - 1
    }
}

/// Reads Mermaid `erDiagram` text (see the module docs for what is
/// understood). Tables named `schema.table` (quoted) get that schema.
pub fn parse(text: &str) -> Result<Diagram, ParseError> {
    let err = |line: usize, message: String| ParseError { line, message };
    let Some((skip, mut lines)) = body(text) else {
        return Err(err(1, "front matter (---) isn't closed".into()));
    };
    match lines.next() {
        Some((n, l)) => match keyword_rest(l, "erDiagram") {
            Some("") => {}
            Some(_) => return Err(err(n, "nothing may follow erDiagram on its line".into())),
            None => {
                return Err(err(
                    n,
                    "not an ER diagram: it should start with erDiagram".into(),
                ));
            }
        },
        None => {
            return Err(err(
                skip + 1,
                "empty: an ER diagram starts with erDiagram".into(),
            ));
        }
    }
    let mut r = Reader::default();
    // The entity whose block is open, and the line that opened it.
    let mut open: Option<(usize, usize)> = None;
    for (n, line) in lines {
        if let Some((e, _)) = open {
            if line == "}" {
                open = None;
            } else {
                let attr = line.strip_suffix('}').map_or(line, str::trim_end);
                attribute(&mut r.entities[e], attr).map_err(|m| err(n, m))?;
                if line.ends_with('}') {
                    open = None;
                }
            }
            continue;
        }
        if line == "}" {
            return Err(err(n, "} without an open entity block".into()));
        }
        let skipped = ["style", "classDef", "class", "direction", "title"];
        if skipped.iter().any(|k| keyword_rest(line, k).is_some())
            || line.starts_with("accTitle")
            || line.starts_with("accDescr")
        {
            continue;
        }
        let (name, rest) = entity_name(line).map_err(|m| err(n, m))?;
        let e = r.entity(&name);
        let rest = rest.trim_start();
        if let Some(inner) = rest.strip_prefix('{') {
            let inner = inner.trim();
            if let Some(attr) = inner.strip_suffix('}') {
                let attr = attr.trim();
                if !attr.is_empty() {
                    attribute(&mut r.entities[e], attr).map_err(|m| err(n, m))?;
                }
            } else {
                if !inner.is_empty() {
                    attribute(&mut r.entities[e], inner).map_err(|m| err(n, m))?;
                }
                open = Some((e, n));
            }
        } else if rest.is_empty() {
            // An entity named on its own.
        } else {
            relationship(&mut r, e, rest).map_err(|m| err(n, m))?;
        }
    }
    if let Some((e, n)) = open {
        return Err(err(
            n,
            format!("the block of {} isn't closed with }}", r.entities[e].name),
        ));
    }
    Ok(build(r))
}

/// An entity name at the start of `line` (bare, or quoted), past any
/// `["alias"]` and `:::class`; and the rest of the line.
fn entity_name(line: &str) -> Result<(String, &str), String> {
    let (name, mut rest) = if let Some(quoted) = line.strip_prefix('"') {
        let end = quoted
            .find('"')
            .ok_or_else(|| "a quoted name isn't closed".to_owned())?;
        (quoted[..end].to_owned(), &quoted[end + 1..])
    } else {
        let end = line
            .find(|c: char| c.is_whitespace() || matches!(c, '{' | '[' | ':' | '"'))
            .unwrap_or(line.len());
        (line[..end].to_owned(), &line[end..])
    };
    if name.trim().is_empty() {
        return Err(format!("expected an entity name, found {line:?}"));
    }
    if let Some(alias) = rest.strip_prefix('[') {
        let end = alias
            .find(']')
            .ok_or_else(|| "an alias ([…]) isn't closed".to_owned())?;
        rest = &alias[end + 1..];
    }
    if let Some(class) = rest.strip_prefix(":::") {
        let end = class
            .find(|c: char| c.is_whitespace() || c == '{')
            .unwrap_or(class.len());
        rest = &class[end..];
    }
    Ok((name, rest))
}

/// `type name [PK, FK, UK] ["comment"]` into `entity`.
fn attribute(entity: &mut Entity, line: &str) -> Result<(), String> {
    let (line, comment) = match line.find('"') {
        Some(q) => {
            let text = line[q + 1..]
                .strip_suffix('"')
                .ok_or_else(|| "a comment isn't closed with \"".to_owned())?;
            (line[..q].trim_end(), Some(text))
        }
        None => (line, None),
    };
    let mut words = line.split_whitespace();
    let (Some(type_name), Some(name)) = (words.next(), words.next()) else {
        return Err(format!(
            "expected an attribute (type name) in {}, found {line:?}",
            entity.name
        ));
    };
    let mut primary = false;
    for key in words.flat_map(|w| w.split(',')).filter(|k| !k.is_empty()) {
        match key {
            "PK" => primary = true,
            "FK" => entity.foreign.push(name.to_owned()),
            "UK" => {}
            other => {
                return Err(format!(
                    "{other:?} after {name}: only PK, FK and UK may follow a column"
                ));
            }
        }
    }
    if let Some(c) = comment {
        entity.comments.push((name.to_owned(), c.to_owned()));
    }
    entity.columns.push(ColumnInfo {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        nullable: false,
        default: None,
        primary_key: primary,
    });
    Ok(())
}

/// `<card>--<card> other : label` after entity `left`.
fn relationship(r: &mut Reader, left: usize, rest: &str) -> Result<(), String> {
    let (symbol, rest) = rest
        .split_once(char::is_whitespace)
        .ok_or_else(|| format!("expected a relationship and another entity after {rest:?}"))?;
    let unknown = || {
        format!(
            "{symbol:?} isn't a relationship (write it with symbols, as in ||--o{{ or }}|..|{{)"
        )
    };
    if symbol.len() != 6 || !symbol.is_ascii() || !matches!(&symbol[2..4], "--" | "..") {
        return Err(unknown());
    }
    let (l, rcard) = (&symbol[..2], &symbol[4..]);
    if !matches!(l, "|o" | "||" | "}o" | "}|") || !matches!(rcard, "o|" | "||" | "o{" | "|{") {
        return Err(unknown());
    }
    let (other, rest) = entity_name(rest.trim_start())?;
    let right = r.entity(&other);
    let rest = rest.trim();
    let label = match rest.strip_prefix(':') {
        Some(label) => {
            let label = label.trim();
            label
                .strip_prefix('"')
                .and_then(|l| l.strip_suffix('"'))
                .unwrap_or(label)
                .to_owned()
        }
        None if rest.is_empty() => String::new(),
        None => return Err(format!("expected : and a label, found {rest:?}")),
    };
    // The key is on the "many" side, the right one when alike.
    let relation = if l.starts_with('}') && !rcard.ends_with('{') {
        (right, left, label, rcard == "o|")
    } else {
        (left, right, label, l == "|o")
    };
    r.relations.push(relation);
    Ok(())
}

fn build(r: Reader) -> Diagram {
    let split = |name: &str| match name.rsplit_once('.') {
        Some((s, t)) if !s.is_empty() && !t.is_empty() => (Some(s.to_owned()), t.to_owned()),
        _ => (None, name.to_owned()),
    };
    let names: Vec<(Option<String>, String)> = r.entities.iter().map(|e| split(&e.name)).collect();
    let mut tables: Vec<DiagramTable> = r
        .entities
        .into_iter()
        .zip(&names)
        .map(|(e, (schema, name))| {
            let mut path = ObjectPath::root();
            if let Some(s) = schema {
                path = path.child(ObjectKind::Schema, s);
            }
            path = path.child(ObjectKind::Table, name);
            let info = TableInfo {
                columns: e.columns,
                comments: e.comments,
                // Columns marked FK that no relationship names keep the
                // mark through a key to no table (an entity can't have an
                // empty name, so it never links).
                foreign_keys: e
                    .foreign
                    .into_iter()
                    .map(|c| ForeignKey {
                        name: None,
                        columns: vec![c],
                        ref_schema: None,
                        ref_table: String::new(),
                        ref_columns: Vec::new(),
                    })
                    .collect(),
                ..TableInfo::default()
            };
            DiagramTable {
                // `a.b.orders` (a database and a schema) reads as schema
                // `a.b`: written again, the same name; linked, the same
                // relationships.
                database: None,
                schema: schema.clone(),
                name: name.clone(),
                info,
                path,
            }
        })
        .collect();
    for (from, to, label, optional) in r.relations {
        let columns: Vec<String> = label
            .split(',')
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty())
            .collect();
        let info = &mut tables[to].info;
        // The relationship names these columns: drop their FK-only marks.
        info.foreign_keys
            .retain(|fk| !(fk.ref_table.is_empty() && columns.contains(&fk.columns[0])));
        if optional {
            for c in info
                .columns
                .iter_mut()
                .filter(|c| columns.contains(&c.name))
            {
                c.nullable = true;
            }
        }
        let (schema, name) = &names[from];
        info.foreign_keys.push(ForeignKey {
            name: None,
            columns,
            // A table without a schema is looked for in the holder's own
            // (see `Diagram::links`): text mixing qualified and bare names
            // links bare ones within the same schema only.
            ref_schema: schema.clone(),
            ref_table: name.clone(),
            ref_columns: Vec::new(),
        });
    }
    Diagram { tables, skipped: 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(text: &str) -> ParseError {
        parse(text).expect_err("should fail")
    }

    #[test]
    fn detects_er_diagrams() {
        assert!(is_er_diagram("erDiagram\n  a {\n  }"));
        assert!(is_er_diagram("\n%% a comment\n  erDiagram"));
        assert!(is_er_diagram("---\ntitle: Shop\n---\nerDiagram\n"));
        assert!(!is_er_diagram("select 1"));
        assert!(!is_er_diagram("erDiagramX"));
        assert!(!is_er_diagram("flowchart LR\n a --> b"));
        assert!(!is_er_diagram(""));
        assert!(!is_er_diagram("---\ntitle: never closed\nerDiagram"));
    }

    #[test]
    fn entities_attributes_and_keys() {
        let d = parse(
            "erDiagram
    CUSTOMER {
        string name
        int id PK \"the id\"
    }
    ORDER {
        int id PK
        int customer_id FK
        int code UK
        int both PK, FK
    }
    CUSTOMER ||--o{ ORDER : \"customer_id\"
",
        )
        .expect("parses");
        assert_eq!(d.tables.len(), 2);
        let order = &d.tables[1];
        assert_eq!(order.name, "ORDER");
        let cols: Vec<_> = d
            .columns(1)
            .into_iter()
            .map(|(c, m)| (c.name.clone(), m))
            .collect();
        use super::super::KeyMark::*;
        assert_eq!(
            cols,
            vec![
                ("id".into(), Primary),
                ("customer_id".into(), Foreign),
                ("code".into(), None),
                ("both".into(), Both),
            ]
        );
        assert_eq!(
            d.tables[0].info.comments,
            vec![("id".into(), "the id".into())]
        );
        let links = d.links();
        assert_eq!(links.len(), 1);
        assert_eq!((links[0].from, links[0].to), (0, 1));
        assert_eq!(links[0].columns, vec!["customer_id".to_owned()]);
        assert!(!links[0].optional);
    }

    #[test]
    fn relationships_in_every_direction_and_style() {
        let d = parse(
            "erDiagram
    a ||--o{ b : x
    c }|..|| a : \"y\"
    a |o--|| d : z
    e }o--o{ a : many
    a
    f
",
        )
        .expect("parses");
        let name = |i: usize| d.tables[i].name.as_str();
        let links: Vec<(&str, &str, bool)> = d
            .links()
            .iter()
            .map(|l| (name(l.from), name(l.to), l.optional))
            .collect();
        // The many side holds the key; alike sides: the right one.
        assert!(links.contains(&("a", "b", false)));
        assert!(links.contains(&("a", "c", false)));
        assert!(links.contains(&("a", "d", false)));
        assert!(links.contains(&("e", "a", false)));
        assert_eq!(links.len(), 4);
        // Entities are declared on first sight, once each.
        assert_eq!(d.tables.len(), 6);
        assert_eq!(name(5), "f");
    }

    #[test]
    fn optional_relationships_mark_their_columns_nullable() {
        let d = parse(
            "erDiagram
    a {
        int id PK
    }
    b {
        int a_id FK
    }
    a |o--o{ b : a_id
",
        )
        .expect("parses");
        assert!(d.tables[1].info.columns[0].nullable);
        assert!(d.links()[0].optional);
    }

    #[test]
    fn aliases_classes_comments_and_styling_are_skipped() {
        let d = parse(
            "%% leading comment
erDiagram
    direction LR
    title Shop
    accTitle: Shop
    p[\"Person\"] {
        string name
    }
    q:::warm {
        int id
    }
    r { int id }
    s {
    }
    %% a comment
    classDef warm fill:#f96
    style p fill:#f9f
    class q warm
    p ||--|| q : knows
",
        )
        .expect("parses");
        let names: Vec<&str> = d.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["p", "q", "r", "s"]);
        assert_eq!(d.tables[2].info.columns.len(), 1);
        assert_eq!(d.links().len(), 1);
    }

    #[test]
    fn quoted_names_with_a_dot_carry_their_schema() {
        let d = parse(
            "erDiagram
    \"sales.orders\" {
        int id PK
    }
    \"hr.staff\" {
        int id PK
    }
    \"hr.staff\" ||--o{ \"sales.orders\" : seller
",
        )
        .expect("parses");
        assert_eq!(d.tables[0].schema.as_deref(), Some("sales"));
        assert_eq!(d.tables[0].name, "orders");
        assert_eq!(d.label(1), "hr.staff");
        assert_eq!(d.tables[1].path.find(ObjectKind::Schema), Some("hr"));
        assert_eq!(d.links().len(), 1);
    }

    #[test]
    fn errors_say_which_line_and_why() {
        assert_eq!(err("").line, 1);
        assert_eq!(err("\n\nflowchart LR").line, 3);
        assert!(err("flowchart LR").message.contains("erDiagram"));
        assert_eq!(err("erDiagram\n  a {\n    int id\n").line, 2);
        assert!(err("erDiagram\n  a {\n").message.contains("isn't closed"));
        assert_eq!(err("erDiagram\n  }").line, 2);
        assert_eq!(err("erDiagram\n  a {\n    justone\n  }").line, 3);
        assert_eq!(err("erDiagram\n  a {\n    int id PX\n  }").line, 3);
        assert_eq!(err("erDiagram\n  a ->> b : x").line, 2);
        assert!(
            err("erDiagram\n  a ||--o{")
                .message
                .contains("relationship")
        );
        assert_eq!(err("erDiagram\n  a ||--o{ b x").line, 2);
        assert_eq!(err("erDiagram\n  \"open").line, 2);
        assert_eq!(err("erDiagram\n  a[\"x\" {").line, 2);
        assert_eq!(err("erDiagram\n  a {\n    int id \"open\n  }").line, 3);
        assert_eq!(err("erDiagram extra").line, 1);
        assert_eq!(err("---\ntitle: x\n").line, 1);
        assert_eq!(err("erDiagram\n  a 1 to many b : x").line, 2);
        assert_eq!(err("---\ntitle: x\n---\n\nnope").line, 5);
        assert_eq!(
            err("erDiagram\n  a ->> b : x").to_string(),
            "line 2: \"->>\" isn't a relationship (write it with symbols, as in ||--o{ or }|..|{)"
        );
    }

    #[test]
    fn odd_text_never_panics() {
        let samples = [
            "erDiagram\n\"",
            "erDiagram\n[",
            "erDiagram\na[",
            "erDiagram\na:::",
            "erDiagram\na {\n\"\n}",
            "erDiagram\na ||--o{ \"",
            "erDiagram\na ||--o{ b :",
            "erDiagram\né ||--o{ ü : ñ",
            "erDiagram\na ||--o{ a : self",
            "erDiagram\na é--ü b",
            "erDiagram\n{",
            "erDiagram\na {}",
            "erDiagram\na { } }",
            "---\n---\nerDiagram",
            "erDiagram\n\".\" {\n}",
            "erDiagram\na.b {\n int c\n}",
        ];
        for s in samples {
            let _ = parse(s);
            let _ = is_er_diagram(s);
        }
        // A self-reference links a table to itself.
        let d = parse("erDiagram\na ||--o{ a : parent").expect("parses");
        assert_eq!((d.links()[0].from, d.links()[0].to), (0, 0));
    }
}
