//! Values as the MongoDB shell writes them, read into BSON.
//!
//! JSON with the shell's freedoms: unquoted keys, single-quoted strings,
//! trailing commas, `//` and `/* */` comments; the shell's constructors
//! (`ObjectId("…")`, `ISODate("…")`, `new Date(…)`, `NumberLong(…)`,
//! `NumberInt(…)`, `NumberDecimal("…")`, `UUID("…")`, `BinData(4, "…")`,
//! `Timestamp(t, i)`, `MinKey`, `MaxKey`); regular expressions between
//! slashes (`/^ab/i`); and Extended JSON (`{"$oid": "…"}`,
//! `{"$date": "…"}`, `{"$numberLong": "…"}`, …).
//!
//! No JavaScript: a name that isn't one of these is an error that says so.
//! Every error names the line and column where it was found. The parser
//! never panics, whatever the input: nesting is bounded, and text is only
//! cut at character boundaries.
//!
//! [`Parser`] reads one value at a time from a larger text, so that the
//! shell's method syntax (`db.orders.find({…}).sort({…})`) can be read on
//! top of it.

use std::fmt;

use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{self, Binary, Bson, DateTime, Decimal128, Document, Regex, Timestamp};

/// How deep documents and arrays may nest (the server's own limit on a
/// document is 100 levels; a little more here is harmless).
const MAX_DEPTH: usize = 128;

/// An error in a value, with where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// What is wrong, in words.
    pub message: String,
    /// Byte offset in the text.
    pub offset: usize,
    /// Line, from 1.
    pub line: usize,
    /// Column in characters, from 1.
    pub column: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ParseError {}

