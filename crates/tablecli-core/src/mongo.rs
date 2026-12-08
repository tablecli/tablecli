//! MongoDB statements as the shell writes them (`db.orders.find({…})`,
//! `{find: "orders"}`, `show dbs`), as far as the application needs them
//! without the adapter: where one statement ends and the next starts, the
//! words to colour, and whether a statement only reads.
//!
//! This is a lexer, not a parser: the adapter reads values and calls for
//! real (`tablecli-mongodb`'s `parse` and `shell`). The lists of what
//! reads and what writes are here, once, and the adapter checks the
//! commands it builds against the same lists.
//!
//! Whether a statement reads (see [`read_only_violation`]) is decided
//! from its shape: a method of a collection known to read, a command
//! document whose command is known to read (an `aggregate` without a
//! `$out` or `$merge` stage, an `explain` of a read), or a helper (`show`,
//! `use`). Anything else, a command not in the list included, is a write,
//! as an unknown SQL statement is ([ADR 0022]).
//!
//! [ADR 0022]: https://github.com/tablecli/tablecli/blob/main/docs/decisions/0022-mongodb-reads-and-writes.md

use std::ops::Range;

use crate::dialect::Statement;
use crate::tokens::{Token, TokenKind};

/// Commands that only read (lowercase), which a read-only connection
/// runs. `aggregate` reads unless a stage writes ([`stage_writes`]);
/// `explain` reads when what it explains does (and is decided by that).
const READ_COMMANDS: &[&str] = &[
    "aggregate",
    "buildinfo",
    "collstats",
    "connectionstatus",
    "connpoolstats",
    "count",
    "currentop",
    "datasize",
    "dbhash",
    "dbstats",
    "distinct",
    "features",
    "find",
    "getcmdlineopts",
    "getdefaultrwconcern",
    "getlog",
    "getmore",
    "getparameter",
    "hello",
    "hostinfo",
    "ismaster",
    "listcollections",
    "listcommands",
    "listdatabases",
    "listindexes",
    "listsearchindexes",
    "lockinfo",
    "ping",
    "replsetgetconfig",
    "replsetgetstatus",
    "rolesinfo",
    "serverstatus",
    "top",
    "usersinfo",
    "whatsmyuri",
];

/// Commands that destroy data, for the confirmation on connections that
/// ask before destructive statements (lowercase).
const DESTRUCTIVE_COMMANDS: &[&str] = &["delete", "drop", "dropdatabase", "dropindexes"];

/// Methods of a collection that only read, as the shell names them.
pub const READ_METHODS: &[&str] = &[
    "find",
    "findOne",
    "aggregate",
    "countDocuments",
    "estimatedDocumentCount",
    "distinct",
    "getIndexes",
    "stats",
];

/// Methods of a collection or a database that write, as the shell names
/// them. They are recognised to be refused with a message that says so
/// (this version reads only), not run.
pub const WRITE_METHODS: &[&str] = &[
    "insert",
    "insertOne",
    "insertMany",
    "update",
    "updateOne",
    "updateMany",
    "replaceOne",
    "remove",
    "deleteOne",
    "deleteMany",
    "findAndModify",
    "findOneAndUpdate",
    "findOneAndReplace",
    "findOneAndDelete",
    "bulkWrite",
    "save",
    "drop",
    "createIndex",
    "createIndexes",
    "ensureIndex",
    "dropIndex",
    "dropIndexes",
    "hideIndex",
    "unhideIndex",
    "renameCollection",
    "createCollection",
    "createView",
    "dropDatabase",
    "createSearchIndex",
    "dropSearchIndex",
    "updateSearchIndex",
    "compactStructuredEncryptionData",
];

/// Of [`WRITE_METHODS`], those that destroy data.
const DESTRUCTIVE_METHODS: &[&str] = &[
    "remove",
    "deleteOne",
    "deleteMany",
    "findOneAndDelete",
    "drop",
    "dropIndex",
    "dropIndexes",
    "dropDatabase",
];

/// Methods that may follow `find(…)` (`find(…).sort(…)`) and change
/// nothing: options of the query, each a field of the `find` command,
/// `explain`, and habits of the shell (`toArray`, `pretty`, `count`).
/// The adapter's parser accepts exactly these after `find` (ADR 0022).
pub const CURSOR_METHODS: &[&str] = &[
    "sort",
    "limit",
    "skip",
    "projection",
    "hint",
    "collation",
    "maxTimeMS",
    "batchSize",
    "comment",
    "allowDiskUse",
    "min",
    "max",
    "returnKey",
    "showRecordId",
    "noCursorTimeout",
    "readConcern",
    "explain",
    "toArray",
    "pretty",
    "count",
];

