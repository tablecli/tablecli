//! SQL formatting: upper-case keywords, one clause per line, one list item
//! per line, indented subqueries and conditions.
//!
//! Built on the tokenizer, so string literals, quoted names and comments are
//! copied unchanged; only whitespace and keyword case change. Unknown syntax
//! is passed through with single spaces, never dropped.

use crate::dialect::Dialect;
use crate::tokens::{TokenKind, tokenize};

const INDENT: &str = "    ";

/// Keywords that start a clause on its own line (at the top level or in a
/// subquery; never inside function calls or other parentheses).
const CLAUSES: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "VALUES",
    "SET",
    "RETURNING",
    "INSERT",
    "UPDATE",
    "DELETE",
    "WINDOW",
    "QUALIFY",
    "JOIN",
    "LEFT",
    "RIGHT",
    "FULL",
    "INNER",
    "CROSS",
    "NATURAL",
];

/// Clauses whose comma-separated items go one per line.
const LIST_CLAUSES: &[&str] = &["SELECT", "GROUP", "ORDER", "RETURNING", "SET"];

/// Clauses whose `AND` / `OR` start an indented line.
const CONDITION_CLAUSES: &[&str] = &["WHERE", "HAVING", "ON"];

/// After these words a clause keyword is part of the previous phrase
/// (`FOR UPDATE`, `ON DELETE CASCADE`, `DELETE FROM`, `LEFT JOIN`).
const NO_BREAK_AFTER: &[&str] = &[
    "FOR",
    "ON",
    "DO",
    "KEY",
    "DELETE",
    "LEFT",
    "RIGHT",
    "FULL",
    "INNER",
    "CROSS",
    "NATURAL",
    "OUTER",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "WITHIN",
    "BY",
    "IS",
    "DISTINCT",
];

#[derive(Debug, Clone)]
struct Frame {
    subquery: bool,
    /// A `CREATE TABLE`'s column and constraint list: one item per line.
    definitions: bool,
    /// State to restore when the parenthesis closes.
    indent: usize,
    clause: Option<String>,
    list: bool,
    line_indent: usize,
}

struct Writer {
    out: String,
    /// Clause indent of the current frame.
    indent: usize,
    /// Indent of the line being written.
    line_indent: usize,
    clause: Option<String>,
    /// The current clause puts one item per line.
    list: bool,
    /// Inside `BETWEEN … AND`, whose `AND` stays inline.
    between: bool,
    /// The next token starts the statement (`WITH` only breaks there).
    statement_start: bool,
    frames: Vec<Frame>,
    prev: String,
    prev_kind: Option<TokenKind>,
    /// The `(` being written had a space before it in the input.
    spaced_paren: bool,
    /// The statement's first keyword (`CREATE`, `SELECT`…).
    first: Option<String>,
    /// In a `CREATE … TABLE` before its column list.
    create_table: bool,
}

impl Writer {
    fn newline(&mut self, indent: usize) {
        let trimmed = self.out.trim_end_matches(' ').len();
        self.out.truncate(trimmed);
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        if !self.out.is_empty() {
            for _ in 0..indent {
                self.out.push_str(INDENT);
            }
        }
        self.line_indent = indent;
    }

    fn in_subquery_or_top(&self) -> bool {
        self.frames.last().is_none_or(|f| f.subquery)
    }

    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n') || self.out.ends_with(INDENT)
    }

    fn space_before(&self, text: &str, kind: TokenKind) -> bool {
        if self.at_line_start() {
            return false;
        }
        if matches!(text, "," | ";" | ")" | "." | "::" | "]") {
            return false;
        }
        if matches!(self.prev.as_str(), "(" | "." | "::" | "[") {
            return false;
        }
        if text == "(" {
            return self.spaced_paren
                || !matches!(self.prev_kind, Some(TokenKind::Function | TokenKind::Type));
        }
        // Unary minus/plus: `-1` after an operator, `(`, `,` or a keyword.
        if matches!(self.prev.as_str(), "-" | "+")
            && kind == TokenKind::Number
            && self.out.len() >= 2
        {
            let before = self.out[..self.out.len() - 1].trim_end();
            let unary = before.is_empty()
                || before.ends_with(['(', ',', '=', '<', '>', '*', '/'])
                || before.ends_with('\n');
            if unary {
                return false;
            }
        }
        true
    }

    fn push(&mut self, text: &str, kind: TokenKind) {
        if self.space_before(text, kind) {
            self.out.push(' ');
        }
        self.out.push_str(text);
        self.prev = text.to_owned();
        self.prev_kind = Some(kind);
        self.statement_start = false;
    }
}