/// Line and column (both from 1, the column in characters) of byte
/// `offset` in `src`.
pub fn line_column(src: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut column = 1;
    for (i, c) in src.char_indices() {
        if i >= offset {
            break;
        }
        if c == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

/// Reads `src` as one document (`{…}`), with nothing after it but spaces,
/// comments and a `;`.
pub fn parse_document(src: &str) -> Result<Document, ParseError> {
    let mut p = Parser::new(src);
    p.skip_space()?;
    if p.peek() != Some('{') {
        return Err(p.error_here(if p.at_end() {
            "expected a document ({…}), found nothing"
        } else {
            "expected a document ({…})"
        }));
    }
    let start = p.pos();
    let Bson::Document(doc) = p.value()? else {
        // `{` always starts a document, but Extended JSON may turn it into
        // another value (`{"$oid": …}`).
        return Err(p.error_at(start, "expected a document, found a single value"));
    };
    p.finish()?;
    Ok(doc)
}

/// Reads `src` as one value, with nothing after it but spaces, comments
/// and a `;`.
pub fn parse_value(src: &str) -> Result<Bson, ParseError> {
    let mut p = Parser::new(src);
    let v = p.value()?;
    p.finish()?;
    Ok(v)
}

/// Reads values from a text, one at a time.
#[derive(Debug, Clone)]
pub struct Parser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    /// A parser at the start of `src`.
    pub fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
        }
    }

    /// The byte offset reached.
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// The whole text.
    pub fn source(&self) -> &'a str {
        self.src
    }

    /// Moves to byte offset `pos`, if it is in the text and on a
    /// character's boundary (else stays).
    pub fn seek(&mut self, pos: usize) {
        if self.src.is_char_boundary(pos) {
            self.pos = pos;
        }
    }

    /// Whether everything was read.
    pub fn at_end(&self) -> bool {
        self.pos >= self.src.len()
    }

    /// The next character, if any.
    pub fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn rest(&self) -> &'a str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    /// Takes `c` if it comes next (after nothing else).
    pub fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    /// An error at byte `offset`.
    pub fn error_at(&self, offset: usize, message: impl Into<String>) -> ParseError {
        let (line, column) = line_column(self.src, offset);
        ParseError {
            message: message.into(),
            offset,
            line,
            column,
        }
    }

    /// An error where the parser is.
    pub fn error_here(&self, message: impl Into<String>) -> ParseError {
        self.error_at(self.pos, message)
    }

    /// Skips spaces and comments. An unclosed `/*` is an error.
    pub fn skip_space(&mut self) -> Result<(), ParseError> {
        loop {
            let rest = self.rest();
            if let Some(c) = rest.chars().next()
                && c.is_whitespace()
            {
                self.pos += c.len_utf8();
            } else if rest.starts_with("//") {
                self.pos += rest.find('\n').unwrap_or(rest.len());
            } else if let Some(body) = rest.strip_prefix("/*") {
                match body.find("*/") {
                    Some(end) => self.pos += end + 4,
                    None => return Err(self.error_here("comment (/*) not closed")),
                }
            } else {
                return Ok(());
            }
        }
    }

    /// After a value: spaces, comments and an optional `;`, then the end.
    pub fn finish(&mut self) -> Result<(), ParseError> {
        self.skip_space()?;
        if self.eat(';') {
            self.skip_space()?;
        }
        if self.at_end() {
            Ok(())
        } else {
            Err(self.error_here("unexpected text after the value"))
        }
    }

    /// Reads one value (spaces and comments before it are skipped).
    pub fn value(&mut self) -> Result<Bson, ParseError> {
        self.skip_space()?;
        let start = self.pos;
        let Some(c) = self.peek() else {
            return Err(self.error_here("expected a value, found the end"));
        };
        match c {
            '{' => self.nested(start, Self::document),
            '[' => self.nested(start, Self::array),
            '"' | '\'' => Ok(Bson::String(self.string()?)),
            '/' => self.regex(),
            '-' | '+' | '.' | '0'..='9' => self.number(),
            c if is_ident_start(c) => self.word(),
            _ => Err(self.error_here(format!("expected a value, found `{c}`"))),
        }
    }

    fn nested(
        &mut self,
        start: usize,
        read: fn(&mut Self) -> Result<Bson, ParseError>,
    ) -> Result<Bson, ParseError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error_at(start, format!("nested more than {MAX_DEPTH} levels deep")));
        }
        self.depth += 1;
        let v = read(self);
        self.depth -= 1;
        v
    }

    fn document(&mut self) -> Result<Bson, ParseError> {
        let start = self.pos;
        self.bump(); // `{`
        let mut doc = Document::new();
        loop {
            self.skip_space()?;
            if self.eat('}') {
                break;
            }
            let key = self.key()?;
            self.skip_space()?;
            if !self.eat(':') {
                return Err(self.error_here(format!("expected `:` after the key `{key}`")));
            }
            let v = self.value()?;
            doc.insert(key, v);
            self.skip_space()?;
            if self.eat(',') {
                continue;
            }
            if self.eat('}') {
                break;
            }
            return Err(if self.at_end() {
                self.error_at(start, "document not closed: expected `}`")
            } else {
                self.error_here("expected `,` or `}`")
            });
        }
        extended_json(doc).map_err(|m| self.error_at(start, m))
    }

    fn key(&mut self) -> Result<String, ParseError> {
        match self.peek() {
            Some('"' | '\'') => self.string(),
            Some(c) if is_ident_start(c) => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if is_ident_part(c) || c == '.' {
                        self.bump();
                    } else {
                        break;
                    }
                }
                Ok(self.src[start..self.pos].to_owned())
            }
            Some(c) if c.is_ascii_digit() => {
                let start = self.pos;
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.bump();
                }
                Ok(self.src[start..self.pos].to_owned())
            }
            None => Err(self.error_here("expected a key or `}`, found the end")),
            Some(c) => Err(self.error_here(format!("expected a key or `}}`, found `{c}`"))),
        }
    }

    fn array(&mut self) -> Result<Bson, ParseError> {
        let start = self.pos;
        self.bump(); // `[`
        let mut items = Vec::new();
        loop {
            self.skip_space()?;
            if self.eat(']') {
                break;
            }
            items.push(self.value()?);
            self.skip_space()?;
            if self.eat(',') {
                continue;
            }
            if self.eat(']') {
                break;
            }
            return Err(if self.at_end() {
                self.error_at(start, "array not closed: expected `]`")
            } else {
                self.error_here("expected `,` or `]`")
            });
        }
        Ok(Bson::Array(items))
    }

    /// A string between `"` or `'`, with JavaScript's escapes.
    pub fn string(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        let Some(quote) = self.bump() else {
            return Err(self.error_here("expected a string"));
        };
        let mut out = String::new();
        loop {
            let Some(c) = self.bump() else {
                return Err(self.error_at(start, "string not closed"));
            };
            match c {
                c if c == quote => return Ok(out),
                // As in JavaScript, and as the editor splits statements.
                '\n' => {
                    return Err(self.error_at(
                        start,
                        "string not closed on its line (a line break in a string is written \\n)",
                    ));
                }
                '\\' => {
                    let at = self.pos - 1;
                    let Some(e) = self.bump() else {
                        return Err(self.error_at(start, "string not closed"));
                    };
                    match e {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'v' => out.push('\u{b}'),
                        '0' => out.push('\0'),
                        'x' => {
                            let n = self.hex_digits(2, at)?;
                            out.push(char::from_u32(n).unwrap_or('\u{fffd}'));
                        }
                        'u' => out.push(self.unicode_escape(at)?),
                        // A line continuation.
                        '\n' => {}
                        '\r' => {
                            self.eat('\n');
                        }
                        other => out.push(other),
                    }
                }
                c => out.push(c),
            }
        }
    }

    fn hex_digits(&mut self, n: usize, at: usize) -> Result<u32, ParseError> {
        let mut v = 0u32;
        for _ in 0..n {
            match self.peek().and_then(|c| c.to_digit(16)) {
                Some(d) => {
                    v = v * 16 + d;
                    self.bump();
                }
                None => return Err(self.error_at(at, "bad escape: expected hexadecimal digits")),
            }
        }
        Ok(v)
    }

    /// `\uXXXX` (a surrogate pair is two of them) or `\u{X…}`.
    fn unicode_escape(&mut self, at: usize) -> Result<char, ParseError> {
        if self.eat('{') {
            let mut v = 0u32;
            let mut digits = 0;
            while let Some(d) = self.peek().and_then(|c| c.to_digit(16)) {
                v = v.saturating_mul(16).saturating_add(d);
                digits += 1;
                self.bump();
            }
            if digits == 0 || !self.eat('}') {
                return Err(self.error_at(at, "bad escape: expected \\u{…}"));
            }
            return char::from_u32(v)
                .ok_or_else(|| self.error_at(at, "bad escape: not a character"));
        }
        let first = self.hex_digits(4, at)?;
        if (0xD800..0xDC00).contains(&first) && self.rest().starts_with("\\u") {
            let save = self.pos;
            self.pos += 2;
            let second = self.hex_digits(4, at)?;
            if (0xDC00..0xE000).contains(&second) {
                let c = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                return Ok(char::from_u32(c).unwrap_or('\u{fffd}'));
            }
            self.pos = save;
        }
        Ok(char::from_u32(first).unwrap_or('\u{fffd}'))
    }

    /// `/pattern/flags`.
    fn regex(&mut self) -> Result<Bson, ParseError> {
        let start = self.pos;
        self.bump(); // `/`
        let body = self.pos;
        let mut in_class = false;
        loop {
            match self.bump() {
                None | Some('\n') => {
                    return Err(self.error_at(start, "regular expression not closed: expected `/`"));
                }
                Some('\\') => {
                    if self.bump().is_none() {
                        return Err(self.error_at(start, "regular expression not closed"));
                    }
                }
                Some('[') => in_class = true,
                Some(']') => in_class = false,
                Some('/') if !in_class => break,
                Some(_) => {}
            }
        }
        let pattern = &self.src[body..self.pos - 1];
        let flags_at = self.pos;
        let mut flags: Vec<char> = Vec::new();
        while let Some(c) = self.peek() {
            if !c.is_ascii_alphabetic() {
                break;
            }
            self.bump();
            if !"imsxlu".contains(c) {
                return Err(self.error_at(
                    flags_at,
                    format!(
                        "regular expression flag `{c}` isn't one MongoDB knows (i, m, s, x, l, u)"
                    ),
                ));
            }
            if !flags.contains(&c) {
                flags.push(c);
            }
        }
        flags.sort_unstable();
        let options: String = flags.into_iter().collect();
        make_regex(pattern, &options).map_err(|m| self.error_at(start, m))
    }

    fn number(&mut self) -> Result<Bson, ParseError> {
        let start = self.pos;
        let negative = self.eat('-');
        if !negative {
            self.eat('+');
        }
        // `-Infinity`, `+Infinity`.
        if self.peek().is_some_and(is_ident_start) {
            let word_at = self.pos;
            let word = self.ident();
            return match word {
                "Infinity" => Ok(Bson::Double(if negative {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                })),
                _ => Err(self.error_at(word_at, "expected a number")),
            };
        }
        if self.rest().starts_with("0x") || self.rest().starts_with("0X") {
            self.pos += 2;
            let digits = self.pos;
            while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.bump();
            }
            let text = &self.src[digits..self.pos];
            let v = i64::from_str_radix(text, 16)
                .map_err(|_| self.error_at(start, "bad hexadecimal number"))?;
            return Ok(int(if negative { -v } else { v }));
        }
        let digits = self.pos;
        let mut float = false;
        while let Some(c) = self.peek() {
            match c {
                '0'..='9' => {}
                '.' | 'e' | 'E' => float = true,
                '+' | '-' if matches!(self.src[..self.pos].chars().last(), Some('e' | 'E')) => {}
                _ => break,
            }
            self.bump();
        }
        let text = &self.src[digits..self.pos];
        if text.is_empty() || text == "." {
            return Err(self.error_at(start, "expected a number"));
        }
        if !float && let Ok(v) = text.parse::<i64>() {
            return Ok(int(if negative { -v } else { v }));
        }
        let v: f64 = text.parse().map_err(|_| {
            self.error_at(
                start,
                format!("bad number `{}`", &self.src[start..self.pos]),
            )
        })?;
        Ok(Bson::Double(if negative { -v } else { v }))
    }

    /// The letters, digits, `_` and `$` that come next (none: empty).
    pub fn ident(&mut self) -> &'a str {
        let start = self.pos;
        while self.peek().is_some_and(is_ident_part) {
            self.bump();
        }
        &self.src[start..self.pos]
    }

    /// A name in value position: `true`, `null`, a constructor.
    fn word(&mut self) -> Result<Bson, ParseError> {
        let start = self.pos;
        let mut word = self.ident();
        let mut with_new = false;
        if word == "new" {
            self.skip_space()?;
            if !self.peek().is_some_and(is_ident_start) {
                return Err(self.error_here("expected a constructor after `new`"));
            }
            with_new = true;
            word = self.ident();
        }
        let simple = match word {
            "true" => Some(Bson::Boolean(true)),
            "false" => Some(Bson::Boolean(false)),
            "null" | "undefined" => Some(Bson::Null),
            "Infinity" => Some(Bson::Double(f64::INFINITY)),
            "NaN" => Some(Bson::Double(f64::NAN)),
            _ => None,
        };
        if let Some(v) = simple {
            if with_new {
                return Err(self.error_at(start, format!("`new {word}` isn't a value")));
            }
            return Ok(v);
        }
        if !is_constructor(word) {
            return Err(self.error_at(
                start,
                format!(
                    "unknown name `{word}`: only values are read here (strings, numbers, \
                     documents, arrays, ObjectId(…), ISODate(…), …), not JavaScript, which \
                     mongosh runs"
                ),
            ));
        }
        // `MinKey` and `MaxKey` are values without parentheses too.
        let save = self.pos;
        self.skip_space()?;
        if !self.eat('(') {
            self.pos = save;
            return match word {
                "MinKey" => Ok(Bson::MinKey),
                "MaxKey" => Ok(Bson::MaxKey),
                _ => Err(self.error_here(format!("expected `(` after `{word}`"))),
            };
        }
        let args = self.arguments()?;
        construct(word, &args).map_err(|m| self.error_at(start, format!("{word}(…): {m}")))
    }

    /// Values between parentheses, separated by commas; the `(` is read.
    pub fn arguments(&mut self) -> Result<Vec<Bson>, ParseError> {
        let start = self.pos;
        let mut args = Vec::new();
        loop {
            self.skip_space()?;
            if self.eat(')') {
                return Ok(args);
            }
            args.push(self.nested(start, Self::value)?);
            self.skip_space()?;
            if self.eat(',') {
                continue;
            }
            if self.eat(')') {
                return Ok(args);
            }
            return Err(if self.at_end() {
                self.error_at(start, "expected `)`")
            } else {
                self.error_here("expected `,` or `)`")
            });
        }
    }
}

