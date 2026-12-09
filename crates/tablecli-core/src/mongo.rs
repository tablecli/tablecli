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

mod complete;

pub(crate) use complete::Complete;
pub use complete::{ACCUMULATORS, FIELD_OPERATORS, STAGES, TOP_OPERATORS};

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
pub fn collection_part(name: &str) -> String {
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

/// The database a `use` statement switches to (`use shop` → `shop`), as
/// the adapter reads it: the rest of the statement up to a space or a
/// `;`.
pub fn used_database(statement: &str) -> Option<&str> {
    let rest = statement.trim_start().strip_prefix("use")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let name = &rest[..rest
        .find(|c: char| c.is_whitespace() || c == ';')
        .unwrap_or(rest.len())];
    (!name.is_empty()).then_some(name)
}

/// The statement listing the indexes of the collection at `path`:
/// `db.getSiblingDB("shop").orders.getIndexes()` (`None` for a view,
/// which has none).
pub(crate) fn indexes_statement(path: &crate::catalog::ObjectPath) -> Option<String> {
    use crate::catalog::ObjectKind;
    let db = path.find(ObjectKind::Database)?;
    let name = path.find(ObjectKind::Collection)?;
    Some(format!(
        "db.getSiblingDB({}){}.getIndexes()",
        quote(db),
        collection_part(name)
    ))
}

/// The collection or view at `path` as the shell names it in its
/// database: `db.getSiblingDB("shop").orders`.
fn collection_target(path: &crate::catalog::ObjectPath) -> Option<String> {
    use crate::catalog::ObjectKind;
    let db = path.find(ObjectKind::Database)?;
    let name = path
        .find(ObjectKind::Collection)
        .or_else(|| path.find(ObjectKind::View))?;
    Some(format!(
        "db.getSiblingDB({}){}",
        quote(db),
        collection_part(name)
    ))
}

/// Documents a collection's fields are read from ([`fields_statement`]).
/// Compass samples as many. `$sample` picks them with a random cursor
/// when they are fewer than 5 % of the collection (a thousand random
/// reads, whatever its size), and otherwise reads the collection, which
/// is then under 20,000 documents: quick either way.
pub const SAMPLE_SIZE: u64 = 1000;

/// Levels of nested documents a sample describes: `a.b.c.d.e` is listed,
/// the fields inside `e` are not (`e` is an `object`).
pub const SAMPLE_DEPTH: usize = 5;

/// Elements of an array whose documents' fields a sample describes; the
/// types of the elements are those of all of them.
const SAMPLE_ELEMENTS: usize = 100;

/// How long the server may take over a sample, in milliseconds: a view
/// computes its documents first.
const SAMPLE_TIME_MS: u64 = 20_000;

/// The statement that describes the fields of the collection or view at
/// `path` from [`SAMPLE_SIZE`] documents picked at random: an `aggregate`
/// (a read) whose rows are `path`, `type`, `n` as
/// [`crate::Sample::from_rows`] reads them. The server does the counting,
/// so a thousand documents never travel, and a plugin's connection answers
/// it as any other.
///
/// Each document becomes a list of (path, value) still to look at, and a
/// list of (path, type) seen; each of [`SAMPLE_DEPTH`] passes types the
/// values and puts the fields of documents (and of documents in arrays)
/// in the list to look at. The pairs a document has are counted once per
/// document.
pub fn fields_statement(path: &crate::catalog::ObjectPath) -> Option<String> {
    let target = collection_target(path)?;
    let sep = quote(&crate::sample::PATH_SEPARATOR.to_string());
    // The fields of the document `doc` as (path, value) under `$$p`.
    let fields_of = |doc: &str| {
        format!(
            r#"{{"$map": {{"input": {{"$objectToArray": {doc}}}, "as": "c", "in": {{"p": {{"$concat": ["$$p", {sep}, "$$c.k"]}}, "v": "$$c.v"}}}}}}"#
        )
    };
    let object = fields_of(r#""$$v""#);
    let element = fields_of(r#""$$this""#);
    // Each value typed, each field marked present, and an array's elements
    // typed (all of them) and marked present.
    let seen = r#"{"$concatArrays": ["$o",
      {"$map": {"input": "$q", "in": {"p": "$$this.p", "t": {"$type": "$$this.v"}}}},
      {"$map": {"input": "$q", "in": {"p": "$$this.p", "t": ""}}},
      {"$reduce": {"input": "$q", "initialValue": [], "in": {"$concatArrays": ["$$value",
        {"$cond": [{"$isArray": "$$this.v"},
          {"$let": {"vars": {"p": "$$this.p", "ts": {"$setUnion": [{"$map": {"input": "$$this.v", "in": {"$type": "$$this"}}}]}},
            "in": {"$concatArrays": [
              {"$cond": [{"$gt": [{"$size": "$$ts"}, 0]}, [{"p": "$$p", "t": "[]"}], []]},
              {"$map": {"input": "$$ts", "in": {"p": "$$p", "t": {"$concat": ["[]", "$$this"]}}}}]}}},
          []]}]}}}]}"#;
    // The fields of each document, and of the documents in each array.
    let next = format!(
        r#"{{"$reduce": {{"input": "$q", "initialValue": [], "in": {{"$concatArrays": ["$$value",
      {{"$let": {{"vars": {{"p": "$$this.p", "v": "$$this.v"}}, "in": {{"$switch": {{"branches": [
        {{"case": {{"$eq": [{{"$type": "$$v"}}, "object"]}}, "then": {object}}},
        {{"case": {{"$isArray": "$$v"}}, "then": {{"$reduce": {{"input": {{"$slice": ["$$v", {SAMPLE_ELEMENTS}]}}, "initialValue": [], "in": {{"$concatArrays": ["$$value",
          {{"$cond": [{{"$eq": [{{"$type": "$$this"}}, "object"]}}, {element}, []]}}]}}}}}}}}],
        "default": []}}}}}}}}]}}}}}}"#
    );
    let pass = format!(r#"{{"$set": {{"o": {seen}, "q": {next}}}}}"#);
    let passes = vec![pass; SAMPLE_DEPTH].join(",\n  ");
    // Spaces left by the layout above go (none is in a string of it).
    let compact = |s: String| {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        s.replace("[ ", "[").replace(" ]", "]")
    };
    let pipeline = compact(format!(
        r##"[
  {{"$sample": {{"size": {SAMPLE_SIZE}}}}},
  {{"$project": {{"_id": 0, "q": {{"$map": {{"input": {{"$objectToArray": "$$ROOT"}}, "in": {{"p": "$$this.k", "v": "$$this.v"}}}}}}, "o": {{"$literal": [{{"p": "", "t": "#"}}]}}}}}},
  {passes},
  {{"$project": {{"o": {{"$setUnion": ["$o"]}}}}}},
  {{"$unwind": "$o"}},
  {{"$group": {{"_id": "$o", "n": {{"$sum": 1}}}}}},
  {{"$project": {{"_id": 0, "path": "$_id.p", "type": "$_id.t", "n": "$n"}}}}
]"##
    ));
    Some(format!(
        "{target}.aggregate({pipeline}, {{maxTimeMS: {SAMPLE_TIME_MS}}})"
    ))
}

