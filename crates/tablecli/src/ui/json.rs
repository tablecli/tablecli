//! Pretty-printing JSON for the cell viewer, without a JSON library: a single
//! pass that re-indents tokens. Text that isn't a well-formed JSON object or
//! array (unbalanced brackets, unterminated string, trailing text) is left
//! alone, so plain text that merely starts with `{` is shown as is.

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

#[cfg(test)]
mod tests {
    use super::pretty;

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