/// Methods that may follow `aggregate(…)`: those of the shell's
/// aggregation cursor that are a field of the `aggregate` command
/// (`batchSize`, `maxTimeMS`; its other options are its second argument),
/// `explain`, `toArray` and `pretty`. The adapter's parser accepts
/// exactly these after `aggregate`.
pub const AGGREGATE_CURSOR_METHODS: &[&str] =
    &["batchSize", "maxTimeMS", "explain", "toArray", "pretty"];

/// Whether the command `name` only reads (any case). `explain` isn't
/// decided by its name: see the module's documentation.
pub fn command_reads(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower != "explain" && READ_COMMANDS.contains(&lower.as_str())
}

/// Whether an aggregation stage named `name` (`$out`, `$merge`) writes.
pub fn stage_writes(name: &str) -> bool {
    matches!(name, "$out" | "$merge")
}

/// Whether the command `name` destroys data (any case).
pub fn command_destroys(name: &str) -> bool {
    DESTRUCTIVE_COMMANDS.contains(&name.to_ascii_lowercase().as_str())
}

/// `s` as a string in double quotes, escaped as JSON escapes it.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The collection's name as the shell writes it after `db`:
/// `.orders`, `.system.profile`, or `.getCollection("my orders")`.
fn collection_part(name: &str) -> String {
    let plain = name.split('.').all(|part| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    });
    if plain {
        format!(".{name}")
    } else {
        format!(".getCollection({})", quote(name))
    }
}

/// The statement that opens the collection or view at `path`: all of it,
/// in its database (the row limit is the application's, so the statement
/// has none): `db.getSiblingDB("shop").orders.find({})`.
pub(crate) fn preview(path: &crate::catalog::ObjectPath) -> Option<String> {
    use crate::catalog::ObjectKind;
    let db = path.find(ObjectKind::Database)?;
    let name = path
        .find(ObjectKind::Collection)
        .or_else(|| path.find(ObjectKind::View))?;
    Some(format!(
        "db.getSiblingDB({}){}.find({{}})",
        quote(db),
        collection_part(name)
    ))
}

// ----- lexing -----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lex {
    Space,
    Comment,
    /// `'…'`, `"…"` or `` `…` `` (a template, which the adapter refuses).
    Str,
    Regex,
    Number,
    Word,
    /// One character of anything else.
    Punct,
}

