//! SQL dialect knowledge: identifier quoting, qualified names and statement
//! splitting.
//!
//! The splitter is a small hand-written lexer, not a parser: it only needs to
//! know where strings, quoted identifiers and comments start and end so that
//! `;` inside them is not mistaken for a statement terminator. It works on bytes
//! and only inspects ASCII, so it is UTF-8 safe and fast on large buffers.

use std::ops::Range;

use crate::catalog::{ObjectKind, ObjectPath};

/// The SQL dialect of an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    /// Standard SQL: `"ident"`, `'string'`, `--` and `/* */` comments.
    Ansi,
    /// PostgreSQL: adds `$tag$ … $tag$` bodies, `E'…'` escape strings and nested
    /// block comments.
    Postgres,
    /// MySQL / MariaDB: `` `ident` ``, `#` comments, backslash escapes in strings.
    MySql,
    /// SQLite: accepts `"ident"`, `` `ident` `` and `[ident]`.
    Sqlite,
    /// DuckDB: Postgres-like lexing.
    DuckDb,
    /// SQL Server (T-SQL): `[ident]` (and `"ident"`), nested block comments,
    /// `TOP n` instead of `LIMIT n`.
    SqlServer,
}

impl Dialect {
    /// Quotes an identifier, escaping embedded quote characters.
    pub fn quote_ident(self, name: &str) -> String {
        if self == Self::SqlServer {
            return format!("[{}]", name.replace(']', "]]"));
        }
        let q = match self {
            Self::MySql => '`',
            _ => '"',
        };
        let mut out = String::with_capacity(name.len() + 2);
        out.push(q);
        for c in name.chars() {
            if c == q {
                out.push(q);
            }
            out.push(c);
        }
        out.push(q);
        out
    }

    /// Whether a database segment may prefix a table name
    /// (`db.schema.table` or `db.table`).
    fn qualifies_database(self) -> bool {
        !matches!(self, Self::Postgres)
    }

    /// Fully qualified, quoted name of the relation at `path`, or `None` when the
    /// path does not point at (or into) a relation.
    pub fn qualified_name(self, path: &ObjectPath) -> Option<String> {
        let relation = path.relation()?;
        let mut parts = Vec::with_capacity(3);
        if self.qualifies_database()
            && let Some(db) = path.find(ObjectKind::Database)
        {
            parts.push(self.quote_ident(db));
        }
        if let Some(schema) = path.find(ObjectKind::Schema) {
            parts.push(self.quote_ident(schema));
        }
        parts.push(self.quote_ident(&relation.name));
        Some(parts.join("."))
    }

    /// `SELECT * … LIMIT n` (`SELECT TOP n * …` on SQL Server) for the
    /// relation at `path`.
    pub fn preview_sql(self, path: &ObjectPath, limit: u64) -> Option<String> {
        let name = self.qualified_name(path)?;
        Some(self.limited_select(&format!("* FROM {name}"), limit))
    }

    /// `SELECT <body>` returning at most `limit` rows, where `body` is
    /// everything after `SELECT` (columns, `FROM`, `WHERE`, `ORDER BY`):
    /// `SELECT body LIMIT n`, or `SELECT TOP n body` on SQL Server.
    pub fn limited_select(self, body: &str, limit: u64) -> String {
        match self {
            Self::SqlServer => format!("SELECT TOP {limit} {body}"),
            _ => format!("SELECT {body} LIMIT {limit}"),
        }
    }

    pub(crate) fn dollar_quotes(self) -> bool {
        matches!(self, Self::Postgres | Self::DuckDb)
    }

    pub(crate) fn nested_comments(self) -> bool {
        matches!(self, Self::Postgres | Self::DuckDb | Self::SqlServer)
    }

    pub(crate) fn hash_comments(self) -> bool {
        matches!(self, Self::MySql)
    }

    pub(crate) fn backslash_escapes(self) -> bool {
        matches!(self, Self::MySql)
    }

    pub(crate) fn backtick_idents(self) -> bool {
        matches!(self, Self::MySql | Self::Sqlite)
    }

    pub(crate) fn bracket_idents(self) -> bool {
        matches!(self, Self::Sqlite | Self::SqlServer)
    }
}

/// A statement found by [`split_statements`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// Byte range of the statement text, trimmed, without the terminating `;`.
    pub range: Range<usize>,
    /// Byte offset just past the terminating `;` (or the end of input).
    pub end: usize,
}

impl Statement {
    /// The statement text within `sql`.
    pub fn text<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.range.clone()]
    }
}

