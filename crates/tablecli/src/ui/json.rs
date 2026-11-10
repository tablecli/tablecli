//! Pretty-printing JSON for the cell viewer, without a JSON library: a single
//! pass that re-indents tokens. Text that isn't a well-formed JSON object or
//! array (unbalanced brackets, unterminated string, trailing text) is left
//! alone, so plain text that merely starts with `{` is shown as is.

use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};

use crate::ui::theme::Theme;

/// Indented form of `text` if it is a JSON object or array, else `None`.
pub(crate) fn pretty(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len() * 2);
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = trimmed.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        if stack.is_empty() && !out.is_empty() {
            // Something after the closing bracket: not a single JSON value.
            if c.is_whitespace() {
                continue;
            }
            return None;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                stack.push(if c == '{' { '}' } else { ']' });
                out.push(c);
                // Empty containers stay on one line.
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                if chars.peek() == stack.last() {
                    out.push(chars.next()?);
                    stack.pop();
                } else {
                    newline(&mut out, stack.len());
                }
            }
            '}' | ']' => {
                if stack.pop() != Some(c) {
                    return None;
                }
                newline(&mut out, stack.len());
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, stack.len());
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    (stack.is_empty() && !in_string).then_some(out)
}

/// Colours JSON text (normally the output of [`pretty`]) line by line: keys,
/// strings, numbers, booleans, `null` and punctuation each get a theme
/// style. Anything unexpected is kept as plain text, so this never fails.
pub(crate) fn highlight(text: &str, theme: &Theme) -> Text<'static> {
    let styles = [
        Style::default(),               // Plain
        theme.syntax.quoted_identifier, // Key
        theme.syntax.string,            // Str
        theme.syntax.number,            // Number
        theme.boolean,                  // Bool
        theme.null,                     // Null
        theme.dim,                      // Punct
    ];
    text.lines()
        .map(|line| {
            Line::from(
                tokens(line)
                    .into_iter()
                    .map(|(kind, s)| Span::styled(s.to_owned(), styles[kind as usize]))
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>()
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Plain,
    Key,
    Str,
    Number,
    Bool,
    Null,
    Punct,
}

/// Splits one line of JSON into classified pieces that concatenate back to
/// the line.
fn tokens(line: &str) -> Vec<(Token, &str)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let kind = match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                let rest = line[i..].trim_start();
                if rest.starts_with(':') {
                    Token::Key
                } else {
                    Token::Str
                }
            }
            b'-' | b'0'..=b'9' => {
                i += 1;
                while i < bytes.len()
                    && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    i += 1;
                }
                Token::Number
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                i += 1;
                Token::Punct
            }
            b' ' | b'\t' => {
                while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
                Token::Plain
            }
            _ => {
                while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                if i == start {
                    // A non-ASCII or stray byte: take one whole char.
                    i += line[i..].chars().next().map_or(1, char::len_utf8);
                }
                match &line[start..i] {
                    "true" | "false" => Token::Bool,
                    "null" => Token::Null,
                    _ => Token::Plain,
                }
            }
        };
        // `i` can only overshoot inside a string ending in a backslash.
        let end = i.min(bytes.len());
        if !line.is_char_boundary(end) {
            out.push((Token::Plain, &line[start..]));
            break;
        }
        out.push((kind, &line[start..end]));
        i = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Token, pretty, tokens};

    #[test]
    fn classifies_tokens_and_keeps_text() {
        let line = r#"  "name": "Ada \"L\"", "n": -1.5e3, "ok": true, "x": null, "é": "ü"}"#;
        let toks = tokens(line);
        assert_eq!(toks.iter().map(|t| t.1).collect::<String>(), line);
        let find = |s: &str| toks.iter().find(|t| t.1 == s).map(|t| t.0);
        assert_eq!(find(r#""name""#), Some(Token::Key));
        assert_eq!(find(r#""Ada \"L\"""#), Some(Token::Str));
        assert_eq!(find("-1.5e3"), Some(Token::Number));
        assert_eq!(find("true"), Some(Token::Bool));
        assert_eq!(find("null"), Some(Token::Null));
        assert_eq!(find("}"), Some(Token::Punct));
        assert_eq!(find(r#""é""#), Some(Token::Key));
        // Broken input never panics and keeps every byte.
        for bad in [r#""unterminated \"#, "\"", "ü", "@#!"] {
            assert_eq!(tokens(bad).iter().map(|t| t.1).collect::<String>(), bad);
        }
    }

    #[test]
    fn indents_objects_and_arrays() {
        let got = pretty(r#"{"name":"Ada","tags":["a","b"],"empty":{},"n":1}"#).expect("json");
        assert_eq!(
            got,
            "{\n  \"name\": \"Ada\",\n  \"tags\": [\n    \"a\",\n    \"b\"\n  ],\n  \"empty\": {},\n  \"n\": 1\n}"
        );
    }

    #[test]
    fn strings_keep_their_punctuation() {
        let got = pretty(r#"{"s":"a, {b}: [c] \"q\""}"#).expect("json");
        assert_eq!(got, "{\n  \"s\": \"a, {b}: [c] \\\"q\\\"\"\n}");
    }

    #[test]
    fn non_json_is_left_alone() {
        assert_eq!(pretty("hello"), None);
        assert_eq!(pretty("{not closed"), None);
        assert_eq!(pretty("{} trailing"), None);
        assert_eq!(pretty("[1, 2}"), None);
        assert_eq!(pretty(r#"{"open": "string}"#), None);
    }
}