#[derive(Debug, Clone)]
struct Lexeme {
    kind: Lex,
    range: Range<usize>,
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_word_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Cuts `src` into lexemes covering it exactly. A string ends at its
/// quote or at a line break (as in JavaScript, which has no line break in
/// a string), a `/* */` comment at its end or the end of the text; `/`
/// starts a regular expression where a value may start (after `:`, `,`,
/// `(`, `[`, `{` or at the start), if it closes on the same line.
fn lex(src: &str) -> Vec<Lexeme> {
    let mut out: Vec<Lexeme> = Vec::new();
    let mut i = 0;
    let at = |i: usize| src.get(i..).and_then(|s| s.chars().next());
    while let Some(c) = at(i) {
        let rest = &src[i..];
        let (kind, len) = if c.is_whitespace() {
            let len = rest
                .char_indices()
                .find(|(_, c)| !c.is_whitespace())
                .map_or(rest.len(), |(p, _)| p);
            (Lex::Space, len)
        } else if rest.starts_with("//") {
            (Lex::Comment, rest.find('\n').unwrap_or(rest.len()))
        } else if let Some(body) = rest.strip_prefix("/*") {
            (Lex::Comment, body.find("*/").map_or(rest.len(), |e| e + 4))
        } else if matches!(c, '"' | '\'' | '`') {
            (Lex::Str, string_len(rest, c))
        } else if c == '/'
            && value_may_start(&out, src)
            && let Some(len) = regex_len(rest)
        {
            (Lex::Regex, len)
        } else if c.is_ascii_digit()
            || c == '.' && rest[1..].starts_with(|d: char| d.is_ascii_digit())
        {
            (Lex::Number, number_len(rest))
        } else if is_word_start(c) {
            let len = rest
                .char_indices()
                .find(|(_, c)| !is_word_part(*c))
                .map_or(rest.len(), |(p, _)| p);
            (Lex::Word, len)
        } else {
            (Lex::Punct, c.len_utf8())
        };
        out.push(Lexeme {
            kind,
            range: i..i + len,
        });
        i += len;
    }
    out
}

/// The length of the string at the start of `s`, opened by `quote`.
fn string_len(s: &str, quote: char) -> usize {
    let mut chars = s.char_indices().skip(1);
    while let Some((p, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '\n' if quote != '`' => return p,
            c if c == quote => return p + c.len_utf8(),
            _ => {}
        }
    }
    s.len()
}

/// The length of the regular expression at the start of `s` (`/…/flags`),
/// or `None` if it doesn't close on its line.
fn regex_len(s: &str) -> Option<usize> {
    let mut chars = s.char_indices().skip(1);
    let mut in_class = false;
    while let Some((p, c)) = chars.next() {
        match c {
            '\n' => return None,
            '\\' => {
                if chars.next().is_some_and(|(_, c)| c == '\n') {
                    return None;
                }
            }
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => {
                let flags = s[p + 1..]
                    .char_indices()
                    .find(|(_, c)| !c.is_ascii_alphabetic())
                    .map_or(s.len() - p - 1, |(q, _)| q);
                return Some(p + 1 + flags);
            }
            _ => {}
        }
    }
    None
}

fn number_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let sign_after_exponent = matches!(b, b'+' | b'-')
            && i > 0
            && matches!(bytes[i - 1], b'e' | b'E')
            && !s.starts_with("0x")
            && !s.starts_with("0X");
        if b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || sign_after_exponent {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Whether a value may start after the lexemes so far: a `/` there opens a
/// regular expression.
fn value_may_start(before: &[Lexeme], src: &str) -> bool {
    match before
        .iter()
        .rev()
        .find(|l| !matches!(l.kind, Lex::Space | Lex::Comment))
    {
        None => true,
        Some(l) => {
            l.kind == Lex::Punct
                && matches!(&src[l.range.clone()], "(" | "," | ":" | "[" | "{" | ";")
        }
    }
}

/// The text's tokens for the editor's colours: strings and regular
/// expressions as strings, `db`, `show`, `use`, `true`, `false`, `null`
/// and `new` as keywords, a name before `(` as a function.
pub(crate) fn tokenize(src: &str) -> Vec<Token> {
    let lexemes = lex(src);
    let mut out = Vec::with_capacity(lexemes.len());
    for (i, l) in lexemes.iter().enumerate() {
        let text = &src[l.range.clone()];
        let kind = match l.kind {
            Lex::Space => TokenKind::Whitespace,
            Lex::Comment => TokenKind::Comment,
            Lex::Str | Lex::Regex => TokenKind::String,
            Lex::Number => TokenKind::Number,
            Lex::Word => {
                let called = lexemes[i + 1..]
                    .iter()
                    .find(|n| n.kind != Lex::Space)
                    .is_some_and(|n| &src[n.range.clone()] == "(");
                if matches!(
                    text,
                    "db" | "show" | "use" | "true" | "false" | "null" | "new"
                ) {
                    TokenKind::Keyword
                } else if called {
                    TokenKind::Function
                } else {
                    TokenKind::Identifier
                }
            }
            Lex::Punct if matches!(text, "," | ";" | "(" | ")" | "." | "[" | "]" | "{" | "}") => {
                TokenKind::Punctuation
            }
            Lex::Punct => TokenKind::Operator,
        };
        out.push(Token {
            range: l.range.clone(),
            kind,
        });
    }
    out
}

// ----- statements -------------------------------------------------------------------

/// Splits `src` into statements: at a `;` outside brackets, and at a line
/// break outside brackets unless the statement goes on (the next line
/// starts with `.`, as a chained `.sort(…)` does, or the line ends with
/// `.` or `,`). A `;` or a line break inside `{}`, `[]` or `()`, a string,
/// a regular expression or a comment ends nothing. Chunks of only spaces
/// and comments are left out.
///
/// A statement that ends at a line break has its `end` at that line
/// break, so a cursor at the end of the line is in it, and one at the
/// start of the next line is in the next.
pub(crate) fn split(src: &str) -> Vec<Statement> {
    let lexemes = lex(src);
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    let mut code_end = 0;
    // The last lexeme of code, for a line that ends with `.` or `,`.
    let mut last: Option<&str> = None;
    for (i, l) in lexemes.iter().enumerate() {
        let text = &src[l.range.clone()];
        match l.kind {
            Lex::Space => {
                let Some(nl) = text.find('\n') else { continue };
                if depth > 0 || start.is_none() || matches!(last, Some("." | ",")) {
                    continue;
                }
                let next = lexemes[i + 1..]
                    .iter()
                    .find(|n| !matches!(n.kind, Lex::Space | Lex::Comment));
                if next.is_some_and(|n| n.kind == Lex::Punct && &src[n.range.clone()] == ".") {
                    continue;
                }
                if let Some(s) = start.take() {
                    out.push(Statement {
                        range: s..code_end,
                        end: l.range.start + nl,
                    });
                }
                last = None;
            }
            Lex::Comment => {}
            Lex::Punct if text == ";" && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(Statement {
                        range: s..code_end,
                        end: l.range.end,
                    });
                }
                last = None;
            }
            _ => {
                if l.kind == Lex::Punct {
                    match text {
                        "{" | "[" | "(" => depth += 1,
                        "}" | "]" | ")" => depth = depth.saturating_sub(1),
                        _ => {}
                    }
                }
                start.get_or_insert(l.range.start);
                code_end = l.range.end;
                last = Some(text);
            }
        }
    }
    if let Some(s) = start {
        out.push(Statement {
            range: s..code_end,
            end: src.len(),
        });
    }
    out
}