/// Whether the clause starting at `start` has a comma outside parentheses
/// before the next clause or the end of the statement.
fn list_has_comma(words: &[(TokenKind, String)], start: usize) -> bool {
    let mut depth = 0i32;
    for (kind, w) in &words[start..] {
        match w.as_str() {
            "(" => depth += 1,
            ")" if depth == 0 => return false,
            ")" => depth -= 1,
            ";" if depth == 0 => return false,
            "," if depth == 0 => return true,
            _ => {}
        }
        if depth == 0 && *kind == TokenKind::Keyword {
            let up = w.to_ascii_uppercase();
            if CLAUSES.contains(&up.as_str()) && up != "SELECT" && up != "SET" {
                return false;
            }
        }
    }
    false
}

/// Formats `sql`. Statements are separated by a blank line.
pub fn format_sql(sql: &str, dialect: Dialect) -> String {
    // Not SQL: left as written (a formatter for the shell's syntax is
    // for later).
    if dialect == Dialect::MongoDb {
        return sql.to_owned();
    }
    let tokens = tokenize(sql, dialect);
    // `(` written apart from a name (`INSERT INTO t (a)`) stays apart.
    let mut spaced_parens = Vec::new();
    let words: Vec<(TokenKind, String)> = tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| t.kind != TokenKind::Whitespace)
        .map(|(i, t)| {
            let text = &sql[t.range.clone()];
            if text == "(" {
                spaced_parens.push(i > 0 && tokens[i - 1].kind == TokenKind::Whitespace);
            }
            (t.kind, text.to_owned())
        })
        .collect();
    let mut spaced_parens = spaced_parens.into_iter();
    let mut w = Writer {
        out: String::with_capacity(sql.len() + sql.len() / 4),
        indent: 0,
        line_indent: 0,
        clause: None,
        list: false,
        between: false,
        statement_start: true,
        frames: Vec::new(),
        prev: String::new(),
        prev_kind: None,
        spaced_paren: false,
        first: None,
        create_table: false,
    };
    for (i, (kind, text)) in words.iter().enumerate() {
        let kind = *kind;
        let next = words.get(i + 1).map(|(_, t)| t.as_str());
        if kind == TokenKind::Comment {
            let line_comment = !text.starts_with("/*");
            if w.statement_start && !w.out.is_empty() && !w.out.ends_with('\n') {
                w.newline(0);
            }
            if !w.at_line_start() {
                w.out.push(' ');
            }
            w.out.push_str(text.trim_end());
            if line_comment {
                let indent = w.line_indent;
                w.out.push('\n');
                for _ in 0..indent {
                    w.out.push_str(INDENT);
                }
            }
            continue;
        }
        if kind == TokenKind::Keyword {
            let up = text.to_ascii_uppercase();
            if w.statement_start {
                w.first = Some(up.clone());
            }
            if up == "TABLE" && w.first.as_deref() == Some("CREATE") && w.frames.is_empty() {
                w.create_table = true;
            }
            // `CREATE TABLE … AS SELECT`: no column list.
            if up == "AS" && w.frames.is_empty() {
                w.create_table = false;
            }
            let breaks = w.in_subquery_or_top()
                && (CLAUSES.contains(&up.as_str()) && !NO_BREAK_AFTER.contains(&w.prev.as_str())
                    || up == "WITH" && w.statement_start
                    || up == "ON" && next.is_some_and(|n| n.eq_ignore_ascii_case("conflict")));
            // A JOIN's ON keeps its line; its conditions indent like WHERE's.
            if up == "ON" && w.in_subquery_or_top() {
                w.clause = Some("ON".into());
                w.list = false;
            }
            if breaks {
                let indent = w.indent;
                w.newline(indent);
                w.clause = Some(up.clone());
                w.list = LIST_CLAUSES.contains(&up.as_str()) && list_has_comma(&words, i + 1);
                w.between = false;
                w.push(&up, kind);
                if w.list
                    && !matches!(
                        next.map(str::to_ascii_uppercase).as_deref(),
                        Some("BY" | "DISTINCT" | "ALL")
                    )
                {
                    let indent = w.indent + 1;
                    w.newline(indent);
                }
                continue;
            }
            match up.as_str() {
                "BETWEEN" => w.between = true,
                "AND" | "OR"
                    if w.in_subquery_or_top()
                        && w.clause
                            .as_deref()
                            .is_some_and(|c| CONDITION_CLAUSES.contains(&c)) =>
                {
                    if up == "AND" && w.between {
                        w.between = false;
                    } else {
                        let indent = w.indent + 1;
                        w.newline(indent);
                    }
                }
                _ => {}
            }
            w.push(&up, kind);
            // `GROUP BY` / `ORDER BY` / `SELECT DISTINCT`: the list starts
            // after the second word.
            if w.list
                && matches!(up.as_str(), "BY" | "DISTINCT" | "ALL")
                && matches!(w.clause.as_deref(), Some("GROUP" | "ORDER" | "SELECT"))
                && w.at_clause_head()
            {
                let indent = w.indent + 1;
                w.newline(indent);
            }
            continue;
        }
        match text.as_str() {
            "(" => {
                w.spaced_paren = spaced_parens.next().unwrap_or(false);
                let subquery = next.is_some_and(|n| {
                    n.eq_ignore_ascii_case("select")
                        || n.eq_ignore_ascii_case("with")
                        || n.eq_ignore_ascii_case("values")
                });
                let definitions = !subquery && w.create_table && w.frames.is_empty();
                if definitions {
                    w.create_table = false;
                }
                w.frames.push(Frame {
                    subquery,
                    definitions,
                    indent: w.indent,
                    clause: w.clause.take(),
                    list: w.list,
                    line_indent: w.line_indent,
                });
                w.push("(", kind);
                w.list = false;
                if subquery {
                    w.indent = w.line_indent + 1;
                }
                if definitions {
                    w.indent = w.line_indent + 1;
                    let indent = w.indent;
                    w.newline(indent);
                }
            }
            ")" => {
                if let Some(f) = w.frames.pop() {
                    if f.subquery || f.definitions {
                        w.newline(f.line_indent);
                    }
                    w.indent = f.indent;
                    w.clause = f.clause;
                    w.list = f.list;
                    w.line_indent = f.line_indent;
                }
                w.push(")", kind);
            }
            "," => {
                w.push(",", kind);
                if w.frames.last().is_some_and(|f| f.definitions) {
                    let indent = w.indent;
                    w.newline(indent);
                } else if w.in_subquery_or_top() {
                    if w.list {
                        let indent = w.indent + 1;
                        w.newline(indent);
                    } else if w.clause.as_deref() == Some("WITH") {
                        let indent = w.indent;
                        w.newline(indent);
                    }
                }
            }
            ";" => {
                w.push(";", kind);
                w.frames.clear();
                w.indent = 0;
                w.clause = None;
                w.list = false;
                w.between = false;
                w.create_table = false;
                w.first = None;
                if i + 1 < words.len() {
                    w.out.push_str("\n\n");
                    w.line_indent = 0;
                }
                w.statement_start = true;
            }
            _ => w.push(text, kind),
        }
    }
    let out = w.out.trim_end();
    if out.is_empty() {
        sql.trim().to_owned()
    } else {
        out.to_owned()
    }
}

