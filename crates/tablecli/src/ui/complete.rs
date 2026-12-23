//! Editor autocomplete.
//!
//! Suggestions come from SQL keywords and type names, and from catalog names
//! that are already loaded (the tree stays lazy; typing `users.` asks the
//! catalog to load `users`' columns). Matching is a case-insensitive prefix;
//! catalog objects rank before keywords. A dialect with words of its own
//! (MongoDB) completes through its `tablecli_core::Completer` instead
//! (`App::complete_by_dialect`); the popup is this one.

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
        ObjectKind::Dictionary => "dict",
        ObjectKind::Column => "col",
        ObjectKind::Schema => "sch",
        ObjectKind::Database => "db",
        ObjectKind::Function | ObjectKind::Procedure => "fn",
        _ => "",
    }
}

fn rank(kind: ObjectKind) -> u8 {
    match kind {
        ObjectKind::Table
        | ObjectKind::View
        | ObjectKind::MaterializedView
        | ObjectKind::Dictionary => 0,
        ObjectKind::Column => 1,
        ObjectKind::Schema | ObjectKind::Database => 2,
        _ => 3,
    }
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
        // Once per table and alias (`users a JOIN users b` keeps both); an
        // aliased use replaces a bare one (a CTE's own `recent AS (…)`).
        if let Some(r) = out
            .iter_mut()
            .find(|r| r.table.eq_ignore_ascii_case(&name) && r.alias.is_none())
            && alias.is_some()
        {
            r.alias = alias;
        } else if !out
            .iter()
            .any(|r| r.table.eq_ignore_ascii_case(&name) && r.alias == alias)
        {
            out.push(TableRef { table: name, alias });
        }
    }
    out
}

/// A table defined by the statement itself: a CTE (`WITH recent AS (…)`)
/// or a subquery in FROM (`(SELECT …) AS r`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Derived {
    pub(crate) name: String,
    /// From the explicit column list, else the select list's names.
    pub(crate) columns: Vec<String>,
    /// `SELECT * FROM t` (or `t.*`): also has `t`'s columns.
    pub(crate) star_from: Option<String>,
}

