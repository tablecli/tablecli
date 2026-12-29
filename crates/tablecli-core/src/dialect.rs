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
    /// ClickHouse: `` `ident` `` and `"ident"`, backslash escapes in strings
    /// and in quoted names.
    ClickHouse,
    /// MongoDB: statements in the shell's syntax (`db.orders.find({…})`,
    /// `show dbs`) and command documents (`{find: "orders"}`), not SQL.
    /// Statements end at `;` or a line break outside brackets (see
    /// [`crate::mongo`]); a collection opens with `find`.
    MongoDb,
}

impl Dialect {
    /// What this dialect's statements are called in what the application
    /// says ("Write SQL here", "Running SQL"): `SQL`, or `MongoDB
    /// statements`.
    pub fn statements_noun(self) -> &'static str {
        match self {
            Self::MongoDb => "MongoDB statements",
            _ => "SQL",
        }
    }

    /// What running a statement for its plan is called in this dialect:
    /// `EXPLAIN ANALYZE`, or MongoDB's `explain("executionStats")`.
    pub fn analyze_name(self) -> &'static str {
        match self {
            Self::MongoDb => "explain(\"executionStats\")",
            _ => "EXPLAIN ANALYZE",
        }
    }

    /// Whether its tables can have foreign keys (ClickHouse's and
    /// MongoDB's can't), so a page can point at a diagram of them.
    pub fn has_foreign_keys(self) -> bool {
        !matches!(self, Self::ClickHouse | Self::MongoDb)
    }

    /// Whether rows already in a table change only by mutation: an
    /// `UPDATE` or a `DELETE` is an `ALTER TABLE … UPDATE` (`DELETE`) that
    /// rewrites, in the background, every data part holding a matching
    /// row, and a table's key doesn't make its rows unique (ClickHouse).
    /// The grid adds rows to such a table but doesn't change or delete
    /// the ones it has: it shows the statement to run instead.
    pub fn changes_rows_by_mutation(self) -> bool {
        self == Self::ClickHouse
    }

    /// Whether [`crate::format_sql`] formats this dialect's statements
    /// (MongoDB's are left as written).
    pub fn formats(self) -> bool {
        self != Self::MongoDb
    }

    /// Quotes an identifier, escaping embedded quote characters.
    pub fn quote_ident(self, name: &str) -> String {
        if self == Self::SqlServer {
            return format!("[{}]", name.replace(']', "]]"));
        }
        if self == Self::ClickHouse {
            // A quoted name follows the rules of a string: backslash escapes.
            return format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"));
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
        // A data file: its location as a string literal, which DuckDB reads.
        if relation.kind == ObjectKind::File {
            return crate::structure::quote_literal(self, &relation.name).ok();
        }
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
        if self == Self::MongoDb {
            return crate::mongo::preview(path);
        }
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
        matches!(self, Self::MySql | Self::ClickHouse)
    }

    pub(crate) fn backtick_idents(self) -> bool {
        matches!(self, Self::MySql | Self::Sqlite | Self::ClickHouse)
    }

    pub(crate) fn bracket_idents(self) -> bool {
        matches!(self, Self::Sqlite | Self::SqlServer)
    }
}

/// A statement found by [`split_statements`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// Byte range of the statement text, trimmed, without the terminating `;`
    /// (or `GO` line).
    pub range: Range<usize>,
    /// Byte offset just past the terminating `;` (the end of the `GO` line,
    /// before its line break; or the end of input).
    pub end: usize,
}

impl Statement {
    /// The statement text within `sql`.
    pub fn text<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.range.clone()]
    }
}

/// The largest repeat count `GO n` accepts; a larger one makes the line
/// ordinary code (which the server then rejects).
const GO_MAX_COUNT: usize = 9999;

