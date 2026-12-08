//! SQL tokenizer for syntax highlighting.
//!
//! Shares the lexing rules of the statement splitter (quotes, comments,
//! dialect quirks) and classifies every byte of the input into a [`Token`].
//! It never fails: unterminated strings and comments run to the end of input.

use std::ops::Range;

use crate::dialect::Dialect;

/// What a token is, for colouring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    /// Reserved word or common SQL keyword (`SELECT`, `JOIN`, `NULL`...).
    Keyword,
    /// Built-in type name (`integer`, `varchar`, `timestamptz`...).
    Type,
    /// Identifier directly followed by `(`.
    Function,
    /// Other bare identifier.
    Identifier,
    /// Quoted identifier (`"x"`, `` `x` ``, `[x]`).
    QuotedIdentifier,
    /// String literal, including dollar-quoted bodies.
    String,
    /// Numeric literal.
    Number,
    /// `--`, `#` or `/* */` comment.
    Comment,
    /// Bind parameter (`$1`, `?`, `:name`, `@name`).
    Parameter,
    /// Operator (`=`, `<>`, `||`, `::`...).
    Operator,
    /// Punctuation (`,`, `;`, `(`, `)`, `.`).
    Punctuation,
    /// Spaces and newlines.
    Whitespace,
}

/// A classified byte range of the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Byte range in the input.
    pub range: Range<usize>,
    /// Classification.
    pub kind: TokenKind,
}

/// Uppercase keywords, sorted for binary search.
const KEYWORDS: &[&str] = &[
    "ABORT",
    "ADD",
    "ALL",
    "ALTER",
    "ANALYZE",
    "AND",
    "ANY",
    "AS",
    "ASC",
    "ATTACH",
    "AUTOINCREMENT",
    "BEGIN",
    "BETWEEN",
    "BY",
    "CALL",
    "CASCADE",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "COMMIT",
    "CONFLICT",
    "CONSTRAINT",
    "COPY",
    "CREATE",
    "CROSS",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "DATABASE",
    "DEFAULT",
    "DEFERRABLE",
    "DELETE",
    "DESC",
    "DESCRIBE",
    "DETACH",
    "DISTINCT",
    "DO",
    "DROP",
    "ELSE",
    "END",
    "ESCAPE",
    "EXCEPT",
    "EXCLUDE",
    "EXISTS",
    "EXPLAIN",
    "EXTENSION",
    "FALSE",
    "FETCH",
    "FILTER",
    "FIRST",
    "FOLLOWING",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "FUNCTION",
    "GLOB",
    "GRANT",
    "GROUP",
    "HAVING",
    "IF",
    "ILIKE",
    "IN",
    "INDEX",
    "INNER",
    "INSERT",
    "INSTEAD",
    "INTERSECT",
    "INTO",
    "IS",
    "ISNULL",
    "JOIN",
    "KEY",
    "LAST",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "MATERIALIZED",
    "MERGE",
    "NATURAL",
    "NO",
    "NOT",
    "NOTHING",
    "NOTNULL",
    "NULL",
    "NULLS",
    "OF",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "PARTITION",
    "PRAGMA",
    "PRECEDING",
    "PRIMARY",
    "PROCEDURE",
    "QUALIFY",
    "RANGE",
    "RECURSIVE",
    "REFERENCES",
    "REINDEX",
    "RELEASE",
    "RENAME",
    "REPLACE",
    "RESTRICT",
    "RETURNING",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SCHEMA",
    "SELECT",
    "SEQUENCE",
    "SET",
    "SHOW",
    "SIMILAR",
    "TABLE",
    "TEMP",
    "TEMPORARY",
    "THEN",
    "TO",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "UNBOUNDED",
    "UNION",
    "UNIQUE",
    "UNKNOWN",
    "UPDATE",
    "USE",
    "USING",
    "VACUUM",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
    "WITHOUT",
];