impl Writer {
    /// The last two words are the clause keyword and `BY`/`DISTINCT`.
    fn at_clause_head(&self) -> bool {
        let line = self.out.rsplit('\n').next().unwrap_or("").trim();
        line.split_whitespace().count() == 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(sql: &str) -> String {
        format_sql(sql, Dialect::Postgres)
    }

    /// The non-space tokens are the same, keywords aside from case.
    fn same_tokens(a: &str, b: &str) -> bool {
        let words = |s: &str| -> Vec<String> {
            tokenize(s, Dialect::Postgres)
                .into_iter()
                .filter(|t| t.kind != TokenKind::Whitespace)
                .map(|t| {
                    let w = &s[t.range];
                    if t.kind == TokenKind::Keyword {
                        w.to_ascii_uppercase()
                    } else {
                        w.trim_end().to_owned()
                    }
                })
                .collect()
        };
        words(a) == words(b)
    }

    #[test]
    fn clauses_lists_and_conditions() {
        let sql = "select a, b as total, count(*) from t join u on t.id = u.id and u.x > 1 \
                   where a = 1 and b between 2 and 3 or c is not null group by a, b order by a desc limit 10";
        assert_eq!(
            fmt(sql),
            "SELECT\n    a,\n    b AS total,\n    count(*)\nFROM t\nJOIN u ON t.id = u.id\n    AND u.x > 1\n\
             WHERE a = 1\n    AND b BETWEEN 2 AND 3\n    OR c IS NOT NULL\nGROUP BY\n    a,\n    b\n\
             ORDER BY a DESC\nLIMIT 10"
        );
    }

    #[test]
    fn create_table_lists_one_definition_per_line() {
        let sql = "create table public.users (id bigint not null, total numeric(10,2) default 0, \
                   constraint users_pkey primary key (id), foreign key (org) references orgs (id) on delete cascade);";
        let out = fmt(sql);
        assert_eq!(
            out,
            "CREATE TABLE public.users (\n    id bigint NOT NULL,\n    total numeric(10, 2) DEFAULT 0,\n    \
             CONSTRAINT users_pkey PRIMARY KEY (id),\n    FOREIGN KEY (org) REFERENCES orgs (id) ON DELETE CASCADE\n);"
        );
        assert!(same_tokens(sql, &out));
        // Formatting again changes nothing; CREATE TABLE AS keeps its query.
        assert_eq!(fmt(&out), out);
        assert!(fmt("create table t as select 1").starts_with("CREATE TABLE t AS\nSELECT"));
    }

    #[test]
    fn subqueries_indent() {
        assert_eq!(
            fmt("select * from (select id from t where x in (1, 2)) s left join v using (id)"),
            "SELECT *\nFROM (\n    SELECT id\n    FROM t\n    WHERE x IN (1, 2)\n) s\nLEFT JOIN v USING (id)"
        );
        assert_eq!(
            fmt("with a as (select 1), b as (select 2) select * from a, b"),
            "WITH a AS (\n    SELECT 1\n),\nb AS (\n    SELECT 2\n)\nSELECT *\nFROM a, b"
        );
    }

    #[test]
    fn strings_comments_and_functions_are_kept() {
        let sql = "select 'from x where' as s, coalesce(a,-1)::text -- note\nfrom t; insert into t (a) values (1), (2) returning id";
        let out = fmt(sql);
        assert_eq!(
            out,
            "SELECT\n    'from x where' AS s,\n    coalesce(a, -1)::text -- note\nFROM t;\n\n\
             INSERT INTO t (a)\nVALUES (1), (2)\nRETURNING id"
        );
        assert!(same_tokens(sql, &out));
    }

    #[test]
    fn dml_and_ddl_phrases() {
        assert_eq!(
            fmt("update t set a = 1, b = 2 where id = 3"),
            "UPDATE t\nSET\n    a = 1,\n    b = 2\nWHERE id = 3"
        );
        assert_eq!(
            fmt("delete from t where id in (select id from u)"),
            "DELETE FROM t\nWHERE id IN (\n    SELECT id\n    FROM u\n)"
        );
        assert_eq!(
            fmt("select * from t for update"),
            "SELECT *\nFROM t FOR UPDATE"
        );
        assert_eq!(
            fmt("select count(*) over (partition by a order by b) from t"),
            "SELECT count(*) OVER (PARTITION BY a ORDER BY b)\nFROM t"
        );
    }

    /// MySQL `5--3` is a subtraction: formatting it must not write `-- 3`,
    /// a comment (25.1).
    #[test]
    fn mysql_double_minus_stays_code() {
        for sql in ["select 5--3", "select 1 --1, 2", "select (--3)"] {
            let out = format_sql(sql, Dialect::MySql);
            assert!(
                tokenize(&out, Dialect::MySql)
                    .iter()
                    .all(|t| t.kind != TokenKind::Comment),
                "{sql:?} → {out:?}"
            );
            let code = |s: &str| -> Vec<String> {
                tokenize(s, Dialect::MySql)
                    .into_iter()
                    .filter(|t| t.kind != TokenKind::Whitespace)
                    .map(|t| s[t.range].to_ascii_uppercase())
                    .collect()
            };
            assert_eq!(code(sql), code(&out), "{sql:?} → {out:?}");
        }
    }

    #[test]
    fn never_loses_tokens() {
        for sql in [
            "select a from t where (a = 1 or b = 2) and c = 3",
            "create table t (id serial primary key, name text not null)",
            "select case when a > 1 then 'x' else 'y' end from t",
            "select * from t /* block */ where a = $1",
            "select extract(year from d) from t",
            "select ((",
            ")) select",
            "",
        ] {
            let out = fmt(sql);
            assert!(same_tokens(sql, &out), "{sql:?} → {out:?}");
            assert_eq!(fmt(&out), out, "formatting is stable: {sql:?}");
        }
    }
}