/// Splits `sql` into statements on top-level `;`, skipping chunks that contain
/// only whitespace and comments.
pub fn split_statements(sql: &str, dialect: Dialect) -> Vec<Statement> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut code_start: Option<usize> = None;
    let mut code_end = 0;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        // Comments do not count as code.
        if b == b'-' && next == Some(b'-') || b == b'#' && dialect.hash_comments() {
            i = skip_line(bytes, i);
            continue;
        }
        if b == b'/' && next == Some(b'*') {
            i = skip_block_comment(bytes, i, dialect.nested_comments());
            continue;
        }
        if b == b';' {
            if let Some(cs) = code_start.take() {
                out.push(Statement {
                    range: cs..code_end,
                    end: i + 1,
                });
            }
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Everything else is code; find where this token ends.
        code_start.get_or_insert(i);
        let token_end = match b {
            b'\'' => {
                let escapes = dialect.backslash_escapes() || is_escape_string_prefix(bytes, i);
                skip_quoted(bytes, i, b'\'', escapes)
            }
            b'"' => skip_quoted(bytes, i, b'"', false),
            b'`' if dialect.backtick_idents() => skip_quoted(bytes, i, b'`', false),
            b'[' if dialect.bracket_idents() => skip_until(bytes, i + 1, b']'),
            b'$' if dialect.dollar_quotes() => skip_dollar_quoted(bytes, i),
            _ => i + 1,
        };
        code_end = token_end;
        i = token_end;
    }
    if let Some(cs) = code_start {
        out.push(Statement {
            range: cs..code_end,
            end: bytes.len(),
        });
    }
    out
}

/// The statement the cursor (a byte offset) is in: the first statement whose
/// end (just past its `;`) is at or after the cursor, else the last statement.
/// A cursor right after `select 1;|` therefore runs `select 1`.
pub fn statement_at(sql: &str, dialect: Dialect, cursor: usize) -> Option<Statement> {
    let statements = split_statements(sql, dialect);
    let idx = statements
        .iter()
        .position(|s| cursor <= s.end)
        .or_else(|| statements.len().checked_sub(1))?;
    statements.into_iter().nth(idx)
}