/// Splits `sql` into statements on top-level `;`, skipping chunks that contain
/// only whitespace and comments. (MongoDB's statements are split by their
/// own rules, see [`crate::mongo`].)
///
/// In a statement that creates a trigger, procedure, function or event
/// (`CREATE [OR REPLACE] [TEMP] [DEFINER = …] TRIGGER …`), a `;` inside its
/// `BEGIN … END` body does not end the statement: `BEGIN` and `CASE` open a
/// level, `END` closes one (`END IF`, `END LOOP`, `END WHILE` and `END
/// REPEAT` close blocks that never opened one). Postgres `BEGIN ATOMIC`
/// bodies follow the same rule. A plain `BEGIN;` (a transaction) is
/// ordinary.
///
/// SQL Server scripts may instead be cut into batches by `GO` lines, as in
/// its own tools: a line holding only `GO` (any case), optionally followed by
/// a repeat count (`GO 3`, at most 9999) and a `--` comment, with
/// nothing but whitespace before it. `GO` inside a string, quoted name or
/// comment is not a separator. **Once one `GO` line appears anywhere in
/// `sql`, batches are delimited by `GO` only** and `;` no longer splits, so
/// a procedure body with `;` inside stays whole; a batch is the text from
/// one `GO` line to the next (or the start/end of input). `GO n` repeats its
/// batch: it appears `n` times in the result, with the same range. Without
/// any `GO` line, statements split on `;` as in every other dialect, so
/// ordinary scripts behave the same everywhere.
pub fn split_statements(sql: &str, dialect: Dialect) -> Vec<Statement> {
    if dialect == Dialect::MongoDb {
        return crate::mongo::split(sql);
    }
    let bytes = sql.as_bytes();
    let batches = dialect == Dialect::SqlServer;
    let mut out = Vec::new();
    let mut code_start: Option<usize> = None;
    let mut code_end = 0;
    // GO mode: the current batch, and the batches cut so far.
    let mut batch_start: Option<usize> = None;
    let mut batch_end = 0;
    let mut go_batches: Vec<Statement> = Vec::new();
    let mut saw_go = false;
    // Only whitespace since the last line break (or the start).
    let mut line_blank = true;
    // The words of the current statement, for `BEGIN … END` bodies.
    let mut body = Body::default();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        if b == b'\n' {
            line_blank = true;
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if batches
            && line_blank
            && let Some((count, line_end)) = go_line(bytes, i)
        {
            saw_go = true;
            if let Some(start) = batch_start.take() {
                let batch = Statement {
                    range: start..batch_end,
                    end: line_end,
                };
                go_batches.extend(std::iter::repeat_n(batch, count));
            }
            i = line_end;
            continue;
        }
        // Comments do not count as code.
        if line_comment_at(bytes, i, dialect) {
            i = skip_line(bytes, i);
            line_blank = true;
            continue;
        }
        line_blank = false;
        if b == b'/' && next == Some(b'*') {
            i = skip_block_comment(bytes, i, dialect.nested_comments());
            continue;
        }
        if b == b';' && !body.inside() {
            body = Body::default();
            if let Some(cs) = code_start.take() {
                out.push(Statement {
                    range: cs..code_end,
                    end: i + 1,
                });
            }
            // Ordinary code inside a GO batch.
            batch_start.get_or_insert(i);
            batch_end = i + 1;
            i += 1;
            continue;
        }
        // Everything else is code; find where this token ends.
        code_start.get_or_insert(i);
        batch_start.get_or_insert(i);
        let token_end = match b {
            b'\'' => {
                let escapes = dialect.backslash_escapes() || is_escape_string_prefix(bytes, i);
                skip_quoted(bytes, i, b'\'', escapes)
            }
            // MySQL double-quoted strings take backslash escapes.
            b'"' => skip_quoted(bytes, i, b'"', dialect.backslash_escapes()),
            b'`' if dialect.backtick_idents() => {
                skip_quoted(bytes, i, b'`', dialect == Dialect::ClickHouse)
            }
            b'[' if dialect.bracket_idents() => skip_until(bytes, i + 1, b']'),
            b'$' if dialect.dollar_quotes() => skip_dollar_quoted(bytes, i),
            // A whole name, so a `$` inside or after it (`a$b$`) is part of
            // it, as in the tokenizer, and never opens a dollar quote.
            b if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 => {
                let end = word_end(bytes, i);
                body.word(&bytes[i..end], next_word(bytes, end));
                end
            }
            _ => i + 1,
        };
        code_end = token_end;
        batch_end = token_end;
        i = token_end;
    }
    if saw_go {
        if let Some(start) = batch_start {
            go_batches.push(Statement {
                range: start..batch_end,
                end: bytes.len(),
            });
        }
        return go_batches;
    }
    if let Some(cs) = code_start {
        out.push(Statement {
            range: cs..code_end,
            end: bytes.len(),
        });
    }
    out
}