// ----- reading or writing -----------------------------------------------------------

/// The code of a statement: its lexemes without spaces and comments, with
/// their text.
struct Code<'a> {
    items: Vec<(Lex, &'a str)>,
}

impl<'a> Code<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            items: lex(src)
                .into_iter()
                .filter(|l| !matches!(l.kind, Lex::Space | Lex::Comment))
                .map(|l| (l.kind, &src[l.range]))
                .collect(),
        }
    }

    fn text(&self, i: usize) -> Option<&'a str> {
        self.items.get(i).map(|(_, t)| *t)
    }

    fn is(&self, i: usize, text: &str) -> bool {
        self.items
            .get(i)
            .is_some_and(|(k, t)| *k == Lex::Punct && *t == text)
    }

    fn word(&self, i: usize) -> Option<&'a str> {
        match self.items.get(i) {
            Some((Lex::Word, t)) => Some(t),
            _ => None,
        }
    }

    /// The index just past the bracket closing the one at `open`.
    fn closing(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (i, (k, t)) in self.items.iter().enumerate().skip(open) {
            if *k != Lex::Punct {
                continue;
            }
            match *t {
                "{" | "[" | "(" => depth += 1,
                "}" | "]" | ")" => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// A key as written: a name, or a string without its quotes (one with
    /// an escape isn't read, and so matches no name in the lists).
    fn key(&self, i: usize) -> Option<String> {
        match self.items.get(i)? {
            (Lex::Word, t) => Some((*t).to_owned()),
            (Lex::Str, t) if t.len() >= 2 && !t.contains('\\') => {
                let q = t.chars().next()?;
                t.strip_prefix(q)?.strip_suffix(q).map(str::to_owned)
            }
            _ => None,
        }
    }

    /// Whether a key that writes (`$out`, `$merge`) is anywhere in
    /// `range`.
    fn writing_stage(&self, mut range: Range<usize>) -> bool {
        range.any(|i| self.is(i + 1, ":") && self.key(i).is_some_and(|k| stage_writes(&k)))
    }
}

/// What a statement does, for the guards.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Effect {
    Reads,
    /// Writes, or isn't known to only read: what, in words.
    Writes(String),
}

/// Whether the command document at `open` (a `{`) reads.
fn document_effect(code: &Code, open: usize, depth: usize) -> Effect {
    let unknown = || Effect::Writes("this statement".into());
    if depth > 4 || !code.is(open, "{") {
        return unknown();
    }
    let Some(end) = code.closing(open) else {
        return unknown();
    };
    // The first key, past a `$db` (which the adapter takes out).
    let mut i = open + 1;
    let name = loop {
        let Some(key) = code.key(i) else {
            return unknown();
        };
        if key != "$db" {
            break key;
        }
        // `$db: "name",`
        if !code.is(i + 1, ":") || !code.is(i + 3, ",") {
            return unknown();
        }
        i += 4;
    };
    if !code.is(i + 1, ":") {
        return unknown();
    }
    if name.eq_ignore_ascii_case("explain") {
        return match document_effect(code, i + 2, depth + 1) {
            Effect::Reads => Effect::Reads,
            Effect::Writes(_) => Effect::Writes(format!("`{name}` of a command that writes")),
        };
    }
    if !command_reads(&name) {
        return Effect::Writes(format!("`{name}`"));
    }
    if name.eq_ignore_ascii_case("aggregate") && code.writing_stage(open..end) {
        return Effect::Writes(format!(
            "`{name}` with a stage that writes ($out or $merge)"
        ));
    }
    Effect::Reads
}

/// What a statement is, as far as its shape says.
enum Shape<'s> {
    /// A command document: the `{` it starts at.
    Command(usize),
    /// A method: its name, the range of its arguments' code (the
    /// parentheses included), and whether it is a collection's (else the
    /// database's).
    Method {
        name: &'s str,
        args: Range<usize>,
        collection: bool,
    },
    /// `show …`, `use …`.
    Helper,
    /// Nothing but spaces and comments.
    Empty,
    /// Something else: not known to only read.
    Unknown,
}