pub(crate) fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

const CONSTRUCTORS: &[&str] = &[
    "ObjectId",
    "ISODate",
    "Date",
    "NumberLong",
    "NumberInt",
    "NumberDecimal",
    "Decimal128",
    "UUID",
    "BinData",
    "Timestamp",
    "MinKey",
    "MaxKey",
    "RegExp",
];

fn is_constructor(word: &str) -> bool {
    CONSTRUCTORS.contains(&word)
}

/// An integer as the shell sends it: 32 bits when it fits.
fn int(v: i64) -> Bson {
    match i32::try_from(v) {
        Ok(v) => Bson::Int32(v),
        Err(_) => Bson::Int64(v),
    }
}

fn make_regex(pattern: &str, options: &str) -> Result<Bson, String> {
    let mut sorted: Vec<char> = options.chars().collect();
    sorted.sort_unstable();
    sorted.dedup();
    let options: String = sorted.into_iter().collect();
    let pattern = bson::raw::CString::try_from(pattern)
        .map_err(|_| "a regular expression can't contain a NUL character".to_owned())?;
    let options = bson::raw::CString::try_from(options.as_str())
        .map_err(|_| "regular expression options can't contain a NUL character".to_owned())?;
    Ok(Bson::RegularExpression(Regex { pattern, options }))
}