/// The statement counting the documents of the collection or view at
/// `path` as the collection's own metadata says (quick, an estimate).
pub(crate) fn estimate_statement(path: &crate::catalog::ObjectPath) -> Option<String> {
    Some(format!(
        "{}.estimatedDocumentCount()",
        collection_target(path)?
    ))
}

/// The statement reading the collection's settings at `path` (options,
/// validation, what a view is a view of): one row of `listCollections`.
pub(crate) fn options_statement(path: &crate::catalog::ObjectPath) -> Option<String> {
    use crate::catalog::ObjectKind;
    let db = path.find(ObjectKind::Database)?;
    let name = path
        .find(ObjectKind::Collection)
        .or_else(|| path.find(ObjectKind::View))?;
    Some(format!(
        "db.getSiblingDB({}).runCommand({{listCollections: 1, filter: {{name: {}}}}})",
        quote(db),
        quote(name)
    ))
}

/// The statement reading each index's size on disk (`$collStats`): rows
/// of `_id` (the index's name) and `size` in bytes, summed over shards.
pub(crate) fn index_sizes_statement(path: &crate::catalog::ObjectPath) -> Option<String> {
    Some(format!(
        "{}.aggregate([{{$collStats: {{storageStats: {{}}}}}}, \
         {{$project: {{_id: 0, s: {{$objectToArray: \"$storageStats.indexSizes\"}}}}}}, \
         {{$unwind: \"$s\"}}, {{$group: {{_id: \"$s.k\", size: {{$sum: \"$s.v\"}}}}}}])",
        collection_target(path)?
    ))
}

/// The statement reading how often each index was used since its server
/// started (`$indexStats`): rows of `_id` (the index's name), `ops` and
/// `since`, summed over the servers that answer.
pub(crate) fn index_uses_statement(path: &crate::catalog::ObjectPath) -> Option<String> {
    Some(format!(
        "{}.aggregate([{{$indexStats: {{}}}}, {{$group: {{_id: \"$name\", \
         ops: {{$sum: \"$accesses.ops\"}}, since: {{$min: \"$accesses.since\"}}}}}}])",
        collection_target(path)?
    ))
}

/// The top-level keys of the document `json` (JSON or the shell's
/// syntax), in order: an index's fields from its `key`. A key with an
/// escape in it is left out.
pub(crate) fn document_keys(json: &str) -> Vec<String> {
    let code = Code::new(json);
    if !code.is(0, "{") {
        return Vec::new();
    }
    let mut keys = Vec::new();
    let mut depth = 0usize;
    for (i, (kind, text)) in code.items.iter().enumerate() {
        if *kind != Lex::Punct {
            continue;
        }
        match *text {
            "{" | "[" | "(" => depth += 1,
            "}" | "]" | ")" => depth = depth.saturating_sub(1),
            ":" if depth == 1 => keys.extend(i.checked_sub(1).and_then(|k| code.key(k))),
            _ => {}
        }
    }
    keys
}

// ----- browsing ---------------------------------------------------------------------