/// A part of `db.…`: a name, or a call with the range of its arguments.
enum Part<'s> {
    Name,
    Call(&'s str, Range<usize>),
}

/// The shape of the statement whose code is `code`.
fn shape<'s>(code: &Code<'s>) -> Shape<'s> {
    let Some(first) = code.text(0) else {
        return Shape::Empty;
    };
    // A `;` at the end, as the shell allows.
    let len = if code.is(code.items.len() - 1, ";") {
        code.items.len() - 1
    } else {
        code.items.len()
    };
    if first == "{" {
        return if code.closing(0) == Some(len) {
            Shape::Command(0)
        } else {
            Shape::Unknown
        };
    }
    match code.word(0) {
        // `show dbs`; `use name` (a name may hold `-` and such, never a
        // `;`: the adapter takes the rest of the statement as the name).
        Some("show") if len == 2 && code.word(1).is_some() => return Shape::Helper,
        Some("use") if len >= 2 && (1..len).all(|i| !code.is(i, ";")) => return Shape::Helper,
        Some("db") => {}
        _ => return Shape::Unknown,
    }
    let mut parts = Vec::new();
    let mut i = 1;
    while i < len {
        let Some(name) = code.word(i + 1).filter(|_| code.is(i, ".")) else {
            return Shape::Unknown;
        };
        if code.is(i + 2, "(") {
            let Some(end) = code.closing(i + 2).filter(|e| *e <= len) else {
                return Shape::Unknown;
            };
            parts.push(Part::Call(name, i + 2..end));
            i = end;
        } else {
            parts.push(Part::Name);
            i += 2;
        }
    }
    let mut parts = parts.into_iter().peekable();
    let mut collection = false;
    if matches!(parts.peek(), Some(Part::Call("getSiblingDB", _))) {
        parts.next();
    }
    if matches!(parts.peek(), Some(Part::Call("getCollection", _))) {
        parts.next();
        collection = true;
    }
    while matches!(parts.peek(), Some(Part::Name)) {
        parts.next();
        collection = true;
    }
    let Some(Part::Call(mut name, mut args)) = parts.next() else {
        return Shape::Unknown;
    };
    if collection && name == "explain" {
        // `db.orders.explain().find(…)`.
        let Some(Part::Call(n, a)) = parts.next() else {
            return Shape::Unknown;
        };
        (name, args) = (n, a);
    }
    if !collection && matches!(name, "runCommand" | "adminCommand") {
        // One document, and nothing after it.
        let open = args.start + 1;
        return if parts.next().is_none() && code.closing(open) == Some(args.end - 1) {
            Shape::Command(open)
        } else {
            Shape::Unknown
        };
    }
    // What may follow a cursor; what follows a method that writes doesn't
    // matter (it is refused for itself).
    let follows = if name == "aggregate" {
        AGGREGATE_CURSOR_METHODS
    } else {
        CURSOR_METHODS
    };
    if !WRITE_METHODS.contains(&name)
        && parts.any(|p| !matches!(p, Part::Call(m, _) if follows.contains(&m)))
    {
        return Shape::Unknown;
    }
    Shape::Method {
        name,
        args,
        collection,
    }
}