/// A `GO` batch separator line starting at `i` (its first non-blank byte):
/// the repeat count and the offset of the line's end (its `\n`, or the end
/// of input).
fn go_line(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    let word = bytes.get(i..i + 2)?;
    if !word.eq_ignore_ascii_case(b"go") || bytes.get(i + 2).is_some_and(|&b| is_ident_byte(b)) {
        return None;
    }
    let blank = |j: &mut usize| {
        while bytes
            .get(*j)
            .is_some_and(|&b| b.is_ascii_whitespace() && b != b'\n')
        {
            *j += 1;
        }
    };
    let mut j = i + 2;
    blank(&mut j);
    let digits = j;
    while bytes.get(j).is_some_and(u8::is_ascii_digit) {
        j += 1;
    }
    let count = if j == digits {
        1
    } else {
        let n: usize = std::str::from_utf8(&bytes[digits..j]).ok()?.parse().ok()?;
        if n == 0 || n > GO_MAX_COUNT {
            return None;
        }
        n
    };
    blank(&mut j);
    if bytes.get(j..j + 2) == Some(b"--") {
        let end = skip_line(bytes, j);
        return Some((
            count,
            if bytes.get(end - 1) == Some(&b'\n') {
                end - 1
            } else {
                end
            },
        ));
    }
    match bytes.get(j) {
        None | Some(b'\n') => Some((count, j)),
        Some(_) => None,
    }
}

/// The statement the cursor (a byte offset) is in: the first statement whose
/// end (just past its `;`) is at or after the cursor, else the last statement.
/// A cursor right after `select 1;|` therefore runs `select 1`. In `GO` mode
/// (see [`split_statements`]) this is the batch around the cursor, once (a
/// cursor on a `GO` line picks the batch above it).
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

/// The end of the name starting at `i`, `$` included (as the tokenizer).
fn word_end(bytes: &[u8], i: usize) -> usize {
    bytes[i..]
        .iter()
        .position(|&b| !(is_ident_byte(b) || b == b'$'))
        .map_or(bytes.len(), |p| i + p)
}

/// The word after `from`, past whitespace (empty if something else follows).
fn next_word(bytes: &[u8], from: usize) -> &[u8] {
    let start = bytes[from..]
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(bytes.len(), |p| from + p);
    if bytes
        .get(start)
        .is_some_and(|&b| is_ident_byte(b) && !b.is_ascii_digit())
    {
        &bytes[start..word_end(bytes, start)]
    } else {
        &[]
    }
}

/// What the splitter knows of the statement it is in: whether it creates a
/// routine with a `BEGIN … END` body, and how deep in that body it is.
#[derive(Debug, Default)]
struct Body {
    /// Words seen so far in the statement.
    words: usize,
    /// `None` until the statement's kind is known.
    routine: Option<bool>,
    /// A `DEFINER = …` clause: the words of its value don't decide.
    definer: bool,
    depth: usize,
    /// The previous word was an `END` that closed `CASE`: this `CASE`
    /// doesn't open a level.
    skip_case: bool,
}

impl Body {
    /// Inside a body: `;` doesn't end the statement.
    fn inside(&self) -> bool {
        self.routine == Some(true) && self.depth > 0
    }

    fn word(&mut self, word: &[u8], next: &[u8]) {
        let is = |w: &[u8], k: &str| w.eq_ignore_ascii_case(k.as_bytes());
        self.words += 1;
        if self.routine.is_none() {
            self.routine = if self.words == 1 {
                (!is(word, "create")).then_some(false)
            } else if ["trigger", "procedure", "function", "event"]
                .iter()
                .any(|k| is(word, k))
            {
                Some(true)
            } else if ["or", "replace", "temp", "temporary", "constraint"]
                .iter()
                .any(|k| is(word, k))
            {
                None
            } else if is(word, "definer") {
                self.definer = true;
                None
            } else if self.definer && self.words < 8 && !is(word, "view") && !is(word, "table") {
                // `DEFINER = user@host`, `SQL SECURITY INVOKER`, …
                None
            } else {
                Some(false)
            };
            return;
        }
        if self.routine == Some(false) {
            return;
        }
        let skip_case = std::mem::take(&mut self.skip_case);
        let next_is = |words: &[&str]| words.iter().any(|k| is(next, k));
        // `BEGIN TRANSACTION` inside a body opens no block.
        let opens = is(word, "begin") && !next_is(&["tran", "transaction", "distributed", "work"])
            || is(word, "case") && !skip_case;
        if opens {
            self.depth += 1;
        } else if is(word, "end") && !next_is(&["if", "loop", "while", "repeat"]) {
            self.depth = self.depth.saturating_sub(1);
            self.skip_case = is(next, "case");
        }
    }
}