/// `E'…'` / `e'…'` escape-string prefix (Postgres), where the `E` is not the
/// tail of a longer identifier.
pub(crate) fn is_escape_string_prefix(bytes: &[u8], quote: usize) -> bool {
    if quote == 0 || !matches!(bytes[quote - 1], b'E' | b'e') {
        return false;
    }
    quote < 2 || !is_ident_byte(bytes[quote - 2])
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn skip_line(bytes: &[u8], i: usize) -> usize {
    bytes[i..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |p| i + p + 1)
}

pub(crate) fn skip_block_comment(bytes: &[u8], mut i: usize, nested: bool) -> usize {
    let mut depth = 0usize;
    while i < bytes.len() {
        match (bytes[i], bytes.get(i + 1).copied()) {
            (b'/', Some(b'*')) if depth == 0 || nested => {
                depth += 1;
                i += 2;
            }
            (b'*', Some(b'/')) => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return i;
                }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

/// Skips a quoted run starting at `i` (which holds `quote`). A doubled quote is
/// an escaped quote; with `backslash`, `\x` escapes any byte.
pub(crate) fn skip_quoted(bytes: &[u8], i: usize, quote: u8, backslash: bool) -> usize {
    let mut j = i + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if backslash && b == b'\\' {
            j += 2;
            continue;
        }
        if b == quote {
            if bytes.get(j + 1) == Some(&quote) {
                j += 2;
                continue;
            }
            return j + 1;
        }
        j += 1;
    }
    bytes.len()
}

pub(crate) fn skip_until(bytes: &[u8], from: usize, end: u8) -> usize {
    bytes[from.min(bytes.len())..]
        .iter()
        .position(|&b| b == end)
        .map_or(bytes.len(), |p| from + p + 1)
}

/// Skips `$tag$ … $tag$` starting at `i`. A `$` that does not open a valid tag
/// (e.g. `$1` parameters) is a single byte of code.
pub(crate) fn skip_dollar_quoted(bytes: &[u8], i: usize) -> usize {
    let tag_len = bytes[i + 1..]
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80));
    let Some(tag_len) = tag_len else {
        return i + 1;
    };
    let close = i + 1 + tag_len;
    if bytes[close] != b'$' || bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        return i + 1;
    }
    let tag = &bytes[i..=close];
    let body = close + 1;
    bytes[body..]
        .windows(tag.len())
        .position(|w| w == tag)
        .map_or(bytes.len(), |p| body + p + tag.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str, d: Dialect) -> Vec<&str> {
        split_statements(sql, d)
            .iter()
            .map(|s| s.text(sql))
            .collect()
    }

    #[test]
    fn splits_simple_statements() {
        assert_eq!(
            texts("select 1;  select 2 ;\n\n select 3", Dialect::Ansi),
            vec!["select 1", "select 2", "select 3"]
        );
    }

    #[test]
    fn ignores_semicolons_in_strings_and_comments() {
        let sql = "select ';', \"a;b\" -- c;d\n from t /* x; y */; select 2";
        assert_eq!(
            texts(sql, Dialect::Ansi),
            vec!["select ';', \"a;b\" -- c;d\n from t", "select 2"]
        );
    }

    #[test]
    fn skips_comment_only_chunks() {
        assert_eq!(
            texts("-- hello\n; /* x */ ;", Dialect::Ansi),
            Vec::<&str>::new()
        );
        assert_eq!(texts("-- lead\nselect 1", Dialect::Ansi), vec!["select 1"]);
    }

    #[test]
    fn doubled_quotes_escape() {
        assert_eq!(
            texts("select 'it''s;'; select 2", Dialect::Ansi),
            vec!["select 'it''s;'", "select 2"]
        );
    }

    #[test]
    fn postgres_dollar_quotes_and_params() {
        let sql = "create function f() returns int as $body$ select 1; $body$ language sql; \
                   select $1; select $$a;b$$";
        assert_eq!(
            texts(sql, Dialect::Postgres),
            vec![
                "create function f() returns int as $body$ select 1; $body$ language sql",
                "select $1",
                "select $$a;b$$",
            ]
        );
    }

    #[test]
    fn postgres_escape_strings_and_nested_comments() {
        assert_eq!(
            texts(r"select E'a\';b'; select 'x\'; select 3", Dialect::Postgres),
            vec![r"select E'a\';b'", r"select 'x\'", "select 3"]
        );
        assert_eq!(
            texts("select /* a /* b; */ c; */ 1; select 2", Dialect::Postgres),
            vec!["select /* a /* b; */ c; */ 1", "select 2"]
        );
    }

    #[test]
    fn mysql_backticks_hash_comments_backslashes() {
        let sql = "select `a;b`, 'x\\';y' # c;d\nfrom t; select 2";
        assert_eq!(
            texts(sql, Dialect::MySql),
            vec!["select `a;b`, 'x\\';y' # c;d\nfrom t", "select 2"]
        );
    }

    #[test]
    fn sqlite_bracket_identifiers() {
        assert_eq!(
            texts("select [a;b] from t; select 2", Dialect::Sqlite),
            vec!["select [a;b] from t", "select 2"]
        );
    }

    #[test]
    fn sql_server_brackets_and_top() {
        assert_eq!(
            texts(
                "select [a;b] /* x /* y; */ z; */ from t; select 2",
                Dialect::SqlServer
            ),
            vec!["select [a;b] /* x /* y; */ z; */ from t", "select 2"]
        );
        assert_eq!(Dialect::SqlServer.quote_ident("we]ird"), "[we]]ird]");
        let path = ObjectPath::root()
            .child(ObjectKind::Database, "shop")
            .child(ObjectKind::Schema, "dbo")
            .child(ObjectKind::Table, "orders");
        assert_eq!(
            Dialect::SqlServer.preview_sql(&path, 50).as_deref(),
            Some("SELECT TOP 50 * FROM [shop].[dbo].[orders]")
        );
        assert_eq!(
            Dialect::Ansi.limited_select("* FROM t ORDER BY a", 5),
            "SELECT * FROM t ORDER BY a LIMIT 5"
        );
    }

    #[test]
    fn unterminated_constructs_run_to_end() {
        assert_eq!(
            texts("select 'abc; def", Dialect::Ansi),
            vec!["select 'abc; def"]
        );
        assert_eq!(texts("select 1 /* open; ", Dialect::Ansi), vec!["select 1"]);
    }

    #[test]
    fn utf8_is_preserved() {
        assert_eq!(
            texts("select 'é;ü'; select '日本'", Dialect::Ansi),
            vec!["select 'é;ü'", "select '日本'"]
        );
    }

    #[test]
    fn statement_under_cursor() {
        let sql = "select 1;\nselect 2;\n\n";
        let at = |c| statement_at(sql, Dialect::Ansi, c).map(|s| s.text(sql).to_owned());
        assert_eq!(at(0).as_deref(), Some("select 1"));
        assert_eq!(at(8).as_deref(), Some("select 1"));
        assert_eq!(at(9).as_deref(), Some("select 1"), "right after the `;`");
        assert_eq!(at(10).as_deref(), Some("select 2"));
        assert_eq!(at(sql.len()).as_deref(), Some("select 2"));
        assert_eq!(statement_at("  ", Dialect::Ansi, 1), None);
    }

    #[test]
    fn quoting_and_qualified_names() {
        assert_eq!(Dialect::Ansi.quote_ident("we\"ird"), "\"we\"\"ird\"");
        assert_eq!(Dialect::MySql.quote_ident("a`b"), "`a``b`");
        let path = ObjectPath::root()
            .child(ObjectKind::Database, "main")
            .child(ObjectKind::Table, "users");
        assert_eq!(
            Dialect::Sqlite.preview_sql(&path, 100).as_deref(),
            Some("SELECT * FROM \"main\".\"users\" LIMIT 100")
        );
        let pg = ObjectPath::root()
            .child(ObjectKind::Schema, "public")
            .child(ObjectKind::View, "v");
        assert_eq!(
            Dialect::Postgres.qualified_name(&pg).as_deref(),
            Some("\"public\".\"v\"")
        );
        assert_eq!(Dialect::Ansi.qualified_name(&ObjectPath::root()), None);
    }
}