/// Whether the statement `src` only reads (`None`: it is empty).
fn effect(src: &str) -> Option<Effect> {
    let code = Code::new(src);
    let unknown = || Effect::Writes("this statement".into());
    Some(match shape(&code) {
        Shape::Empty => return None,
        Shape::Helper => Effect::Reads,
        Shape::Unknown => unknown(),
        Shape::Command(open) => document_effect(&code, open, 0),
        Shape::Method { name, .. } if WRITE_METHODS.contains(&name) => {
            Effect::Writes(format!("`{name}`"))
        }
        Shape::Method {
            name,
            args,
            collection,
        } => {
            // A database's `aggregate` (`db.aggregate([{$currentOp: {}}])`)
            // reads too; its other methods aren't known.
            let known = if collection {
                READ_METHODS.contains(&name)
            } else {
                name == "aggregate"
            };
            if !known {
                unknown()
            } else if name == "aggregate" && code.writing_stage(args) {
                Effect::Writes("`aggregate` with a stage that writes ($out or $merge)".into())
            } else {
                Effect::Reads
            }
        }
    })
}

/// Why the MongoDB statement `src` may not run on a read-only connection,
/// or `None` if it only reads (or is empty).
pub(crate) fn read_only_violation(src: &str) -> Option<String> {
    match effect(src)? {
        Effect::Reads => None,
        Effect::Writes(what) => Some(format!(
            "read-only connection: {what} isn't among the statements known to only read"
        )),
    }
}