/// CTEs and FROM subqueries in `sql`, with the columns they produce.
pub(crate) fn derived_tables(sql: &str, dialect: Dialect) -> Vec<Derived> {
    let tokens: Vec<_> = tokenize(sql, dialect)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    let text = |i: usize| tokens.get(i).map_or("", |t| &sql[t.range.clone()]);
    let is = |i: usize, word: &str| text(i).eq_ignore_ascii_case(word);
    let name_at = |i: usize| {
        tokens.get(i).and_then(|t| {
            matches!(
                t.kind,
                TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Function
            )
            .then(|| text(i).trim_matches(['"', '`', '[', ']']).to_owned())
        })
    };
    // The index of the `)` closing the `(` at `open`.
    let close = |open: usize| {
        let mut depth = 0usize;
        for i in open..tokens.len() {
            match text(i) {
                "(" => depth += 1,
                ")" => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        None
    };
    // Names in a comma list between `from..to` (exclusive), at depth 0.
    let names_in_list = |from: usize, to: usize| -> Vec<String> {
        (from..to)
            .filter(|&i| text(i) != ",")
            .filter_map(name_at)
            .collect()
    };
    // The columns a SELECT body (tokens `from..to`) produces.
    let select_columns = |from: usize, to: usize| -> (Vec<String>, Option<String>) {
        let Some(select) = (from..to).find(|&i| is(i, "select")) else {
            return (Vec::new(), None);
        };
        let mut i = select + 1;
        while is(i, "distinct") || is(i, "all") {
            i += 1;
        }
        let mut columns = Vec::new();
        let mut star = false;
        let mut item_start = i;
        let mut depth = 0usize;
        let mut end = to;
        while i < to {
            match text(i) {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
            let at_end = depth == 0 && (text(i) == "," || is(i, "from"));
            if at_end || i + 1 == to {
                let last = if at_end { i } else { i + 1 };
                if last > item_start {
                    let tail = last - 1;
                    if text(tail) == "*" {
                        star = true;
                    } else if let Some(n) = name_at(tail).or_else(|| {
                        // `… AS name` where name looks like a keyword.
                        (tail > item_start && is(tail - 1, "as")).then(|| text(tail).to_owned())
                    }) {
                        columns.push(n);
                    }
                }
                item_start = i + 1;
                if is(i, "from") {
                    end = i;
                    break;
                }
            }
            i += 1;
        }
        let star_from = (star && end < to)
            .then(|| {
                // The table after FROM (its last name before `.` chains end).
                let mut j = end + 1;
                let mut name = name_at(j);
                while text(j + 1) == "." {
                    j += 2;
                    name = name_at(j);
                }
                name
            })
            .flatten();
        (columns, star_from)
    };

    let mut out = Vec::new();
    // CTEs: WITH [RECURSIVE] name [(cols)] AS [[NOT] MATERIALIZED] (…), …
    for w in (0..tokens.len()).filter(|&i| is(i, "with")) {
        let mut i = w + 1;
        if is(i, "recursive") {
            i += 1;
        }
        while let Some(name) = name_at(i) {
            i += 1;
            let mut explicit = None;
            if text(i) == "(" {
                let Some(end) = close(i) else { break };
                explicit = Some(names_in_list(i + 1, end));
                i = end + 1;
            }
            if !is(i, "as") {
                break;
            }
            i += 1;
            if is(i, "not") {
                i += 1;
            }
            if is(i, "materialized") {
                i += 1;
            }
            if text(i) != "(" {
                break;
            }
            let Some(end) = close(i) else { break };
            let (columns, star_from) = match explicit {
                Some(cols) => (cols, None),
                None => select_columns(i + 1, end),
            };
            out.push(Derived {
                name,
                columns,
                star_from,
            });
            i = end + 1;
            if text(i) != "," {
                break;
            }
            i += 1;
        }
    }
    // Subqueries in FROM / JOIN: (SELECT …) [AS] alias
    for open in (0..tokens.len()).filter(|&i| text(i) == "(" && is(i + 1, "select")) {
        let Some(end) = close(open) else { continue };
        let preceded = open
            .checked_sub(1)
            .is_some_and(|p| is(p, "from") || is(p, "join") || text(p) == ",");
        if !preceded {
            continue;
        }
        let mut a = end + 1;
        if is(a, "as") {
            a += 1;
        }
        let Some(name) = tokens
            .get(a)
            .filter(|t| matches!(t.kind, TokenKind::Identifier | TokenKind::QuotedIdentifier))
            .map(|_| text(a).trim_matches(['"', '`', '[', ']']).to_owned())
        else {
            continue;
        };
        let (columns, star_from) = select_columns(open + 1, end);
        out.push(Derived {
            name,
            columns,
            star_from,
        });
    }
    out
}

/// Adds the statement's own tables to `names`: each derived table as a
/// table, its columns (plus a `SELECT *` source's loaded columns) as its
/// children.
pub(crate) fn add_derived<'a>(
    names: &mut Vec<(ObjectKind, &'a str, Option<&'a str>)>,
    derived: &'a [Derived],
) {
    for d in derived {
        names.push((ObjectKind::Table, &d.name, None));
        for c in &d.columns {
            names.push((ObjectKind::Column, c, Some(&d.name)));
        }
        if let Some(src) = &d.star_from {
            let inherited: Vec<&str> = names
                .iter()
                .filter(|(k, _, p)| {
                    *k == ObjectKind::Column && p.is_some_and(|p| p.eq_ignore_ascii_case(src))
                })
                .map(|(_, n, _)| *n)
                .collect();
            for c in inherited {
                names.push((ObjectKind::Column, c, Some(&d.name)));
            }
        }
    }
}

/// Labels derived tables `cte` rather than `t`.
pub(crate) fn mark_derived(items: &mut [Candidate], derived: &[Derived]) {
    for c in items.iter_mut().filter(|c| c.label == "t") {
        if derived.iter().any(|d| d.name.eq_ignore_ascii_case(&c.text)) {
            c.label = "cte";
        }
    }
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
        if tablecli_core::is_bare_identifier(n) {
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

    /// Draws the popup just below `(x, y)`, flipping above near the bottom;
    /// on a screen shorter than the list, as many rows as fit, scrolled to
    /// keep the selected one in view.
    pub(crate) fn render(&self, x: u16, y: u16, screen: Rect, buf: &mut Buffer, theme: &Theme) {
        let screen = screen.intersection(buf.area);
        let visible = self
            .items
            .len()
            .min(VISIBLE)
            .min(usize::from(screen.height));
        if visible == 0 || screen.width == 0 {
            return;
        }
        let rows = visible as u16;
        let width = (self
            .items
            .iter()
            .map(|c| c.text.chars().count() + c.label.len() + 3)
            .max()
            .unwrap_or(10)
            .clamp(12, 50) as u16)
            .min(screen.width);
        let top = if y.saturating_add(1).saturating_add(rows) <= screen.bottom() {
            y + 1
        } else {
            y.saturating_sub(rows)
                .max(screen.y)
                .min(screen.bottom() - rows)
        };
        let left = x.min(screen.right().saturating_sub(width)).max(screen.x);
        let first = self.selected.saturating_sub(visible - 1);
        for (row, (i, c)) in self
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take(visible)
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
                usize::from(width).saturating_sub(c.label.len() + 2),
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
        let derived = derived_tables(sql, Dialect::Postgres);
        let mut names = NAMES.to_vec();
        add_derived(&mut names, &derived);
        let refs = tables_in(sql, Dialect::Postgres, |n| {
            names
                .iter()
                .any(|(k, name, _)| k.is_relation() && name.eq_ignore_ascii_case(n))
        });
        suggest(&ctx, &names, Dialect::Postgres, &refs)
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
    fn ctes_and_subqueries_define_tables() {
        let sql = "with recent(id, total) as (select 1, 2), \
                   named as materialized (select o.id, sum(x) as n, upper(name) label from orders o), \
                   everything as (select * from public.users) \
                   select * from (select a, b.c from t b) as sub join recent r on";
        let d = derived_tables(sql, Dialect::Postgres);
        let get = |n: &str| d.iter().find(|x| x.name == n).expect(n);
        assert_eq!(get("recent").columns, ["id", "total"]);
        assert_eq!(get("named").columns, ["id", "n", "label"]);
        assert_eq!(get("everything").star_from.as_deref(), Some("users"));
        assert_eq!(get("sub").columns, ["a", "c"]);
        assert_eq!(d.len(), 4);
    }

    #[test]
    fn completes_cte_names_and_columns_through_aliases() {
        let with = "with recent as (select id, total from orders), \
                    mine as (select * from users) ";
        assert_eq!(texts(&format!("{with}select * from rec"))[0], "recent");
        assert_eq!(
            texts(&format!("{with}select * from recent r where r.")),
            ["id", "total"]
        );
        assert_eq!(
            texts(&format!("{with}select * from mine m where m.em")),
            ["email"],
            "SELECT * takes the source table's columns"
        );
        assert_eq!(
            texts("select * from (select username u2, email from users) s where s."),
            ["u2", "email"]
        );
        // Self-join: both aliases resolve.
        let refs = tables_in(
            "select * from users a join users b on",
            Dialect::Postgres,
            |n| n == "users",
        );
        assert_eq!(refs.len(), 2, "{refs:?}");
    }

    #[test]
    fn reserved_words_are_quoted() {
        let names = [
            (ObjectKind::Table, "order", None),
            (ObjectKind::Column, "user", Some("order")),
        ];
        let ctx = context("select * from ord", 17, Dialect::Postgres).expect("ctx");
        let items = suggest(&ctx, &names, Dialect::Postgres, &[]);
        assert_eq!(items[0].text, "\"order\"");
        let ctx = context("select \"order\".us", 17, Dialect::MySql).expect("ctx");
        let items = suggest(&ctx, &names, Dialect::MySql, &[]);
        assert_eq!(items[0].text, "`user`");
    }

    #[test]
    fn exact_single_match_is_not_offered() {
        assert!(texts("select users.email").is_empty());
    }
}