/// Uppercase built-in type names, sorted for binary search.
const TYPES: &[&str] = &[
    "BIGINT",
    "BIGSERIAL",
    "BINARY",
    "BIT",
    "BLOB",
    "BOOL",
    "BOOLEAN",
    "BYTEA",
    "CHAR",
    "CHARACTER",
    "CIDR",
    "DATE",
    "DATETIME",
    "DECIMAL",
    "DOUBLE",
    "ENUM",
    "FLOAT",
    "FLOAT4",
    "FLOAT8",
    "HUGEINT",
    "INET",
    "INT",
    "INT2",
    "INT4",
    "INT8",
    "INTEGER",
    "INTERVAL",
    "JSON",
    "JSONB",
    "LONGTEXT",
    "MEDIUMINT",
    "MONEY",
    "NUMERIC",
    "PRECISION",
    "REAL",
    "SERIAL",
    "SMALLINT",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TIMESTAMPTZ",
    "TIMETZ",
    "TINYINT",
    "UBIGINT",
    "UINTEGER",
    "UUID",
    "VARBINARY",
    "VARCHAR",
    "VARYING",
    "XML",
    "YEAR",
    "ZONE",
];

/// Words reserved in at least one supported dialect (Postgres, MySQL,
/// SQLite, DuckDB, standard SQL) that are also common names: a column or
/// table named like this must be quoted. Lower case, sorted.
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "between",
    "both",
    "by",
    "case",
    "cast",
    "check",
    "collate",
    "column",
    "constraint",
    "create",
    "cross",
    "current_date",
    "current_time",
    "current_timestamp",
    "current_user",
    "default",
    "delete",
    "desc",
    "distinct",
    "do",
    "drop",
    "else",
    "end",
    "except",
    "exists",
    "false",
    "fetch",
    "for",
    "foreign",
    "from",
    "full",
    "grant",
    "group",
    "having",
    "in",
    "index",
    "inner",
    "insert",
    "intersect",
    "interval",
    "into",
    "is",
    "join",
    "key",
    "keys",
    "leading",
    "left",
    "like",
    "limit",
    "natural",
    "not",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "primary",
    "range",
    "references",
    "right",
    "rows",
    "select",
    "session_user",
    "set",
    "some",
    "table",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "update",
    "user",
    "using",
    "values",
    "when",
    "where",
    "window",
    "with",
];

/// Whether `name` can be written without quotes in any dialect: lower-case
/// letters, digits and `_`, not starting with a digit, and not a reserved
/// word (`order`, `user`). Anything else should be quoted.
pub fn is_bare_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && RESERVED.binary_search(&name).is_err()
}

/// SQL keywords known to the tokenizer (uppercase, sorted), e.g. for
/// autocomplete.
pub fn keywords() -> &'static [&'static str] {
    KEYWORDS
}

/// Built-in type names known to the tokenizer (uppercase, sorted).
pub fn type_names() -> &'static [&'static str] {
    TYPES
}