/// Why the MongoDB statement `src` destroys data, or `None`: a method
/// that deletes or drops, a command that does (`delete`, `drop`,
/// `dropDatabase`, `dropIndexes`), or an `aggregate` whose `$out` or
/// `$merge` replaces or changes a collection.
pub(crate) fn destructive(src: &str) -> Option<String> {
    let code = Code::new(src);
    match shape(&code) {
        Shape::Method { name, .. } if DESTRUCTIVE_METHODS.contains(&name) => {
            return Some(name.to_owned());
        }
        Shape::Command(open) => {
            // The command's name, past a `$db` (as the guard reads it).
            let mut i = open + 1;
            while code.key(i).as_deref() == Some("$db") && code.is(i + 3, ",") {
                i += 4;
            }
            if let Some(key) = code.key(i).filter(|k| command_destroys(k)) {
                return Some(key);
            }
        }
        _ => {}
    }
    match effect(src) {
        Some(Effect::Writes(w)) if w.contains("$out") => Some("aggregate … $out or $merge".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(src: &str) -> Vec<&str> {
        split(src).iter().map(|s| s.text(src)).collect()
    }

    #[test]
    fn splits_on_semicolons_and_lines() {
        assert_eq!(
            texts("db.a.find(); db.b.find()\nshow dbs\n\nuse shop;"),
            ["db.a.find()", "db.b.find()", "show dbs", "use shop"]
        );
        // A document over several lines, with `;` and line breaks inside.
        let src = "{find: 'a;b',\n filter: {x: 1}}\n{ping: 1}";
        assert_eq!(texts(src), ["{find: 'a;b',\n filter: {x: 1}}", "{ping: 1}"]);
        // A chained call on the next line, after a comment and a blank line.
        let src = "db.orders.find({})\n  // newest first\n\n  .sort({at: -1})\ndb.x.find()";
        assert_eq!(
            texts(src),
            [
                "db.orders.find({})\n  // newest first\n\n  .sort({at: -1})",
                "db.x.find()"
            ]
        );
        // A line ending with `.`.
        assert_eq!(texts("db.orders.\nfind()"), ["db.orders.\nfind()"]);
        // An open bracket keeps the statement going.
        assert_eq!(
            texts("db.a.aggregate([\n {$match: {}},\n])\ndb.b.find()"),
            ["db.a.aggregate([\n {$match: {}},\n])", "db.b.find()"]
        );
    }

    #[test]
    fn strings_comments_and_regexes_hide_separators() {
        // A quote in a `//` comment doesn't open a string.
        assert_eq!(
            texts("db.a.find() // it's\ndb.b.find()"),
            ["db.a.find()", "db.b.find()"]
        );
        assert_eq!(
            texts("db.a.find({n: /;\\/[/]x/i}); db.b.find({s: \"a\\\"; b\"})"),
            [
                "db.a.find({n: /;\\/[/]x/i})",
                "db.b.find({s: \"a\\\"; b\"})"
            ]
        );
        assert_eq!(
            texts("db.a.find(/* ; \n */ {})\n"),
            ["db.a.find(/* ; \n */ {})"]
        );
        // A string doesn't go past its line: an unclosed quote stays there.
        assert_eq!(
            texts("db.a.find({s: 'x})\ndb.b.find()"),
            ["db.a.find({s: 'x})\ndb.b.find()"],
            "the bracket it hid stays open"
        );
        assert_eq!(
            texts("db.a.find()\n'x\ndb.b.find()"),
            ["db.a.find()", "'x", "db.b.find()"]
        );
        // Only comments: nothing.
        assert!(split("// x\n/* y */\n  ").is_empty());
    }

    #[test]
    fn statement_ends_put_the_cursor_in_its_line() {
        let src = "db.a.find()\ndb.b.find()";
        let s = split(src);
        assert_eq!(s[0].end, 11);
        assert_eq!(s[1].end, src.len());
        let at = |c| crate::dialect::statement_at(src, crate::Dialect::MongoDb, c);
        assert_eq!(
            at(11).map(|s| s.text(src).to_owned()).as_deref(),
            Some("db.a.find()")
        );
        assert_eq!(
            at(12).map(|s| s.text(src).to_owned()).as_deref(),
            Some("db.b.find()")
        );
    }

    fn reads(src: &str) -> bool {
        read_only_violation(src).is_none()
    }

    #[test]
    fn tells_reads_from_writes() {
        for src in [
            "db.orders.find({status: 'open'}).sort({at: -1}).limit(5)",
            "db.orders.find().toArray()",
            "db.orders.find({}, {a: 1}).pretty()",
            "db.orders.find({}).count()",
            "db.orders.find().batchSize(10).comment('x').allowDiskUse().readConcern('local')",
            "db.orders.aggregate([]).batchSize(10).maxTimeMS(5).toArray()",
            "db.orders.findOne({_id: 1})",
            "db.orders.aggregate([{$match: {}}, {$group: {_id: '$s'}}])",
            "db.orders.countDocuments({})",
            "db.orders.estimatedDocumentCount()",
            "db.orders.distinct('status')",
            "db.orders.getIndexes()",
            "db.orders.stats()",
            "db.system.profile.find()",
            "db.getCollection('my orders').find()",
            "db.getSiblingDB('other').orders.find()",
            "db.getSiblingDB('other').getCollection('o').find().explain('executionStats')",
            "db.orders.explain().find()",
            "db.runCommand({find: 'orders'})",
            "db.adminCommand({listDatabases: 1})",
            "db.runCommand({$db: 'x', count: 'orders'})",
            "db.aggregate([{$currentOp: {}}])",
            "{find: 'orders', filter: {a: /x/}}",
            "{'dbStats': 1};",
            "{explain: {find: 'orders'}, verbosity: 'executionStats'}",
            "{aggregate: 'o', pipeline: [{$match: {$out: 1}}], cursor: {}}",
            "show dbs",
            "show collections",
            "use shop",
            "{hello: 1}",
            "{ping: 1}",
            "// nothing but a comment",
            "",
        ] {
            // The last aggregate above has `$out` as a key: refused, see
            // below; everything else reads.
            if src.contains("$match: {$out") {
                assert!(!reads(src), "{src}");
            } else {
                assert!(reads(src), "{src}: {:?}", read_only_violation(src));
            }
        }
        for src in [
            "db.orders.insertOne({a: 1})",
            "db.orders.deleteMany({})",
            "db.orders.drop()",
            "db.dropDatabase()",
            "db.orders.aggregate([{$out: 'b'}])",
            "db.orders.aggregate([{$merge: {into: 'b'}}])",
            "db.orders.find().forEach(printjson)",
            "db.orders.find().map(d => d)",
            "db.orders.aggregate([]).count()",
            "db.orders.aggregate([]).sort({a: 1})",
            "db.orders.updateOne({}, {$set: {a: 1}})",
            "db.runCommand({insert: 'orders', documents: [{}]})",
            "db.adminCommand({shutdown: 1})",
            "db.runCommand({find: 'a'}).x()",
            "{insert: 'orders', documents: [{}]}",
            "{aggregate: 'o', pipeline: [{'$merge': 'x'}], cursor: {}}",
            "{explain: {delete: 'o', deletes: []}}",
            "{noSuchCommand: 1}",
            "{\"fi\\u006ed\": 'o'}",
            "{find: 'a'} {insert: 'b'}",
            "{$db: 'x', drop: 'o'}",
            "var x = 1",
            "for (;;) {}",
            "db",
            "db.orders",
            "db.orders.find",
            "db.orders.nothing()",
            "show dbs; db.orders.drop()",
            "print('x')",
        ] {
            assert!(!reads(src), "{src} reads?");
        }
        let why = read_only_violation("db.orders.insertOne({})").expect("refused");
        assert!(why.contains("`insertOne`"), "{why}");
        let why = read_only_violation("{insert: 'o', documents: []}").expect("refused");
        assert!(why.contains("`insert`"), "{why}");
    }

    #[test]
    fn destructive_statements() {
        assert_eq!(destructive("db.orders.drop()").as_deref(), Some("drop"));
        assert_eq!(
            destructive("db.o.deleteMany({})").as_deref(),
            Some("deleteMany")
        );
        assert_eq!(
            destructive("db.runCommand({drop: 'o'})").as_deref(),
            Some("drop")
        );
        assert_eq!(
            destructive("{dropDatabase: 1}").as_deref(),
            Some("dropDatabase")
        );
        assert!(destructive("db.o.aggregate([{$out: 'x'}])").is_some());
        assert!(destructive("db.o.find({drop: 1})").is_none());
        assert!(destructive("{insert: 'o', documents: [{drop: 1}]}").is_none());
        assert!(destructive("db.o.insertOne({})").is_none());
        assert!(destructive("{find: 'drop'}").is_none());
    }

    #[test]
    fn colours() {
        let src = "db.o.find({a: 'x', r: /y/}) // c";
        let kinds: Vec<(TokenKind, &str)> = tokenize(src)
            .iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| (t.kind, &src[t.range.clone()]))
            .collect();
        assert!(kinds.contains(&(TokenKind::Keyword, "db")));
        assert!(kinds.contains(&(TokenKind::Function, "find")));
        assert!(kinds.contains(&(TokenKind::String, "'x'")));
        assert!(kinds.contains(&(TokenKind::String, "/y/")));
        assert!(kinds.contains(&(TokenKind::Comment, "// c")));
    }

    /// A small pseudo-random generator (xorshift), the same on every run.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n as u64).unwrap_or(0)
        }
    }

    /// Arbitrary text never makes the splitter, the colours or the guards
    /// panic, and the pieces cover the text in order.
    #[test]
    fn arbitrary_text_never_panics() {
        const PIECES: &[&str] = &[
            "{",
            "}",
            "[",
            "]",
            "(",
            ")",
            ":",
            ",",
            ";",
            ".",
            "'",
            "\"",
            "`",
            "\\",
            "/",
            "*",
            "//",
            "/*",
            "*/",
            "\n",
            " ",
            "db",
            "find",
            "aggregate",
            "$out",
            "explain",
            "runCommand",
            "show",
            "use",
            "1",
            ".5",
            "0x",
            "e",
            "-",
            "é",
            "😀",
            "\r",
            "\0",
            "[a-",
            "/i",
        ];
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for _ in 0..20_000 {
            let n = rng.below(24);
            let mut s = String::new();
            for _ in 0..n {
                if rng.below(8) == 0 {
                    let c = char::from_u32(u32::try_from(rng.next() % 0x11_0000).unwrap_or(0))
                        .unwrap_or('x');
                    s.push(c);
                } else {
                    s.push_str(PIECES[rng.below(PIECES.len())]);
                }
            }
            let mut at = 0;
            for st in split(&s) {
                assert!(
                    st.range.start >= at && st.range.end <= st.end && st.end <= s.len(),
                    "{s:?}"
                );
                let _ = st.text(&s);
                at = st.end;
            }
            let tokens = tokenize(&s);
            assert_eq!(tokens.iter().map(|t| t.range.len()).sum::<usize>(), s.len());
            let _ = read_only_violation(&s);
            let _ = destructive(&s);
        }
    }
}