/// MongoDB's statements for browsing a collection ([`crate::browse`]):
/// `db.orders.find({status: "open"}).sort({total: -1}).limit(1001)`,
/// `countDocuments` with the same filter, and the collection's own
/// `estimatedDocumentCount`. A collection in another database than the
/// one statements run in is reached with `db.getSiblingDB("other")`, a
/// name that isn't a plain identifier with `db.getCollection("…")`.
pub(crate) struct Browse;

/// A field's name as a key of a filter or sort document: bare when it
/// is a plain identifier, else quoted (`"customer.name"`).
pub(crate) fn key(name: &str) -> String {
    let mut chars = name.chars();
    let plain = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if plain { name.to_owned() } else { quote(name) }
}

/// Whether `s` is a number as JSON writes one (`-12`, `3.5`, `1e9`).
fn plain_number(s: &str) -> bool {
    let b = s.strip_prefix('-').unwrap_or(s).as_bytes();
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut i = digits(0);
    if i == 0 {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        let n = digits(i + 1);
        if n == 0 {
            return false;
        }
        i += 1 + n;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let n = digits(i);
        if n == 0 {
            return false;
        }
        i += n;
    }
    i == b.len()
}

/// `value`, typed in a filter, written as the type `kind` its field has
/// in the documents shown: a number, `NumberLong("…")`,
/// `NumberDecimal("…")`, `true`/`false`, `ISODate("…")`,
/// `ObjectId("…")`, else a string. A field of no known type takes a
/// number or a boolean as one; text in double quotes is a string
/// whatever the field holds.
fn literal(kind: crate::browse::Kind, value: &str) -> String {
    use crate::browse::Kind;
    let v = value.trim();
    if v.len() >= 2
        && let Some(inner) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
    {
        return quote(inner);
    }
    let number = plain_number(v);
    let integer = number
        && v.trim_start_matches('-')
            .bytes()
            .all(|b| b.is_ascii_digit());
    let boolean = v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false");
    let date = v.len() >= 4
        && v.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && matches!(v.as_bytes().get(4), None | Some(b'-'));
    let object_id = v.len() == 24 && v.bytes().all(|b| b.is_ascii_hexdigit());
    match kind {
        Kind::Long if integer => format!("NumberLong({})", quote(v)),
        Kind::Decimal if number => format!("NumberDecimal({})", quote(v)),
        Kind::Int | Kind::Double | Kind::Long | Kind::Decimal | Kind::Unknown if number => {
            v.to_owned()
        }
        Kind::Bool | Kind::Unknown if boolean => v.to_ascii_lowercase(),
        Kind::Date if date => format!("ISODate({})", quote(v)),
        Kind::ObjectId if object_id => format!("ObjectId({})", quote(v)),
        _ => quote(v),
    }
}

/// `text` as a case-insensitive regular expression that matches it
/// anywhere: `/a\.b/i`.
fn contains_regex(text: &str) -> String {
    if text.is_empty() {
        return "/(?:)/i".into();
    }
    let mut out = String::from("/");
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => {
                if "\\^$.|?*+()[]{}/".contains(c) {
                    out.push('\\');
                }
                out.push(c);
            }
        }
    }
    out.push_str("/i");
    out
}

impl Browse {
    /// `db.orders`, `db.getCollection("my orders")`, or
    /// `db.getSiblingDB("other").orders` for a collection in another
    /// database than `view.database`.
    fn collection(view: &crate::browse::View) -> Option<String> {
        use crate::catalog::ObjectKind;
        let db = view.path.find(ObjectKind::Database)?;
        let name = view
            .path
            .find(ObjectKind::Collection)
            .or_else(|| view.path.find(ObjectKind::View))?;
        let mut out = String::from("db");
        if view.database != Some(db) {
            out.push_str(&format!(".getSiblingDB({})", quote(db)));
        }
        out.push_str(&collection_part(name));
        Some(out)
    }

    /// The filter document of `view` (`{}` for none); `None` for text
    /// taken as a document that doesn't stay one (something after its
    /// closing brace, or a `//` comment, which would end the statement).
    fn filter(view: &crate::browse::View) -> Option<String> {
        use crate::browse::{Condition, Kind, Op};
        let Some(filter) = view.filter else {
            return Some("{}".into());
        };
        Some(match filter {
            Condition::Native(text) => {
                let text = text.trim();
                let lexemes = lex(text);
                if lexemes
                    .iter()
                    .any(|l| l.kind == Lex::Comment && text[l.range.clone()].starts_with("//"))
                {
                    return None;
                }
                let code = Code::new(text);
                if code.closing(0).is_some_and(|end| end < code.items.len()) {
                    return None;
                }
                text.to_owned()
            }
            Condition::AnyContains { fields, needle } => {
                // A regular expression matches strings only: the fields
                // that hold text (or whose type isn't known).
                let texts: Vec<_> = fields
                    .iter()
                    .filter(|f| matches!(f.kind, Kind::Text | Kind::Unknown))
                    .collect();
                let fields: Vec<_> = if texts.is_empty() {
                    fields.iter().collect()
                } else {
                    texts
                };
                let re = contains_regex(needle);
                let parts: Vec<String> = fields
                    .iter()
                    .map(|f| format!("{{{}: {re}}}", key(&f.name)))
                    .collect();
                match parts.as_slice() {
                    [] => "{}".into(),
                    [one] => one.clone(),
                    _ => format!("{{$or: [{}]}}", parts.join(", ")),
                }
            }
            Condition::Null { field, negate } => {
                if *negate {
                    format!("{{{}: {{$ne: null}}}}", key(&field.name))
                } else {
                    format!("{{{}: null}}", key(&field.name))
                }
            }
            Condition::Compare { field, op, value } => {
                let k = key(&field.name);
                let v = literal(field.kind, value);
                match op {
                    Op::Contains => format!("{{{k}: {}}}", contains_regex(value.trim())),
                    Op::Eq => format!("{{{k}: {v}}}"),
                    Op::Ne => format!("{{{k}: {{$ne: {v}}}}}"),
                    Op::Lt => format!("{{{k}: {{$lt: {v}}}}}"),
                    Op::Le => format!("{{{k}: {{$lte: {v}}}}}"),
                    Op::Gt => format!("{{{k}: {{$gt: {v}}}}}"),
                    Op::Ge => format!("{{{k}: {{$gte: {v}}}}}"),
                }
            }
        })
    }
}

