//! Editor autocomplete.
//!
//! Suggestions come from SQL keywords and type names, and from catalog names
//! that are already loaded (the tree stays lazy; typing `users.` asks the
//! catalog to load `users`' columns). Matching is a case-insensitive prefix;
//! catalog objects rank before keywords.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use tablecli_core::{Dialect, ObjectKind, TokenKind, keywords, tokenize, type_names};

use super::theme::Theme;

/// Rows shown in the popup.
const VISIBLE: usize = 8;
/// Candidates kept.
const MAX: usize = 50;

/// One suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// Text inserted in place of the typed prefix.
    pub(crate) text: String,
    /// Short kind label (`t`, `v`, `col`, `kw`, `type`).
    pub(crate) label: &'static str,
}

/// An open completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Completion {
    pub(crate) items: Vec<Candidate>,
    pub(crate) selected: usize,
    /// Characters of the typed prefix (replaced on accept).
    pub(crate) prefix_chars: usize,
}

/// What precedes the cursor.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Context<'a> {
    /// Identifier characters right before the cursor.
    pub(crate) prefix: &'a str,
    /// `users` in `users.na|`.
    pub(crate) qualifier: Option<String>,
    /// Right after `FROM`, `JOIN`, `INTO`, `UPDATE` or `TABLE`: a table or
    /// view name is expected, so relations rank above columns.
    pub(crate) wants_relation: bool,
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Completion context for the cursor at byte `offset` of `text`, or `None`
/// inside strings, comments and quoted identifiers.
pub(crate) fn context(text: &str, offset: usize, dialect: Dialect) -> Option<Context<'_>> {
    let before = &text[..offset];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_ident(*c))
        .last()
        .map_or(offset, |(i, _)| i);
    // Not inside a string / comment / quoted identifier.
    if start > 0 {
        let inside = tokenize(text, dialect).into_iter().any(|t| {
            t.range.start < start
                && t.range.end >= offset
                && matches!(
                    t.kind,
                    TokenKind::String | TokenKind::Comment | TokenKind::QuotedIdentifier
                )
        });
        if inside {
            return None;
        }
    }
    let prefix = &before[start..];
    let qualifier = before[..start].strip_suffix('.').and_then(|q| {
        let q = q.trim_end_matches(['"', '`', ']']);
        let name: String = q
            .chars()
            .rev()
            .take_while(|c| is_ident(*c))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        (!name.is_empty()).then_some(name)
    });
    let previous_word: String = before[..start]
        .trim_end()
        .chars()
        .rev()
        .take_while(|c| is_ident(*c))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let wants_relation = qualifier.is_none()
        && matches!(
            previous_word.to_ascii_lowercase().as_str(),
            "from" | "join" | "into" | "update" | "table"
        );
    Some(Context {
        prefix,
        qualifier,
        wants_relation,
    })
}

fn label(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "t",
        ObjectKind::View | ObjectKind::MaterializedView => "v",
        ObjectKind::Column => "col",
        ObjectKind::Schema => "sch",
        ObjectKind::Database => "db",
        ObjectKind::Function | ObjectKind::Procedure => "fn",
        _ => "",
    }
}

fn rank(kind: ObjectKind) -> u8 {
    match kind {
        ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => 0,
        ObjectKind::Column => 1,
        ObjectKind::Schema | ObjectKind::Database => 2,
        _ => 3,
    }
}

/// Plain identifiers can be inserted without quotes.
fn is_plain(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// A table referenced in the statement, with its alias.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableRef {
    pub(crate) table: String,
    pub(crate) alias: Option<String>,
}

/// Tables named in `sql` (identifiers that are known relations), with the
/// alias that follows them (`users u`, `users AS u`).
pub(crate) fn tables_in(
    sql: &str,
    dialect: Dialect,
    is_relation: impl Fn(&str) -> bool,
) -> Vec<TableRef> {
    let tokens: Vec<_> = tokenize(sql, dialect)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    let unquote = |s: &str| s.trim_matches(['"', '`', '[', ']']).to_owned();
    let mut out: Vec<TableRef> = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        if !matches!(t.kind, TokenKind::Identifier | TokenKind::QuotedIdentifier) {
            continue;
        }
        let name = unquote(&sql[t.range.clone()]);
        // Skip `schema.` prefixes and `x.col` column references.
        if tokens
            .get(i + 1)
            .is_some_and(|n| &sql[n.range.clone()] == ".")
        {
            continue;
        }
        if tokens
            .get(i.wrapping_sub(1))
            .is_some_and(|p| &sql[p.range.clone()] == ".")
            && !is_relation(&name)
        {
            continue;
        }
        if !is_relation(&name) {
            continue;
        }
        let mut j = i + 1;
        if tokens
            .get(j)
            .is_some_and(|n| sql[n.range.clone()].eq_ignore_ascii_case("as"))
        {
            j += 1;
        }
        let alias = tokens
            .get(j)
            .filter(|n| n.kind == TokenKind::Identifier)
            .map(|n| sql[n.range.clone()].to_owned());
        if !out.iter().any(|r| r.table.eq_ignore_ascii_case(&name)) {
            out.push(TableRef { table: name, alias });
        }
    }
    out
}