/// Whether a line comment starts at `i`: `--`, or `#` in MySQL. In MySQL
/// and MariaDB `--` starts one only before whitespace, a control character
/// or the end of the text, as their lexers have it: `5--3` is 5 minus minus
/// 3, and `1 --1` is 1 minus minus 1.
pub(crate) fn line_comment_at(bytes: &[u8], i: usize, dialect: Dialect) -> bool {
    match bytes.get(i) {
        Some(b'-') => {
            bytes.get(i + 1) == Some(&b'-')
                && (dialect != Dialect::MySql
                    || bytes.get(i + 2).is_none_or(|&b| b <= b' ' || b == 0x7f))
        }
        Some(b'#') => dialect.hash_comments(),
        _ => false,
    }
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
    fn routine_bodies_stay_whole() {
        let trigger = "create trigger tr after insert on a begin insert into log values \
                       (new.id); insert into log values (2); end";
        assert_eq!(
            texts(&format!("{trigger}; select 1;"), Dialect::Sqlite),
            vec![trigger, "select 1"]
        );
        let temp = "CREATE TEMP TRIGGER IF NOT EXISTS t2 BEFORE DELETE ON a BEGIN \
                    SELECT CASE WHEN old.id = 1 THEN RAISE(ABORT, 'no;') END; END";
        assert_eq!(
            texts(&format!("{temp};select 2"), Dialect::Sqlite),
            vec![temp, "select 2"]
        );
        let procedure = "CREATE DEFINER = `root`@`%` PROCEDURE p(IN n INT)\n\
                         BEGIN\n\
                         \x20 DECLARE x INT DEFAULT 0;\n\
                         \x20 IF n > 0 THEN SET x = 1; ELSEIF n < 0 THEN SET x = -1; END IF;\n\
                         \x20 CASE x WHEN 1 THEN SELECT 'pos;'; ELSE BEGIN SELECT 'other'; END; END CASE;\n\
                         \x20 lbl: LOOP SET x = x + 1; IF x > 3 THEN LEAVE lbl; END IF; END LOOP;\n\
                         \x20 WHILE x > 0 DO SET x = x - 1; END WHILE;\n\
                         \x20 REPEAT SET x = x + 1; UNTIL x > 2 END REPEAT;\n\
                         \x20 SELECT CASE WHEN x = 3 THEN 'three' END;\n\
                         END";
        assert_eq!(
            texts(&format!("{procedure};\ncall p(1);"), Dialect::MySql),
            vec![procedure, "call p(1)"]
        );
        let atomic = "create or replace function f(a int) returns int language sql \
                      begin atomic select a + 1; select a + 2; end";
        assert_eq!(
            texts(&format!("{atomic}; select f(1)"), Dialect::Postgres),
            vec![atomic, "select f(1)"]
        );
        // Dollar-quoted bodies, and statements without a body, as before.
        let dollar =
            "create function g() returns int as $$ begin return 1; end $$ language plpgsql";
        assert_eq!(
            texts(&format!("{dollar}; select g()"), Dialect::Postgres),
            vec![dollar, "select g()"]
        );
        assert_eq!(
            texts(
                "create function h() returns int language sql return 1; select h()",
                Dialect::Postgres
            ),
            vec![
                "create function h() returns int language sql return 1",
                "select h()"
            ]
        );
        // A table named `event`, and a transaction, are ordinary.
        assert_eq!(
            texts("create table event (begin int); select 1", Dialect::Sqlite),
            vec!["create table event (begin int)", "select 1"]
        );
        assert_eq!(
            texts("BEGIN; update t set a = 1; COMMIT;", Dialect::Sqlite),
            vec!["BEGIN", "update t set a = 1", "COMMIT"]
        );
        assert_eq!(
            texts("begin transaction; select 1; end;", Dialect::Sqlite),
            vec!["begin transaction", "select 1", "end"]
        );
    }

    /// In MySQL and MariaDB `--` starts a comment only before whitespace, a
    /// control character or the end of the text; `5--3` is 5 minus minus 3.
    #[test]
    fn mysql_double_dash_needs_whitespace() {
        assert_eq!(
            texts("select 5--3; select 2", Dialect::MySql),
            vec!["select 5--3", "select 2"]
        );
        assert_eq!(
            texts(
                "select 1 --1; set session transaction read write; delete from r2.t where 1\n or 1",
                Dialect::MySql
            ),
            vec![
                "select 1 --1",
                "set session transaction read write",
                "delete from r2.t where 1\n or 1"
            ]
        );
        // Comments: before a space, a tab, a line break, another control
        // character, or at the end.
        for sql in [
            "select 1 -- x; y\n; select 2",
            "select 1 --\tx; y\n; select 2",
            "select 1 --\n; select 2",
            "select 1 --\x01; y\n; select 2",
        ] {
            assert_eq!(texts(sql, Dialect::MySql).len(), 2, "{sql:?}");
        }
        assert_eq!(texts("select 1 --", Dialect::MySql), vec!["select 1"]);
        // Everywhere else `--` always starts a comment.
        assert_eq!(
            texts("select 5--3; select 2", Dialect::Postgres),
            vec!["select 5"]
        );
    }

    #[test]
    fn mysql_double_quotes_take_backslashes() {
        assert_eq!(
            texts(r#"select "a\"; b"; select 2"#, Dialect::MySql),
            vec![r#"select "a\"; b""#, "select 2"]
        );
        // Elsewhere a backslash is an ordinary byte in a quoted name.
        assert_eq!(
            texts(r#"select "a\"; select 2"#, Dialect::Postgres),
            vec![r#"select "a\""#, "select 2"]
        );
    }

    #[test]
    fn dollar_in_a_name_opens_no_quote() {
        assert_eq!(
            texts("select a$b$ from t; select $b$ x; $b$", Dialect::Postgres),
            vec!["select a$b$ from t", "select $b$ x; $b$"]
        );
        assert_eq!(
            texts("select x$ from t; select $1; select 2", Dialect::Postgres),
            vec!["select x$ from t", "select $1", "select 2"]
        );
    }

    /// The splitter and the tokenizer agree on where strings, comments and
    /// statements end: no statement starts or ends inside a string, quoted
    /// name or comment, and every `;` that ends a statement is a lone
    /// punctuation token.
    #[test]
    fn splitter_agrees_with_tokenizer() {
        use crate::tokens::{TokenKind, tokenize};
        let cases: &[(&str, Dialect, usize)] = &[
            (r#"select "a\"; b", 'c\'; d'; select 2"#, Dialect::MySql, 2),
            (
                "select 'it''s;' -- x;\n; select /* ; */ 2",
                Dialect::Ansi,
                2,
            ),
            (
                "select a$b$, $q$ ; $q$ from t; select $1",
                Dialect::Postgres,
                2,
            ),
            (
                "select E'a\\'; b'; select 'c\\'; select 3",
                Dialect::Postgres,
                3,
            ),
            (
                "select /* a /* b; */ c; */ 1; select 2",
                Dialect::Postgres,
                2,
            ),
            ("select `a;b`, [c;d] from t; select 2", Dialect::Sqlite, 2),
            ("select 1 # x; y\n; select 2", Dialect::MySql, 2),
            ("select 5--3; select 2 -- x;\n", Dialect::MySql, 2),
            ("select 1 --1; select 2", Dialect::MySql, 2),
            ("select 1=-- x;\n1; select 2", Dialect::Ansi, 2),
            ("select 1*/* x; */2; select 2", Dialect::Ansi, 2),
            ("select [a;b]; select 2", Dialect::SqlServer, 2),
            (
                "create trigger t after insert on a begin select ';'; select 1; end; select 2",
                Dialect::Sqlite,
                2,
            ),
            (
                "create procedure p() begin if 1 then select \"x;\"; end if; end; call p()",
                Dialect::MySql,
                2,
            ),
        ];
        for &(sql, dialect, count) in cases {
            let statements = split_statements(sql, dialect);
            assert_eq!(statements.len(), count, "{sql}: {statements:?}");
            let tokens = tokenize(sql, dialect);
            let opaque = |at: usize| {
                tokens.iter().any(|t| {
                    matches!(
                        t.kind,
                        TokenKind::String | TokenKind::QuotedIdentifier | TokenKind::Comment
                    ) && t.range.start < at
                        && at < t.range.end
                })
            };
            for s in &statements {
                assert!(
                    !opaque(s.range.start) && !opaque(s.range.end),
                    "{sql}: {s:?}"
                );
                if s.end < sql.len() || sql.ends_with(';') {
                    let semi = s.end - 1;
                    assert!(
                        tokens.iter().any(
                            |t| t.range == (semi..semi + 1) && t.kind == TokenKind::Punctuation
                        ),
                        "{sql}: `;` at {semi} is not a token of its own"
                    );
                }
            }
        }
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
    fn go_lines_cut_sql_server_batches() {
        let sql = "create procedure p as\nbegin\n  select 1;\n  select 2;\nend\ngo\n\
                   select 3; select 4\n  GO  -- done\nexec p";
        assert_eq!(
            texts(sql, Dialect::SqlServer),
            vec![
                "create procedure p as\nbegin\n  select 1;\n  select 2;\nend",
                "select 3; select 4",
                "exec p",
            ]
        );
        // Other dialects never treat GO specially.
        assert_eq!(
            texts("select 1\ngo\nselect 2; select 3", Dialect::Ansi),
            vec!["select 1\ngo\nselect 2", "select 3"]
        );
        // Without a GO line, `;` splits as before.
        assert_eq!(
            texts("select 1; select 2", Dialect::SqlServer),
            vec!["select 1", "select 2"]
        );
    }

    #[test]
    fn go_counts_and_edge_cases() {
        let sql = "insert into t default values;\r\nGO 3\r\nselect 1\n";
        assert_eq!(
            texts(sql, Dialect::SqlServer),
            vec![
                "insert into t default values;",
                "insert into t default values;",
                "insert into t default values;",
                "select 1",
            ]
        );
        // Not separators: in strings, comments and names, mid-line, a longer
        // word, a zero or oversized count, trailing text.
        for sql in [
            "select 'a\ngo\nb'",
            "select 1 /*\ngo\n*/",
            "select [x\ngo\n] from t",
            "select 1 go",
            "select 1\ngoto",
            "select 1\ngo 0",
            "select 1\ngo 10000",
            "select 1\ngo x",
            "select 1\ngo;",
        ] {
            assert_eq!(
                split_statements(sql, Dialect::SqlServer).len(),
                1,
                "{sql:?}"
            );
        }
        // Empty batches (only comments, or GO GO) are skipped.
        assert_eq!(
            texts("go\n-- c\ngo\nselect 1\ngo\n\ngo", Dialect::SqlServer),
            vec!["select 1"]
        );
        assert_eq!(
            texts("select 1\n  Go 2  ", Dialect::SqlServer),
            vec!["select 1", "select 1"]
        );
    }

    #[test]
    fn batch_under_cursor() {
        let sql = "select 1;\nselect 2\nGO\nselect 3\n";
        let at = |c| statement_at(sql, Dialect::SqlServer, c).map(|s| s.text(sql).to_owned());
        assert_eq!(at(0).as_deref(), Some("select 1;\nselect 2"));
        assert_eq!(at(12).as_deref(), Some("select 1;\nselect 2"));
        let go = sql.find("GO").expect("go");
        assert_eq!(
            at(go + 2).as_deref(),
            Some("select 1;\nselect 2"),
            "on the GO line"
        );
        assert_eq!(at(go + 3).as_deref(), Some("select 3"));
        assert_eq!(at(sql.len()).as_deref(), Some("select 3"));
        // A counted batch runs once under the cursor.
        let sql = "select 1\ngo 5\nselect 2";
        assert_eq!(
            statement_at(sql, Dialect::SqlServer, 0).map(|s| s.text(sql).to_owned()),
            Some("select 1".to_owned())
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
    fn a_data_file_is_named_by_its_location_as_a_literal() {
        let path = ObjectPath::root()
            .child(ObjectKind::Folder, "sales")
            .child(ObjectKind::File, "s3://bucket/sales/it's.parquet");
        assert_eq!(
            Dialect::DuckDb.qualified_name(&path).as_deref(),
            Some("'s3://bucket/sales/it''s.parquet'")
        );
        assert_eq!(
            Dialect::DuckDb.preview_sql(&path, 5).as_deref(),
            Some("SELECT * FROM 's3://bucket/sales/it''s.parquet' LIMIT 5")
        );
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