impl crate::browse::Browser for Browse {
    fn select(&self, view: &crate::browse::View) -> Option<String> {
        let mut out = format!("{}.find({})", Self::collection(view)?, Self::filter(view)?);
        if let Some((field, desc)) = view.sort {
            out.push_str(&format!(
                ".sort({{{}: {}}})",
                key(field),
                if desc { -1 } else { 1 }
            ));
        }
        // One document more than shown says whether there are more.
        out.push_str(&format!(".limit({})", view.limit.saturating_add(1)));
        Some(out)
    }

    fn count(&self, view: &crate::browse::View) -> Option<String> {
        Some(format!(
            "{}.countDocuments({})",
            Self::collection(view)?,
            Self::filter(view)?
        ))
    }

    fn quick_count(&self, view: &crate::browse::View) -> Option<crate::browse::QuickCount> {
        // A view has no count of its own.
        view.path.find(crate::catalog::ObjectKind::Collection)?;
        Some(crate::browse::QuickCount {
            statement: format!("{}.estimatedDocumentCount()", Self::collection(view)?),
            exact: false,
        })
    }

    fn native_filter(&self, text: &str) -> bool {
        text.trim_start().starts_with('{')
    }

    fn nested_fields(&self) -> bool {
        true
    }

    fn marks_index_fields(&self) -> bool {
        true
    }

    fn edits_rows(&self) -> bool {
        false
    }

    /// `find`'s first argument is its filter.
    fn filter_label(&self) -> &'static str {
        "filter"
    }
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
/// their text and where each is in the statement.
struct Code<'a> {
    items: Vec<(Lex, &'a str)>,
    ranges: Vec<Range<usize>>,
}

impl<'a> Code<'a> {
    fn new(src: &'a str) -> Self {
        let (items, ranges) = lex(src)
            .into_iter()
            .filter(|l| !matches!(l.kind, Lex::Space | Lex::Comment))
            .map(|l| ((l.kind, &src[l.range.clone()]), l.range))
            .unzip();
        Self { items, ranges }
    }

    /// Where the items `items` are in the statement, from the first one's
    /// start to the last one's end.
    fn span(&self, items: Range<usize>) -> Option<Range<usize>> {
        let first = self.ranges.get(items.start)?;
        let last = self.ranges.get(items.end.checked_sub(1)?)?;
        Some(first.start..last.end)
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

/// A part of `db.…` and the items it takes, from its `.` to its end.
struct Link<'s> {
    part: Part<'s>,
    items: Range<usize>,
}

/// The items of `code` but a `;` at the end, as the shell allows.
fn code_len(code: &Code) -> usize {
    match code.items.len() {
        0 => 0,
        n if code.is(n - 1, ";") => n - 1,
        n => n,
    }
}

/// The parts of `db.…` (`code` starts with `db`), or `None` if something
/// else than `.name` or `.name(…)` follows.
fn links<'s>(code: &Code<'s>, len: usize) -> Option<Vec<Link<'s>>> {
    let mut out = Vec::new();
    let mut i = 1;
    while i < len {
        let name = code.word(i + 1).filter(|_| code.is(i, "."))?;
        if code.is(i + 2, "(") {
            let end = code.closing(i + 2).filter(|e| *e <= len)?;
            out.push(Link {
                part: Part::Call(name, i + 2..end),
                items: i..end,
            });
            i = end;
        } else {
            out.push(Link {
                part: Part::Name,
                items: i..i + 2,
            });
            i += 2;
        }
    }
    Some(out)
}

/// The shape of the statement whose code is `code`.
fn shape<'s>(code: &Code<'s>) -> Shape<'s> {
    let Some(first) = code.text(0) else {
        return Shape::Empty;
    };
    let len = code_len(code);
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
    let Some(links) = links(code, len) else {
        return Shape::Unknown;
    };
    let mut parts = links.into_iter().map(|l| l.part).peekable();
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