/// Suggestions for `ctx`, given loaded catalog `names` as
/// `(kind, name, parent)` and the tables referenced in the statement (their
/// columns rank first; aliases resolve qualifiers).
pub(crate) fn suggest(
    ctx: &Context<'_>,
    names: &[(ObjectKind, &str, Option<&str>)],
    dialect: Dialect,
    referenced: &[TableRef],
) -> Vec<Candidate> {
    let prefix = ctx.prefix.to_lowercase();
    // `u.` where `u` aliases `users` → columns of `users`.
    let qualifier = ctx.qualifier.as_deref().map(|q| {
        referenced
            .iter()
            .find(|r| {
                r.alias
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(q))
            })
            .map_or(q, |r| r.table.as_str())
    });
    let in_statement = |parent: Option<&str>| {
        parent.is_some_and(|p| referenced.iter().any(|r| r.table.eq_ignore_ascii_case(p)))
    };
    let matches = |s: &str| s.to_lowercase().starts_with(&prefix);
    let quote = |n: &str| {
        if is_plain(n) {
            n.to_owned()
        } else {
            dialect.quote_ident(n)
        }
    };

    let mut objects: Vec<(u8, Candidate)> = names
        .iter()
        .filter(|(kind, name, parent)| {
            let in_scope = match qualifier {
                Some(q) => parent.is_some_and(|p| p.eq_ignore_ascii_case(q)),
                None => !matches!(
                    kind,
                    ObjectKind::Index | ObjectKind::Sequence | ObjectKind::Trigger
                ),
            };
            in_scope && matches(name)
        })
        .map(|(kind, name, parent)| {
            // After FROM/JOIN…: relations first, columns last. Elsewhere,
            // columns of tables used in this statement come first.
            let r = if ctx.wants_relation {
                match kind {
                    ObjectKind::Column => 9,
                    k => rank(*k),
                }
            } else if *kind == ObjectKind::Column && in_statement(*parent) {
                0
            } else {
                rank(*kind) + 1
            };
            (
                r,
                Candidate {
                    text: quote(name),
                    label: label(*kind),
                },
            )
        })
        .collect();
    objects.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.1.text.len().cmp(&b.1.text.len()))
            .then_with(|| a.1.text.cmp(&b.1.text))
    });

    let mut out: Vec<Candidate> = Vec::new();
    for (_, c) in objects {
        if !out.iter().any(|o| o.text == c.text) {
            out.push(c);
        }
    }
    // Keywords and types only without a qualifier, in the typed case.
    if ctx.qualifier.is_none() {
        let lower = ctx.prefix.chars().all(|c| !c.is_uppercase());
        for (list, label) in [(keywords(), "kw"), (type_names(), "type")] {
            for word in list.iter().filter(|w| matches(w)) {
                let text = if lower {
                    word.to_lowercase()
                } else {
                    (*word).to_owned()
                };
                if !out.iter().any(|o| o.text.eq_ignore_ascii_case(&text)) {
                    out.push(Candidate { text, label });
                }
            }
        }
    }
    // Nothing to offer if the only candidate is what was typed.
    if out.len() == 1 && out[0].text.eq_ignore_ascii_case(ctx.prefix) {
        out.clear();
    }
    out.truncate(MAX);
    out
}

impl Completion {
    pub(crate) fn selected(&self) -> Option<&Candidate> {
        self.items.get(self.selected)
    }