fn is_word(list: &[&str], word: &str) -> bool {
    word.len() <= 20
        && list
            .binary_search(&word.to_ascii_uppercase().as_str())
            .is_ok()
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

/// Classifies every byte of `sql`. Adjacent tokens cover the input exactly.
pub fn tokenize(sql: &str, dialect: Dialect) -> Vec<Token> {
    if dialect == Dialect::MongoDb {
        return crate::mongo::tokenize(sql);
    }
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        let (end, kind) = if b.is_ascii_whitespace() {
            let end = bytes[i..]
                .iter()
                .position(|c| !c.is_ascii_whitespace())
                .map_or(bytes.len(), |p| i + p);
            (end, TokenKind::Whitespace)
        } else if crate::dialect::line_comment_at(bytes, i, dialect) {
            let end = bytes[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(bytes.len(), |p| i + p);
            (end, TokenKind::Comment)
        } else if b == b'/' && next == Some(b'*') {
            (
                crate::dialect::skip_block_comment(bytes, i, dialect.nested_comments()),
                TokenKind::Comment,
            )
        } else if b == b'\'' {
            let escapes =
                dialect.backslash_escapes() || crate::dialect::is_escape_string_prefix(bytes, i);
            (
                crate::dialect::skip_quoted(bytes, i, b'\'', escapes),
                TokenKind::String,
            )
        } else if b == b'"' {
            // MySQL treats double quotes as strings by default.
            let kind = if dialect == Dialect::MySql {
                TokenKind::String
            } else {
                TokenKind::QuotedIdentifier
            };
            (
                crate::dialect::skip_quoted(bytes, i, b'"', dialect.backslash_escapes()),
                kind,
            )
        } else if b == b'`' && dialect.backtick_idents() {
            (
                crate::dialect::skip_quoted(bytes, i, b'`', dialect == Dialect::ClickHouse),
                TokenKind::QuotedIdentifier,
            )
        } else if b == b'[' && dialect.bracket_idents() {
            (
                crate::dialect::skip_until(bytes, i + 1, b']'),
                TokenKind::QuotedIdentifier,
            )
        } else if b == b'$' && next.is_some_and(|c| c.is_ascii_digit()) {
            let end = bytes[i + 1..]
                .iter()
                .position(|c| !c.is_ascii_digit())
                .map_or(bytes.len(), |p| i + 1 + p);
            (end, TokenKind::Parameter)
        } else if b == b'$' && dialect.dollar_quotes() {
            let end = crate::dialect::skip_dollar_quoted(bytes, i);
            let kind = if end > i + 1 {
                TokenKind::String
            } else {
                TokenKind::Operator
            };
            (end, kind)
        } else if b == b'?' {
            (i + 1, TokenKind::Parameter)
        } else if (b == b':' || b == b'@') && next.is_some_and(is_ident_start) {
            // `::` casts are handled as operators below because the next byte
            // is ':' there.
            let end = bytes[i + 1..]
                .iter()
                .position(|&c| !is_ident_byte(c))
                .map_or(bytes.len(), |p| i + 1 + p);
            (end, TokenKind::Parameter)
        } else if b.is_ascii_digit() || b == b'.' && next.is_some_and(|c| c.is_ascii_digit()) {
            (number_end(bytes, i), TokenKind::Number)
        } else if is_ident_start(b) {
            let end = bytes[i..]
                .iter()
                .position(|&c| !is_ident_byte(c))
                .map_or(bytes.len(), |p| i + p);
            let word = &sql[i..end];
            let after = bytes[end..].iter().find(|c| !c.is_ascii_whitespace());
            let kind = if is_word(KEYWORDS, word) {
                TokenKind::Keyword
            } else if is_word(TYPES, word) {
                TokenKind::Type
            } else if after == Some(&b'(') {
                TokenKind::Function
            } else {
                TokenKind::Identifier
            };
            (end, kind)
        } else if matches!(
            b,
            b',' | b';' | b'(' | b')' | b'.' | b'[' | b']' | b'{' | b'}'
        ) {
            (i + 1, TokenKind::Punctuation)
        } else {
            // Operators: group consecutive operator characters (`<>`, `::`,
            // `||`), up to where a comment starts. `--` is never one
            // operator: in MySQL, where it may be two minus signs, a
            // formatter that writes `- -` keeps it code, `--` and a space
            // would be a comment.
            let end = (i + 1..bytes.len())
                .find(|&j| {
                    !b"+-*/<>=~!%^&|:".contains(&bytes[j])
                        || bytes[j] == b'-' && bytes[j - 1] == b'-'
                        || bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*')
                        || crate::dialect::line_comment_at(bytes, j, dialect)
                })
                .unwrap_or(bytes.len());
            // Keep UTF-8 boundaries intact for unexpected non-ASCII bytes.
            let mut end = end;
            while !sql.is_char_boundary(end) {
                end += 1;
            }
            (end, TokenKind::Operator)
        };
        out.push(Token {
            range: i..end,
            kind,
        });
        i = end;
    }
    out
}

fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    if bytes[i] == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
        i += 2;
        while bytes.get(i).is_some_and(u8::is_ascii_hexdigit) {
            i += 1;
        }
        return i;
    }
    while bytes
        .get(i)
        .is_some_and(|c| c.is_ascii_digit() || *c == b'_')
    {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1) != Some(&b'.') {
        i += 1;
        while bytes.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(bytes.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if bytes.get(j).is_some_and(u8::is_ascii_digit) {
            i = j;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind::*;

    fn kinds(sql: &str, d: Dialect) -> Vec<(&str, TokenKind)> {
        tokenize(sql, d)
            .into_iter()
            .filter(|t| t.kind != Whitespace)
            .map(|t| (&sql[t.range], t.kind))
            .collect()
    }

    #[test]
    fn keyword_lists_are_sorted() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]));
        assert!(TYPES.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn classifies_a_query() {
        assert_eq!(
            kinds(
                "select count(*), \"Name\" from users where id = $1 and x::int > 1.5e3 -- hi",
                Dialect::Postgres
            ),
            vec![
                ("select", Keyword),
                ("count", Function),
                ("(", Punctuation),
                ("*", Operator),
                (")", Punctuation),
                (",", Punctuation),
                ("\"Name\"", QuotedIdentifier),
                ("from", Keyword),
                ("users", Identifier),
                ("where", Keyword),
                ("id", Identifier),
                ("=", Operator),
                ("$1", Parameter),
                ("and", Keyword),
                ("x", Identifier),
                ("::", Operator),
                ("int", Type),
                (">", Operator),
                ("1.5e3", Number),
                ("-- hi", Comment),
            ]
        );
    }

    #[test]
    fn covers_input_exactly_including_utf8_and_unterminated() {
        for sql in [
            "select 'é;ü' /* open",
            "insert into t values ('it''s'), (0xFF)",
            "a ≠ b",
        ] {
            let toks = tokenize(sql, Dialect::Ansi);
            let mut pos = 0;
            for t in &toks {
                assert_eq!(t.range.start, pos);
                pos = t.range.end;
            }
            assert_eq!(pos, sql.len());
        }
    }

    /// MySQL: `--` is a comment only before whitespace, a control character
    /// or the end; an operator never swallows the start of a comment.
    #[test]
    fn double_dash_and_operators() {
        assert_eq!(
            kinds("select 5--3", Dialect::MySql),
            vec![
                ("select", Keyword),
                ("5", Number),
                ("-", Operator),
                ("-", Operator),
                ("3", Number)
            ]
        );
        assert_eq!(
            kinds("select 1 -- c", Dialect::MySql),
            vec![("select", Keyword), ("1", Number), ("-- c", Comment)]
        );
        assert_eq!(
            kinds("select 1 --", Dialect::MySql),
            vec![("select", Keyword), ("1", Number), ("--", Comment)]
        );
        assert_eq!(
            kinds("select 5--3", Dialect::Postgres),
            vec![("select", Keyword), ("5", Number), ("--3", Comment)]
        );
        assert_eq!(
            kinds("select 1=-- c", Dialect::Ansi),
            vec![
                ("select", Keyword),
                ("1", Number),
                ("=", Operator),
                ("-- c", Comment)
            ]
        );
        assert_eq!(
            kinds("1*/* c */", Dialect::Ansi),
            vec![("1", Number), ("*", Operator), ("/* c */", Comment)]
        );
    }

    #[test]
    fn dialect_specifics() {
        assert_eq!(
            kinds("select `a`, \"s\" # c", Dialect::MySql),
            vec![
                ("select", Keyword),
                ("`a`", QuotedIdentifier),
                (",", Punctuation),
                ("\"s\"", String),
                ("# c", Comment)
            ]
        );
        assert_eq!(
            kinds("do $$ begin end $$", Dialect::Postgres),
            vec![("do", Keyword), ("$$ begin end $$", String)]
        );
        assert_eq!(
            kinds("[weird name]", Dialect::Sqlite),
            vec![("[weird name]", QuotedIdentifier)]
        );
        assert_eq!(
            kinds(":user_id", Dialect::Sqlite),
            vec![(":user_id", Parameter)]
        );
    }
}