/// A string argument, or a number written as one (`NumberLong("12")`).
fn text_arg(args: &[Bson], i: usize) -> Option<String> {
    match args.get(i)? {
        Bson::String(s) => Some(s.clone()),
        Bson::Int32(v) => Some(v.to_string()),
        Bson::Int64(v) => Some(v.to_string()),
        Bson::Double(v) => Some(v.to_string()),
        _ => None,
    }
}

pub(crate) fn integer_arg(args: &[Bson], i: usize) -> Option<i64> {
    match args.get(i)? {
        Bson::Int32(v) => Some(i64::from(*v)),
        Bson::Int64(v) => Some(*v),
        Bson::Double(v) if v.fract() == 0.0 && v.abs() < 9.007_199_254_740_992e15 => {
            #[allow(clippy::cast_possible_truncation)] // checked just above
            Some(*v as i64)
        }
        Bson::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn arity(args: &[Bson], allowed: &[usize]) -> Result<(), String> {
    if allowed.contains(&args.len()) {
        Ok(())
    } else {
        let want: Vec<String> = allowed.iter().map(ToString::to_string).collect();
        Err(format!(
            "takes {} argument(s), not {}",
            want.join(" or "),
            args.len()
        ))
    }
}

/// The value a constructor makes from its arguments.
fn construct(name: &str, args: &[Bson]) -> Result<Bson, String> {
    match name {
        "ObjectId" => {
            arity(args, &[0, 1])?;
            if args.is_empty() {
                return Ok(Bson::ObjectId(bson::oid::ObjectId::new()));
            }
            let hex = text_arg(args, 0).ok_or("expects 24 hexadecimal digits in a string")?;
            object_id(&hex)
        }
        "ISODate" | "Date" => {
            arity(args, &[0, 1])?;
            match args.first() {
                None => Ok(Bson::DateTime(DateTime::now())),
                Some(Bson::String(s)) => Ok(Bson::DateTime(parse_date(s)?)),
                Some(_) => match integer_arg(args, 0) {
                    Some(ms) => Ok(Bson::DateTime(DateTime::from_millis(ms))),
                    None => Err("expects a date string or milliseconds since 1970".into()),
                },
            }
        }
        "NumberLong" => {
            arity(args, &[0, 1])?;
            if args.is_empty() {
                return Ok(Bson::Int64(0));
            }
            integer_arg(args, 0)
                .map(Bson::Int64)
                .ok_or_else(|| "expects a whole number of 64 bits".into())
        }
        "NumberInt" => {
            arity(args, &[0, 1])?;
            if args.is_empty() {
                return Ok(Bson::Int32(0));
            }
            integer_arg(args, 0)
                .and_then(|v| i32::try_from(v).ok())
                .map(Bson::Int32)
                .ok_or_else(|| "expects a whole number of 32 bits".into())
        }
        "NumberDecimal" | "Decimal128" => {
            arity(args, &[0, 1])?;
            let text = if args.is_empty() {
                "0".to_owned()
            } else {
                text_arg(args, 0).ok_or("expects a number in a string")?
            };
            decimal(&text)
        }
        "UUID" => {
            arity(args, &[0, 1])?;
            let Some(Bson::String(s)) = args.first() else {
                return Err("expects 32 hexadecimal digits in a string".into());
            };
            uuid(s)
        }
        "BinData" => {
            arity(args, &[2])?;
            let subtype = integer_arg(args, 0)
                .and_then(|v| u8::try_from(v).ok())
                .ok_or("expects a subtype from 0 to 255 first")?;
            let Some(Bson::String(b64)) = args.get(1) else {
                return Err("expects base64 text second".into());
            };
            binary(b64, subtype)
        }
        "Timestamp" => {
            if let [Bson::Document(d)] = args {
                return timestamp_doc(d);
            }
            arity(args, &[0, 2])?;
            if args.is_empty() {
                return Ok(Bson::Timestamp(Timestamp {
                    time: 0,
                    increment: 0,
                }));
            }
            let t = integer_arg(args, 0).and_then(|v| u32::try_from(v).ok());
            let i = integer_arg(args, 1).and_then(|v| u32::try_from(v).ok());
            match (t, i) {
                (Some(time), Some(increment)) => Ok(Bson::Timestamp(Timestamp { time, increment })),
                _ => Err("expects seconds and an increment, each from 0 to 4294967295".into()),
            }
        }
        "MinKey" => arity(args, &[0]).map(|()| Bson::MinKey),
        "MaxKey" => arity(args, &[0]).map(|()| Bson::MaxKey),
        "RegExp" => {
            arity(args, &[1, 2])?;
            let Some(Bson::String(pattern)) = args.first() else {
                return Err("expects the pattern in a string".into());
            };
            let options = match args.get(1) {
                None => String::new(),
                Some(Bson::String(o)) => o.clone(),
                Some(_) => return Err("expects the flags in a string".into()),
            };
            if let Some(bad) = options.chars().find(|c| !"imsxlu".contains(*c)) {
                return Err(format!(
                    "flag `{bad}` isn't one MongoDB knows (i, m, s, x, l, u)"
                ));
            }
            make_regex(pattern, &options)
        }
        _ => Err("unknown constructor".into()),
    }
}

fn object_id(hex: &str) -> Result<Bson, String> {
    bson::oid::ObjectId::parse_str(hex)
        .map(Bson::ObjectId)
        .map_err(|_| format!("`{hex}` isn't 24 hexadecimal digits"))
}

fn decimal(text: &str) -> Result<Bson, String> {
    text.trim()
        .parse::<Decimal128>()
        .map(Bson::Decimal128)
        .map_err(|_| format!("`{text}` isn't a decimal number"))
}

fn uuid(text: &str) -> Result<Bson, String> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    let bytes = hex_bytes(&hex)
        .filter(|b| b.len() == 16)
        .ok_or_else(|| format!("`{text}` isn't a UUID (32 hexadecimal digits)"))?;
    Ok(Bson::Binary(Binary {
        subtype: BinarySubtype::Uuid,
        bytes,
    }))
}

fn hex_bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.is_ascii() || !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

fn binary(b64: &str, subtype: u8) -> Result<Bson, String> {
    Binary::from_base64(b64, BinarySubtype::from(subtype))
        .map(Bson::Binary)
        .map_err(|_| "the data isn't base64".into())
}

fn timestamp_doc(d: &Document) -> Result<Bson, String> {
    let get = |k: &str| match d.get(k) {
        Some(Bson::Int32(v)) => u32::try_from(*v).ok(),
        Some(Bson::Int64(v)) => u32::try_from(*v).ok(),
        Some(Bson::Double(v)) if v.fract() == 0.0 && *v >= 0.0 && *v <= f64::from(u32::MAX) => {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked
            Some(*v as u32)
        }
        _ => None,
    };
    match (d.len(), get("t"), get("i")) {
        (2, Some(time), Some(increment)) => Ok(Bson::Timestamp(Timestamp { time, increment })),
        _ => Err("expects {t: seconds, i: increment}".into()),
    }
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// An ISO 8601 date as the shell's `ISODate` takes it: `2026-12-08`,
/// `2026-12-08T10:30`, `2026-12-08T10:30:00.123Z`, `…+01:00`; without a
/// zone, UTC.
pub fn parse_date(text: &str) -> Result<DateTime, String> {
    let bad = || format!("`{text}` isn't a date (2026-12-08, 2026-12-08T10:30:00Z, …)");
    let s = text.trim();
    let b = s.as_bytes();
    let num = |from: usize, len: usize| -> Option<i64> {
        let part = s.get(from..from + len)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let year = num(0, 4).ok_or_else(bad)?;
    let mut i = 4;
    let (mut month, mut day) = (1u32, 1u32);
    if b.get(i) == Some(&b'-') {
        month = num(i + 1, 2)
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(bad)?;
        i += 3;
        if b.get(i) == Some(&b'-') {
            day = num(i + 1, 2)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(bad)?;
            i += 3;
        }
    }
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return Err(bad());
    }
    let (mut hour, mut minute, mut second, mut millis) = (0i64, 0i64, 0i64, 0i64);
    if matches!(b.get(i), Some(b'T' | b't' | b' ')) {
        hour = num(i + 1, 2).ok_or_else(bad)?;
        i += 3;
        if b.get(i) == Some(&b':') {
            minute = num(i + 1, 2).ok_or_else(bad)?;
            i += 3;
            if b.get(i) == Some(&b':') {
                second = num(i + 1, 2).ok_or_else(bad)?;
                i += 3;
                if matches!(b.get(i), Some(b'.' | b',')) {
                    i += 1;
                    let from = i;
                    while b.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                    }
                    let frac = s.get(from..i).unwrap_or("");
                    if frac.is_empty() {
                        return Err(bad());
                    }
                    let ms: String = frac.chars().chain("00".chars()).take(3).collect();
                    millis = ms.parse().map_err(|_| bad())?;
                }
            }
        }
        if hour > 24 || minute > 59 || second > 60 {
            return Err(bad());
        }
    }
    let mut offset_minutes = 0i64;
    match b.get(i) {
        None => {}
        Some(b'Z' | b'z') if i + 1 == b.len() => {}
        Some(sign @ (b'+' | b'-')) => {
            let h = num(i + 1, 2).ok_or_else(bad)?;
            let mut j = i + 3;
            if b.get(j) == Some(&b':') {
                j += 1;
            }
            let m = num(j, 2).unwrap_or(0);
            if num(j, 2).is_some() {
                j += 2;
            }
            if j != b.len() || h > 23 || m > 59 {
                return Err(bad());
            }
            offset_minutes = (h * 60 + m) * if *sign == b'-' { -1 } else { 1 };
        }
        Some(_) => return Err(bad()),
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset_minutes * 60;
    Ok(DateTime::from_millis(secs * 1000 + millis))
}

/// Turns a document in Extended JSON form (`{"$oid": "…"}`) into the
/// value it stands for; other documents are returned as they are. A
/// document with an Extended JSON key and the wrong shape is an error.
fn extended_json(doc: Document) -> Result<Bson, String> {
    let keys: Vec<&str> = doc.keys().map(String::as_str).collect();
    let str_of = |k: &str| match doc.get(k) {
        Some(Bson::String(s)) => Some(s.as_str()),
        _ => None,
    };
    let v = match keys.as_slice() {
        ["$oid"] => object_id(str_of("$oid").ok_or("$oid expects a string")?)?,
        ["$date"] => match doc.get("$date") {
            Some(Bson::String(s)) => Bson::DateTime(parse_date(s)?),
            Some(Bson::Int32(ms)) => Bson::DateTime(DateTime::from_millis(i64::from(*ms))),
            Some(Bson::Int64(ms)) => Bson::DateTime(DateTime::from_millis(*ms)),
            Some(Bson::Document(d)) => match d.get("$numberLong") {
                Some(Bson::String(ms)) if d.len() == 1 => Bson::DateTime(DateTime::from_millis(
                    ms.parse()
                        .map_err(|_| "$numberLong expects a whole number")?,
                )),
                _ => return Err("$date expects a date string or {$numberLong: \"…\"}".into()),
            },
            _ => return Err("$date expects a date string or milliseconds".into()),
        },
        ["$numberLong"] => Bson::Int64(
            str_of("$numberLong")
                .and_then(|s| s.parse().ok())
                .ok_or("$numberLong expects a whole number in a string")?,
        ),
        ["$numberInt"] => Bson::Int32(
            str_of("$numberInt")
                .and_then(|s| s.parse().ok())
                .ok_or("$numberInt expects a whole number in a string")?,
        ),
        ["$numberDouble"] => Bson::Double(match str_of("$numberDouble") {
            Some("Infinity") => f64::INFINITY,
            Some("-Infinity") => f64::NEG_INFINITY,
            Some("NaN") => f64::NAN,
            Some(s) => s
                .parse()
                .map_err(|_| "$numberDouble expects a number in a string")?,
            None => return Err("$numberDouble expects a number in a string".into()),
        }),
        ["$numberDecimal"] => {
            decimal(str_of("$numberDecimal").ok_or("$numberDecimal expects a string")?)?
        }
        ["$uuid"] => uuid(str_of("$uuid").ok_or("$uuid expects a string")?)?,
        ["$binary"] => match doc.get("$binary") {
            Some(Bson::Document(d)) => {
                let b64 = d.get_str("base64").map_err(|_| "$binary expects base64")?;
                let sub = d
                    .get_str("subType")
                    .map_err(|_| "$binary expects subType")?;
                let sub = u8::from_str_radix(sub, 16).map_err(|_| "subType expects hexadecimal")?;
                if d.len() != 2 {
                    return Err("$binary expects {base64, subType}".into());
                }
                binary(b64, sub)?
            }
            _ => return Err("$binary expects {base64: \"…\", subType: \"…\"}".into()),
        },
        ["$binary", "$type"] | ["$type", "$binary"] => {
            // The legacy form; `$type` alone is a query operator.
            let (Some(b64), Some(sub)) = (str_of("$binary"), str_of("$type")) else {
                return Ok(Bson::Document(doc));
            };
            let sub = u8::from_str_radix(sub, 16).map_err(|_| "$type expects hexadecimal")?;
            binary(b64, sub)?
        }
        ["$timestamp"] => match doc.get("$timestamp") {
            Some(Bson::Document(d)) => timestamp_doc(d)?,
            _ => return Err("$timestamp expects {t: …, i: …}".into()),
        },
        ["$regularExpression"] => match doc.get("$regularExpression") {
            Some(Bson::Document(d)) => {
                let pattern = d.get_str("pattern").map_err(|_| "expects a pattern")?;
                let options = d.get_str("options").map_err(|_| "expects options")?;
                make_regex(pattern, options)?
            }
            _ => return Err("$regularExpression expects {pattern, options}".into()),
        },
        ["$minKey"] => Bson::MinKey,
        ["$maxKey"] => Bson::MaxKey,
        ["$undefined"] => Bson::Null,
        ["$symbol"] => Bson::Symbol(
            str_of("$symbol")
                .ok_or("$symbol expects a string")?
                .to_owned(),
        ),
        ["$code"] => {
            Bson::JavaScriptCode(str_of("$code").ok_or("$code expects a string")?.to_owned())
        }
        _ => return Ok(Bson::Document(doc)),
    };
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::doc;

    fn d(src: &str) -> Document {
        parse_document(src).unwrap_or_else(|e| panic!("{src}: {e}"))
    }

    fn v(src: &str) -> Bson {
        parse_value(src).unwrap_or_else(|e| panic!("{src}: {e}"))
    }

    fn err(src: &str) -> ParseError {
        match parse_value(src) {
            Ok(v) => panic!("{src}: parsed as {v:?}"),
            Err(e) => e,
        }
    }

    #[test]
    fn reads_strict_json() {
        assert_eq!(
            d(r#"{"find": "orders", "filter": {"a": 1, "b": [true, null, 2.5, "x"]}}"#),
            doc! {"find": "orders", "filter": {"a": 1, "b": [true, Bson::Null, 2.5, "x"]}}
        );
    }

    #[test]
    fn reads_the_shells_freedoms() {
        let src = "{\n  // the collection\n  find: 'orders', /* a filter */\n  filter: {status: 'open', total: {$gt: 100,},},\n  limit: 5,\n}";
        assert_eq!(
            d(src),
            doc! {"find": "orders", "filter": {"status": "open", "total": {"$gt": 100}}, "limit": 5}
        );
        assert_eq!(
            d("{ 'a.b': 1, c.d: 2, $and: [] }"),
            doc! {"a.b": 1, "c.d": 2, "$and": []}
        );
        assert_eq!(d("{a: 1};"), doc! {"a": 1});
    }

    #[test]
    fn reads_numbers() {
        assert_eq!(v("1"), Bson::Int32(1));
        assert_eq!(v("-1"), Bson::Int32(-1));
        assert_eq!(v("3000000000"), Bson::Int64(3_000_000_000));
        assert_eq!(v("1.5"), Bson::Double(1.5));
        assert_eq!(v("-1e3"), Bson::Double(-1000.0));
        assert_eq!(v("2E-2"), Bson::Double(0.02));
        assert_eq!(v(".5"), Bson::Double(0.5));
        assert_eq!(v("0x1F"), Bson::Int32(31));
        assert_eq!(v("-Infinity"), Bson::Double(f64::NEG_INFINITY));
        assert!(matches!(v("NaN"), Bson::Double(n) if n.is_nan()));
        assert!(matches!(v("99999999999999999999"), Bson::Double(_)));
    }

    #[test]
    fn reads_strings_and_escapes() {
        assert_eq!(v(r#""a\"b\né\u{1F600}""#), Bson::String("a\"b\né😀".into()));
        assert_eq!(v(r"'it\'s'"), Bson::String("it's".into()));
        assert_eq!(v(r#""😀""#), Bson::String("😀".into()));
        assert_eq!(v(r#""\x41""#), Bson::String("A".into()));
    }

    #[test]
    fn reads_constructors() {
        let oid = "65a1b2c3d4e5f60718293a4b";
        assert_eq!(
            v(&format!("ObjectId('{oid}')")),
            Bson::ObjectId(bson::oid::ObjectId::parse_str(oid).expect("hex"))
        );
        assert!(matches!(v("ObjectId()"), Bson::ObjectId(_)));
        assert_eq!(v("NumberLong(5)"), Bson::Int64(5));
        assert_eq!(
            v("NumberLong('9007199254740993')"),
            Bson::Int64(9_007_199_254_740_993)
        );
        assert_eq!(v("NumberInt('7')"), Bson::Int32(7));
        assert_eq!(v("NumberDecimal('12.50')").to_string(), "12.50");
        assert_eq!(
            v("ISODate('2026-12-08T10:30:00.123Z')"),
            Bson::DateTime(DateTime::from_millis(1_796_725_800_123))
        );
        assert_eq!(
            v("new Date('2026-12-08')"),
            Bson::DateTime(DateTime::from_millis(1_796_688_000_000))
        );
        assert_eq!(v("new Date(0)"), Bson::DateTime(DateTime::from_millis(0)));
        assert_eq!(
            v("ISODate('2026-12-08T11:30:00+01:00')"),
            v("ISODate('2026-12-08T10:30:00Z')")
        );
        let Bson::Binary(u) = v("UUID('123e4567-e89b-12d3-a456-426614174000')") else {
            panic!("a binary")
        };
        assert_eq!(u.subtype, BinarySubtype::Uuid);
        assert_eq!(u.bytes.len(), 16);
        assert_eq!(u.bytes[0], 0x12);
        let Bson::Binary(b) = v("BinData(0, 'aGVsbG8=')") else {
            panic!("a binary")
        };
        assert_eq!(b.bytes, b"hello");
        assert_eq!(
            v("Timestamp(1700000000, 3)"),
            Bson::Timestamp(Timestamp {
                time: 1_700_000_000,
                increment: 3
            })
        );
        assert_eq!(v("Timestamp({t: 1, i: 2})"), v("Timestamp(1, 2)"));
        assert_eq!(v("MinKey"), Bson::MinKey);
        assert_eq!(v("MaxKey()"), Bson::MaxKey);
    }

    #[test]
    fn reads_regular_expressions() {
        let Bson::RegularExpression(r) = v(r"/^a\/b[/]c/mi") else {
            panic!("a regex")
        };
        assert_eq!(r.pattern.as_str(), r"^a\/b[/]c");
        assert_eq!(r.options.as_str(), "im");
        assert_eq!(d("{name: /x/}"), {
            let mut want = Document::new();
            want.insert("name", make_regex("x", "").expect("regex"));
            want
        });
        assert!(err("/a/g").message.contains("flag `g`"));
    }

    #[test]
    fn reads_extended_json() {
        let oid = "65a1b2c3d4e5f60718293a4b";
        assert_eq!(
            v(&format!(r#"{{"$oid": "{oid}"}}"#)),
            v(&format!("ObjectId('{oid}')"))
        );
        assert_eq!(
            v(r#"{"$date": "2026-12-08T10:30:00.123Z"}"#),
            Bson::DateTime(DateTime::from_millis(1_796_725_800_123))
        );
        assert_eq!(
            v(r#"{"$date": {"$numberLong": "5"}}"#),
            Bson::DateTime(DateTime::from_millis(5))
        );
        assert_eq!(v(r#"{"$numberLong": "5"}"#), Bson::Int64(5));
        assert_eq!(v(r#"{"$numberInt": "5"}"#), Bson::Int32(5));
        assert_eq!(v(r#"{"$numberDecimal": "1.10"}"#).to_string(), "1.10");
        assert_eq!(
            v(r#"{"$binary": {"base64": "aGVsbG8=", "subType": "00"}}"#),
            v("BinData(0, 'aGVsbG8=')")
        );
        assert_eq!(
            v(r#"{"$timestamp": {"t": 1, "i": 2}}"#),
            v("Timestamp(1, 2)")
        );
        assert_eq!(
            v(r#"{"$regularExpression": {"pattern": "a", "options": "i"}}"#),
            v("/a/i")
        );
        assert_eq!(v(r#"{"$minKey": 1}"#), Bson::MinKey);
        // Query operators that look alike stay documents.
        assert_eq!(
            v("{$type: 'string'}"),
            Bson::Document(doc! {"$type": "string"})
        );
        assert_eq!(
            v("{$regex: 'a', $options: 'i'}"),
            Bson::Document(doc! {"$regex": "a", "$options": "i"})
        );
        assert!(err(r#"{"$oid": "zz"}"#).message.contains("24 hexadecimal"));
    }

    #[test]
    fn errors_name_line_and_column() {
        let e = parse_document("{\n  find: 'orders',\n  filter: {a: }\n}").expect_err("bad");
        assert_eq!((e.line, e.column), (3, 15), "{e}");
        assert!(
            e.to_string()
                .starts_with("line 3, column 15: expected a value"),
            "{e}"
        );

        let e = err("{a: foo}");
        assert_eq!((e.line, e.column), (1, 5));
        assert!(e.message.contains("unknown name `foo`") && e.message.contains("mongosh"));

        let e = err("{a: 'x");
        assert_eq!((e.line, e.column), (1, 5));
        assert!(e.message.contains("string not closed"));
        let e = err("{a: 'x\ny'}");
        assert_eq!((e.line, e.column), (1, 5));
        assert!(e.message.contains("on its line"), "{e}");
        assert_eq!(v("'x\\\ny'"), Bson::String("xy".into()), "a continued line");

        let e = err("[1, 2");
        assert!(e.message.contains("array not closed"), "{e}");
        let e = err("{a: 1} x");
        assert!(e.message.contains("after the value"), "{e}");
        assert_eq!(e.column, 8);
        assert!(err("NumberInt(3000000000)").message.contains("32 bits"));
        assert!(
            err("ISODate('2026-02-30')")
                .message
                .contains("isn't a date")
        );
        assert!(err("/* open").message.contains("not closed"));
        assert!(parse_document("[1]").is_err());
        assert!(parse_document(r#"{"$oid": "65a1b2c3d4e5f60718293a4b"}"#).is_err());
        assert!(parse_document("").is_err());
    }

    #[test]
    fn columns_count_characters() {
        let e = err("{é: 1, b: ?}");
        assert_eq!((e.line, e.column), (1, 11));
    }

    #[test]
    fn deep_nesting_is_an_error() {
        let deep = "[".repeat(10_000);
        assert!(err(&deep).message.contains("nested more than"));
        let deep = "{a:".repeat(10_000);
        assert!(err(&deep).message.contains("nested more than"));
        let deep = "NumberLong(".repeat(10_000);
        assert!(parse_value(&deep).is_err());
    }

    /// A small pseudo-random generator (xorshift), so the test is the same
    /// on every run without a dependency.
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

    /// Arbitrary text never makes the parser panic: random sequences of
    /// pieces of the syntax, every prefix of valid inputs, and random
    /// characters.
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
            "'",
            "\"",
            "\\",
            "/",
            "*",
            "//",
            "/*",
            "*/",
            "\n",
            " ",
            "a",
            "$oid",
            "$date",
            "$binary",
            "$numberLong",
            "ObjectId",
            "ISODate",
            "new",
            "Date",
            "NumberLong",
            "NumberInt",
            "NumberDecimal",
            "UUID",
            "BinData",
            "Timestamp",
            "MinKey",
            "MaxKey",
            "RegExp",
            "true",
            "null",
            "1",
            "-",
            "+",
            ".",
            "e",
            "0x",
            "Infinity",
            "é",
            "😀",
            "\\u",
            "\\ud83d",
            "\\x",
            "\\u{",
            "[a-",
            "/i",
            "\0",
            "\r",
        ];
        let valid = [
            r#"{find: "orders", filter: {_id: ObjectId("65a1b2c3d4e5f60718293a4b"), d: ISODate("2026-12-08T10:00:00Z")}}"#,
            r#"{aggregate: 'o', pipeline: [{$match: {a: /x[/]y/i}}, {$group: {_id: null}}], cursor: {}}"#,
            r#"{"$binary": {"base64": "aGVsbG8=", "subType": "04"}, b: 'it\'s é 😀', c: [1.5e3, -2, NumberDecimal("1.1")]}"#,
            "{a: 1, /* c */ b: Timestamp({t: 1, i: 2}), c: UUID('123e4567-e89b-12d3-a456-426614174000') // x\n}",
        ];
        for s in valid {
            assert!(parse_document(s).is_ok(), "{s}");
            for (i, _) in s.char_indices() {
                let _ = parse_document(&s[..i]);
                let _ = parse_value(&s[i..]);
            }
        }
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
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
            let _ = parse_document(&s);
            let _ = parse_value(&s);
        }
    }
}