/// Why this version of tablecli doesn't run the MongoDB statement `src`
/// at all: a method that writes (`insertOne`, `drop`, …), which the
/// adapter refuses on any connection. A command document that writes,
/// bare or in `db.runCommand`, runs (behind the guards), and the message
/// says so.
pub(crate) fn unsupported(src: &str) -> Option<String> {
    match shape(&Code::new(src)) {
        Shape::Method { name, .. } if WRITE_METHODS.contains(&name) => Some(format!(
            "this version of tablecli reads MongoDB only: `{name}` writes \
             (db.runCommand({{…}}) runs the server's write commands)"
        )),
        _ => None,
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

// ----- plans ------------------------------------------------------------------------

/// Methods of a collection whose statement has a plan, explained by the
/// server's `explain` command.
const EXPLAINED_METHODS: &[&str] = &[
    "find",
    "findOne",
    "aggregate",
    "countDocuments",
    "estimatedDocumentCount",
    "distinct",
];

/// Commands the server's `explain` takes, of those that read (any case).
const EXPLAINED_COMMANDS: &[&str] = &["find", "aggregate", "count", "distinct"];

/// Said of a statement that has no plan (`what`: "`getIndexes`"), short
/// enough for the status bar.
fn no_plan(what: &str) -> String {
    format!("{what} has no plan: find, aggregate, the counts and distinct have one")
}

/// The statement that asks the server for the plan of the MongoDB
/// statement `src`: the plan alone (`queryPlanner`), or with `analyze` the
/// plan run with its figures (`executionStats`, which runs the statement:
/// the caller lets only reads through). A method's statement gets
/// `.explain("…")` at its end (`db.orders.find({…}).explain("queryPlanner")`),
/// a command document goes inside `{explain: …, verbosity: "…"}`; an
/// `explain` the statement already has is replaced. Spaces, comments and
/// a `;` after the statement stay where they are.
///
/// What has a plan: `find`, `findOne`, `aggregate`, `countDocuments`,
/// `estimatedDocumentCount`, `distinct` and `find(…).count()`, or a
/// `find`, `aggregate`, `count` or `distinct` command; anything else is an
/// error that says so.
pub fn explain_statement(src: &str, analyze: bool) -> Result<String, String> {
    let verbosity = quote(if analyze {
        "executionStats"
    } else {
        "queryPlanner"
    });
    let code = Code::new(src);
    let broken = || no_plan("This statement");
    match shape(&code) {
        Shape::Command(open) => {
            let end = code.closing(open).ok_or_else(broken)?;
            let span = code.span(open..end).ok_or_else(broken)?;
            let document = explained_document(src, &code, open, end, &verbosity, 0)?;
            Ok(format!(
                "{}{document}{}",
                &src[..span.start],
                &src[span.end..]
            ))
        }
        Shape::Method {
            name, collection, ..
        } if EXPLAINED_METHODS.contains(&name) && (collection || name == "aggregate") => {
            let len = code_len(&code);
            let links = links(&code, len).ok_or_else(broken)?;
            let end = code.span(0..len).ok_or_else(broken)?.end;
            // Every `explain(…)` of the chain goes: the one added replaces it.
            let mut out = String::with_capacity(src.len() + 30);
            let mut at = 0;
            for link in &links {
                if matches!(link.part, Part::Call("explain", _)) {
                    let span = code.span(link.items.clone()).ok_or_else(broken)?;
                    out.push_str(&src[at..span.start]);
                    at = span.end;
                }
            }
            out.push_str(&src[at..end]);
            out.push_str(&format!(".explain({verbosity})"));
            out.push_str(&src[end..]);
            Ok(out)
        }
        Shape::Method { name, .. } => Err(no_plan(&format!("`{name}`"))),
        _ => Err(broken()),
    }
}

/// The command document from item `open` (a `{`) to just before `end`,
/// inside `{explain: …, verbosity: …}`; a `$db` stays outside, where the
/// adapter reads it. An `explain` document is explained again with
/// `verbosity` (`depth` bounds that, as the guard does).
fn explained_document(
    src: &str,
    code: &Code,
    open: usize,
    end: usize,
    verbosity: &str,
    depth: usize,
) -> Result<String, String> {
    let broken = || no_plan("This statement");
    if depth > 4 || !code.is(open, "{") {
        return Err(broken());
    }
    let mut i = open + 1;
    let mut db = String::new();
    // `$db: "name",`, as the guard reads it.
    while code.key(i).as_deref() == Some("$db") && code.is(i + 1, ":") && code.is(i + 3, ",") {
        let span = code.span(i..i + 3).ok_or_else(broken)?;
        db = format!("{}, ", &src[span]);
        i += 4;
    }
    let name = code.key(i).filter(|_| code.is(i + 1, ":"));
    let Some(name) = name else {
        return Err(broken());
    };
    if name.eq_ignore_ascii_case("explain") {
        let inner_end = code.closing(i + 2).ok_or_else(broken)?;
        let inner = explained_document(src, code, i + 2, inner_end, verbosity, depth + 1)?;
        return Ok(match inner.strip_prefix('{') {
            Some(rest) if !db.is_empty() => format!("{{{db}{rest}"),
            _ => inner,
        });
    }
    if !EXPLAINED_COMMANDS
        .iter()
        .any(|c| c.eq_ignore_ascii_case(&name))
    {
        return Err(no_plan(&format!("`{name}`")));
    }
    // The command's fields, without the braces (and the `$db` above).
    let body = code.span(i..end - 1).ok_or_else(broken)?;
    Ok(format!(
        "{{{db}explain: {{{}}}, verbosity: {verbosity}}}",
        &src[body]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_methods_and_commands() {
        let plan = |src: &str| explain_statement(src, false);
        let analyzed = |src: &str| explain_statement(src, true);
        assert_eq!(
            plan("db.orders.find({status: 'open'}).sort({at: -1})"),
            Ok(r#"db.orders.find({status: 'open'}).sort({at: -1}).explain("queryPlanner")"#.into())
        );
        // Spaces, a `;` and a comment after it stay; an explain already
        // there is replaced, before or after the method.
        assert_eq!(
            analyzed("db.orders.find()\n  .explain()  ; // all"),
            Ok("db.orders.find()\n  .explain(\"executionStats\")  ; // all".into())
        );
        assert_eq!(
            analyzed("db.orders.explain('queryPlanner').aggregate([{$group: {_id: 1}}])"),
            Ok(r#"db.orders.aggregate([{$group: {_id: 1}}]).explain("executionStats")"#.into())
        );
        for src in [
            "db.orders.countDocuments({a: 1})",
            "db.orders.estimatedDocumentCount()",
            "db.orders.distinct('a')",
            "db.orders.findOne({_id: 1})",
            "db.orders.find({a: 1}).count()",
            "db.getSiblingDB('shop').getCollection('my orders').find()",
            "db.aggregate([{$documents: [{a: 1}]}])",
        ] {
            assert_eq!(plan(src), Ok(format!("{src}.explain(\"queryPlanner\")")));
            // What is sent reads, as the guard sees it.
            assert_eq!(
                read_only_violation(&analyzed(src).expect(src)),
                None,
                "{src}"
            );
        }
        // Command documents, bare or in runCommand, a `$db` kept outside.
        assert_eq!(
            plan("{find: 'orders', filter: {}}"),
            Ok(r#"{explain: {find: 'orders', filter: {}}, verbosity: "queryPlanner"}"#.into())
        );
        assert_eq!(
            analyzed("db.runCommand({$db: 'shop', count: 'orders'});"),
            Ok(
                r#"db.runCommand({$db: 'shop', explain: {count: 'orders'}, verbosity: "executionStats"});"#
                    .into()
            )
        );
        assert_eq!(
            analyzed("{explain: {distinct: 'o', key: 'a'}, verbosity: 'queryPlanner'}"),
            Ok(r#"{explain: {distinct: 'o', key: 'a'}, verbosity: "executionStats"}"#.into())
        );
        // What has no plan says what has one.
        for (src, what) in [
            ("db.orders.getIndexes()", "`getIndexes`"),
            ("db.orders.insertOne({})", "`insertOne`"),
            ("{ping: 1}", "`ping`"),
            ("show dbs", "This statement"),
            ("db.orders.find(", "This statement"),
            ("", "This statement"),
        ] {
            assert_eq!(
                plan(src),
                Err(format!(
                    "{what} has no plan: find, aggregate, the counts and distinct have one"
                )),
                "{src}"
            );
        }
    }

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

    /// A method that writes isn't run at all in this version (refused
    /// before any confirmation); a command that writes, reads and
    /// anything else are left to the guards that follow.
    #[test]
    fn methods_that_write_are_unsupported() {
        for src in [
            "db.orders.insertOne({})",
            "db.getCollection('a b').updateMany({}, {$set: {x: 1}})",
            "db.orders.drop()",
            "db.dropDatabase()",
        ] {
            let why = crate::unsupported(src, crate::Dialect::MongoDb).expect(src);
            assert!(
                why.starts_with("this version of tablecli reads MongoDB only: `"),
                "{why}"
            );
        }
        for src in [
            "db.orders.find({})",
            "{insert: 'o', documents: []}",
            "db.runCommand({delete: 'o', deletes: []})",
            "show dbs",
            "not a statement (",
            "",
        ] {
            assert_eq!(
                crate::unsupported(src, crate::Dialect::MongoDb),
                None,
                "{src}"
            );
        }
        // SQL is never refused here: its guards decide.
        assert_eq!(
            crate::unsupported("drop table t", crate::Dialect::Postgres),
            None
        );
        assert!(
            read_only_violation("db.orders.insertOne({})").is_some(),
            "still a write to the guard"
        );
    }

    fn collection(db: &str, name: &str) -> crate::catalog::ObjectPath {
        use crate::catalog::{ObjectKind, ObjectPath};
        ObjectPath::root()
            .child(ObjectKind::Database, db)
            .child(ObjectKind::Collection, name)
    }

    fn field(name: &str, kind: crate::browse::Kind) -> crate::browse::Field {
        crate::browse::Field {
            kind,
            ..crate::browse::Field::new(name)
        }
    }

    /// The statement for a filter on `orders` in `shop`, statements
    /// running in `shop`.
    fn filtered(c: &crate::browse::Condition) -> String {
        let p = collection("shop", "orders");
        let view = crate::browse::View {
            database: Some("shop"),
            filter: Some(c),
            ..crate::browse::View::new(&p, 1000)
        };
        crate::Dialect::MongoDb
            .browser()
            .select(&view)
            .expect("a statement")
    }

    #[test]
    fn reads_the_database_a_use_switches_to() {
        assert_eq!(used_database("use shop"), Some("shop"));
        assert_eq!(used_database("  use  shop ;"), Some("shop"));
        assert_eq!(used_database("use shop;\n"), Some("shop"));
        assert_eq!(used_database("use"), None);
        assert_eq!(used_database("users.find()"), None);
        assert_eq!(used_database("db.use.find()"), None);
    }

    #[test]
    fn browses_a_collection() {
        use crate::browse::{Condition, Kind, Op, View};
        let b = crate::Dialect::MongoDb.browser();
        let p = collection("shop", "orders");
        let here = View {
            database: Some("shop"),
            ..View::new(&p, 1000)
        };
        assert_eq!(
            b.select(&here).as_deref(),
            Some("db.orders.find({}).limit(1001)")
        );
        // Another database, or none known: named.
        let elsewhere = View {
            database: Some("test"),
            ..View::new(&p, 1000)
        };
        assert_eq!(
            b.select(&elsewhere).as_deref(),
            Some("db.getSiblingDB(\"shop\").orders.find({}).limit(1001)")
        );
        assert_eq!(
            b.select(&View::new(&p, 10)).as_deref(),
            Some("db.getSiblingDB(\"shop\").orders.find({}).limit(11)")
        );
        let odd = collection("shop", "my orders");
        let view = View {
            database: Some("shop"),
            sort: Some(("customer name", true)),
            ..View::new(&odd, 2000)
        };
        assert_eq!(
            b.select(&view).as_deref(),
            Some(
                "db.getCollection(\"my orders\").find({}).sort({\"customer name\": -1}).limit(2001)"
            )
        );
        let view = View {
            sort: Some(("total", false)),
            ..here
        };
        assert_eq!(
            b.select(&view).as_deref(),
            Some("db.orders.find({}).sort({total: 1}).limit(1001)")
        );
        // Counts.
        let open = Condition::Compare {
            field: field("status", Kind::Text),
            op: Op::Eq,
            value: "open".into(),
        };
        let view = View {
            filter: Some(&open),
            ..here
        };
        assert_eq!(
            b.count(&view).as_deref(),
            Some("db.orders.countDocuments({status: \"open\"})")
        );
        assert_eq!(
            b.quick_count(&here).map(|q| (q.statement, q.exact)),
            Some(("db.orders.estimatedDocumentCount()".into(), false))
        );
        let v = crate::catalog::ObjectPath::root()
            .child(crate::catalog::ObjectKind::Database, "shop")
            .child(crate::catalog::ObjectKind::View, "open_orders");
        assert_eq!(
            b.quick_count(&View::new(&v, 10)),
            None,
            "a view has no count"
        );
        assert!(b.select(&View::new(&v, 10)).is_some());
        // Every statement reads, by the guard, and reads back as one
        // statement.
        for view in [here, elsewhere, View::new(&odd, 5)] {
            for s in [b.select(&view), b.count(&view)].into_iter().flatten() {
                assert!(read_only_violation(&s).is_none(), "{s}");
                assert_eq!(split(&s).len(), 1, "{s}");
            }
        }
    }

    #[test]
    fn filters_write_values_as_the_fields_type() {
        use crate::browse::{Condition, Kind, Op};
        let cmp = |name: &str, kind: Kind, op: Op, value: &str| {
            filtered(&Condition::Compare {
                field: field(name, kind),
                op,
                value: value.into(),
            })
        };
        let find = |filter: &str| format!("db.orders.find({filter}).limit(1001)");
        assert_eq!(
            cmp("total", Kind::Double, Op::Gt, "100"),
            find("{total: {$gt: 100}}")
        );
        assert_eq!(
            cmp("n", Kind::Int, Op::Le, "-2.5"),
            find("{n: {$lte: -2.5}}")
        );
        assert_eq!(
            cmp("big", Kind::Long, Op::Eq, "9007199254740993"),
            find("{big: NumberLong(\"9007199254740993\")}")
        );
        assert_eq!(
            cmp("price", Kind::Decimal, Op::Ge, "1.10"),
            find("{price: {$gte: NumberDecimal(\"1.10\")}}")
        );
        assert_eq!(
            cmp("paid", Kind::Bool, Op::Eq, "TRUE"),
            find("{paid: true}")
        );
        assert_eq!(
            cmp("at", Kind::Date, Op::Lt, "2026-12-08 10:30:00.123+00"),
            find("{at: {$lt: ISODate(\"2026-12-08 10:30:00.123+00\")}}")
        );
        assert_eq!(
            cmp("_id", Kind::ObjectId, Op::Eq, "65a1b2c3d4e5f60718293a4b"),
            find("{_id: ObjectId(\"65a1b2c3d4e5f60718293a4b\")}")
        );
        assert_eq!(
            cmp("status", Kind::Text, Op::Ne, "12"),
            find("{status: {$ne: \"12\"}}"),
            "a number typed for a text field is text"
        );
        assert_eq!(
            cmp("total", Kind::Double, Op::Eq, "lots"),
            find("{total: \"lots\"}"),
            "text typed for a number field is text"
        );
        assert_eq!(
            cmp("missing", Kind::Unknown, Op::Eq, "3"),
            find("{missing: 3}")
        );
        assert_eq!(
            cmp("missing", Kind::Unknown, Op::Eq, "false"),
            find("{missing: false}")
        );
        assert_eq!(
            cmp("n", Kind::Int, Op::Eq, "\"5\""),
            find("{n: \"5\"}"),
            "quoted: text"
        );
        assert_eq!(
            cmp("customer.name", Kind::Text, Op::Eq, "Ada \"L\""),
            find("{\"customer.name\": \"Ada \\\"L\\\"\"}")
        );
        assert_eq!(
            cmp("name", Kind::Text, Op::Contains, "a.b/c"),
            find("{name: /a\\.b\\/c/i}")
        );
        assert_eq!(
            filtered(&Condition::Null {
                field: field("flag", Kind::Bool),
                negate: false
            }),
            find("{flag: null}")
        );
        assert_eq!(
            filtered(&Condition::Null {
                field: field("flag", Kind::Bool),
                negate: true
            }),
            find("{flag: {$ne: null}}")
        );
        // Contains, in the fields that hold text.
        let any = Condition::AnyContains {
            fields: vec![
                field("_id", Kind::ObjectId),
                field("name", Kind::Text),
                field("n", Kind::Int),
                field("note", Kind::Unknown),
                field("customer", Kind::Document),
            ],
            needle: "ada (x)".into(),
        };
        assert_eq!(
            filtered(&any),
            find("{$or: [{name: /ada \\(x\\)/i}, {note: /ada \\(x\\)/i}]}")
        );
        let one = Condition::AnyContains {
            fields: vec![field("n", Kind::Int)],
            needle: "7".into(),
        };
        assert_eq!(filtered(&one), find("{n: /7/i}"));
        // The filter document as typed; one that doesn't stay one isn't
        // written.
        let native = |t: &str| {
            let c = Condition::Native(t.into());
            let p = collection("shop", "orders");
            crate::Dialect::MongoDb
                .browser()
                .select(&crate::browse::View {
                    database: Some("shop"),
                    filter: Some(&c),
                    ..crate::browse::View::new(&p, 1000)
                })
        };
        assert_eq!(
            native(" {status: 'open', n: {$gt: 1}} ").as_deref(),
            Some("db.orders.find({status: 'open', n: {$gt: 1}}).limit(1001)")
        );
        assert_eq!(
            native("{status: x}").as_deref(),
            Some("db.orders.find({status: x}).limit(1001)"),
            "an error is the adapter's to say"
        );
        assert!(native("{a: 1").is_some(), "unclosed: the adapter says");
        assert_eq!(native("{}).skip(5"), None);
        assert_eq!(native("{}); db.orders.drop("), None);
        assert_eq!(native("{a: 1} // x"), None);
        assert!(native("{a: 1} /* x */").is_some());
        assert!(crate::Dialect::MongoDb.browser().native_filter("  {a: 1}"));
        assert!(!crate::Dialect::MongoDb.browser().native_filter("a = 1"));
    }

    #[test]
    fn index_keys_in_order() {
        assert_eq!(
            document_keys(r#"{"status": 1, "created": -1}"#),
            ["status", "created"]
        );
        assert_eq!(
            document_keys(r#"{"a.b": 1, "c": {"$numberLong": "1"}, "t": "text"}"#),
            ["a.b", "c", "t"]
        );
        assert!(document_keys("[1]").is_empty());
        assert_eq!(
            indexes_statement(&collection("shop", "my orders")).as_deref(),
            Some("db.getSiblingDB(\"shop\").getCollection(\"my orders\").getIndexes()")
        );
    }

    /// The structure's statements read, and only read: the app's guard
    /// lets each through on a read-only connection.
    #[test]
    fn structure_statements_read() {
        let odd = collection("shop", "my  orders");
        let fields = fields_statement(&odd).expect("a statement");
        assert!(
            fields.starts_with(
                "db.getSiblingDB(\"shop\").getCollection(\"my  orders\").aggregate([{\"$sample\": {\"size\": 1000}}"
            ),
            "{fields}"
        );
        assert!(fields.ends_with("], {maxTimeMS: 20000})"), "{fields}");
        assert!(
            fields.contains(r#""\u0000""#),
            "the path separator, escaped"
        );
        let view = crate::catalog::ObjectPath::root()
            .child(crate::catalog::ObjectKind::Database, "shop")
            .child(crate::catalog::ObjectKind::View, "open");
        assert!(
            fields_statement(&view)
                .is_some_and(|s| s.starts_with("db.getSiblingDB(\"shop\").open.aggregate("))
        );
        assert_eq!(indexes_statement(&view), None, "a view has no indexes");
        for statement in [
            fields,
            estimate_statement(&odd).expect("estimate"),
            options_statement(&odd).expect("options"),
            index_sizes_statement(&odd).expect("sizes"),
            index_uses_statement(&odd).expect("uses"),
        ] {
            assert_eq!(read_only_violation(&statement), None, "{statement}");
            assert_eq!(split(&statement).len(), 1, "{statement}");
        }
        assert_eq!(
            options_statement(&odd).as_deref(),
            Some(
                "db.getSiblingDB(\"shop\").runCommand({listCollections: 1, filter: {name: \"my  orders\"}})"
            )
        );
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
            let _ = explain_statement(&s, true);
        }
    }
}