    pub(crate) fn move_by(&mut self, delta: isize) {
        let n = self.items.len();
        if n > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(n as isize) as usize;
        }
    }

    /// Draws the popup just below `(x, y)`, flipping above near the bottom.
    pub(crate) fn render(&self, x: u16, y: u16, screen: Rect, buf: &mut Buffer, theme: &Theme) {
        let rows = self.items.len().min(VISIBLE) as u16;
        let width = self
            .items
            .iter()
            .map(|c| c.text.chars().count() + c.label.len() + 3)
            .max()
            .unwrap_or(10)
            .clamp(12, 50) as u16;
        let top = if y + 1 + rows <= screen.bottom() {
            y + 1
        } else {
            y.saturating_sub(rows)
        };
        let left = x.min(screen.right().saturating_sub(width));
        let first = self.selected.saturating_sub(VISIBLE - 1);
        for (row, (i, c)) in self
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take(VISIBLE)
            .enumerate()
        {
            let area = Rect::new(left, top + row as u16, width, 1);
            let style = if i == self.selected {
                theme.cursor_cell
            } else {
                theme.popup
            };
            buf.set_style(area, style);
            buf.set_stringn(
                area.x + 1,
                area.y,
                &c.text,
                width as usize - c.label.len() - 2,
                style,
            );
            let lx = area.right().saturating_sub(c.label.len() as u16 + 1);
            buf.set_stringn(
                lx,
                area.y,
                c.label,
                c.label.len(),
                style.patch(Style::default().fg(theme.dim.fg.unwrap_or_default())),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[(ObjectKind, &str, Option<&str>)] = &[
        (ObjectKind::Schema, "public", None),
        (ObjectKind::Table, "users", Some("public")),
        (ObjectKind::Table, "UserStats", Some("public")),
        (ObjectKind::Column, "id", Some("users")),
        (ObjectKind::Column, "username", Some("users")),
        (ObjectKind::Column, "email", Some("users")),
    ];

    fn texts(sql: &str) -> Vec<String> {
        let ctx = context(sql, sql.len(), Dialect::Postgres).expect("context");
        let refs = tables_in(sql, Dialect::Postgres, |n| {
            NAMES
                .iter()
                .any(|(k, name, _)| k.is_relation() && name.eq_ignore_ascii_case(n))
        });
        suggest(&ctx, NAMES, Dialect::Postgres, &refs)
            .into_iter()
            .map(|c| c.text)
            .collect()
    }

    #[test]
    fn contexts() {
        let c = context("select us", 9, Dialect::Ansi).expect("ctx");
        assert_eq!((c.prefix, c.qualifier), ("us", None));
        let c = context("select u.na", 11, Dialect::Ansi).expect("ctx");
        assert_eq!((c.prefix, c.qualifier.as_deref()), ("na", Some("u")));
        let c = context("select \"users\".", 15, Dialect::Ansi).expect("ctx");
        assert_eq!((c.prefix, c.qualifier.as_deref()), ("", Some("users")));
        assert!(
            context("select 'us", 10, Dialect::Ansi).is_none(),
            "inside a string"
        );
        assert!(
            context("-- us", 5, Dialect::Ansi).is_none(),
            "inside a comment"
        );
    }

    #[test]
    fn tables_before_keywords_and_case_follows_input() {
        let t = texts("select * from us");
        assert_eq!(t[0], "users");
        assert_eq!(t[1], "\"UserStats\"", "non-plain names are quoted");
        assert!(
            t.contains(&"using".to_owned()),
            "keywords in lower case: {t:?}"
        );
        let t = texts("SEL");
        assert_eq!(t, vec!["SELECT"]);
    }

    #[test]
    fn qualifier_lists_children() {
        assert_eq!(texts("select users."), vec!["id", "email", "username"]);
        assert_eq!(texts("select users.us"), vec!["username"]);
        assert_eq!(texts("select public.u"), vec!["users", "\"UserStats\""]);
    }

    #[test]
    fn statement_tables_and_aliases() {
        let refs = tables_in(
            "select * from users u join public.\"UserStats\" as s on",
            Dialect::Postgres,
            |n| n == "users" || n == "UserStats",
        );
        assert_eq!(
            refs,
            vec![
                TableRef {
                    table: "users".into(),
                    alias: Some("u".into())
                },
                TableRef {
                    table: "UserStats".into(),
                    alias: Some("s".into())
                },
            ]
        );
        // Alias qualifier resolves to the table's columns.
        assert_eq!(texts("select * from users u where u.em"), vec!["email"]);
        // Unqualified: columns of tables in the statement rank first.
        let t = texts("select * from users where us");
        assert_eq!(t[0], "username", "{t:?}");
    }

    #[test]
    fn after_from_tables_beat_statement_columns() {
        // `username` is a column of `users`, which is in the statement; after
        // JOIN a table is expected, so `users` must come first.
        let t = texts("select username from users join us");
        assert_eq!(t[0], "users", "{t:?}");
        assert!(
            t.iter().position(|x| x == "username") > t.iter().position(|x| x == "users"),
            "{t:?}"
        );
        let c = context("select * from users where u", 27, Dialect::Ansi).expect("ctx");
        assert!(!c.wants_relation, "after WHERE a column is expected");
    }

    #[test]
    fn exact_single_match_is_not_offered() {
        assert!(texts("select users.email").is_empty());
    }
}
