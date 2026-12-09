//! What the editor completes in a MongoDB statement ([`crate::complete`]):
//!
//! - `show ` → `dbs`, `collections`; `use ` → the databases;
//! - `db.` → the collections of the database, and `getCollection(`,
//!   `getSiblingDB(`, `runCommand(`, `adminCommand(`;
//! - a collection's `.` → the methods that read ([`READ_METHODS`], the
//!   adapter's list), and after `find(…)` or `aggregate(…)` the methods
//!   that may follow ([`CURSOR_METHODS`], [`AGGREGATE_CURSOR_METHODS`]);
//! - a key of a filter (in `find`, `findOne`, `countDocuments`,
//!   `distinct`, `$match`): the collection's fields and the operators that
//!   go there; a key of a projection, a sort or a hint: the fields;
//! - in `aggregate([…])`: the stages at a stage's key, the accumulators
//!   inside `$group`, and stages again in `$facet`, `$lookup` and
//!   `$unionWith` pipelines.
//!
//! Read from the text before the cursor with the module's lexer, so a
//! statement still being typed (brackets not closed) is read too.

use super::{
    AGGREGATE_CURSOR_METHODS, CURSOR_METHODS, Code, EXPLAINED_METHODS, Lex, READ_METHODS, lex,
    split,
};
use crate::complete::{Form, Place, Suggestion, Wanted};

/// The completer of [`crate::Dialect::MongoDb`].
pub(crate) struct Complete;

/// Methods of `db` that the adapter reads.
const DATABASE_METHODS: &[&str] = &[
    "getCollection",
    "getSiblingDB",
    "runCommand",
    "adminCommand",
];

/// What `show` takes.
const SHOW: &[&str] = &["dbs", "collections"];

/// Operators at the top of a filter (`{$or: [{…}, {…}]}`).
pub const TOP_OPERATORS: &[&str] = &[
    "$and",
    "$or",
    "$nor",
    "$expr",
    "$text",
    "$jsonSchema",
    "$comment",
];

/// Operators on a field (`{total: {$gt: 100}}`).
pub const FIELD_OPERATORS: &[&str] = &[
    "$eq",
    "$ne",
    "$gt",
    "$gte",
    "$lt",
    "$lte",
    "$in",
    "$nin",
    "$exists",
    "$type",
    "$regex",
    "$options",
    "$not",
    "$elemMatch",
    "$size",
    "$all",
    "$mod",
    "$geoWithin",
    "$geoIntersects",
    "$near",
    "$nearSphere",
];

/// Aggregation stages that read (`$out` and `$merge` write, and this
/// version reads only).
pub const STAGES: &[&str] = &[
    "$match",
    "$group",
    "$sort",
    "$project",
    "$limit",
    "$skip",
    "$lookup",
    "$unwind",
    "$count",
    "$addFields",
    "$set",
    "$unset",
    "$facet",
    "$bucket",
    "$bucketAuto",
    "$sortByCount",
    "$replaceRoot",
    "$replaceWith",
    "$sample",
    "$graphLookup",
    "$unionWith",
    "$densify",
    "$fill",
    "$setWindowFields",
    "$geoNear",
    "$redact",
    "$documents",
    "$collStats",
    "$indexStats",
];

/// Accumulators of `$group`.
pub const ACCUMULATORS: &[&str] = &[
    "$sum",
    "$avg",
    "$min",
    "$max",
    "$first",
    "$last",
    "$push",
    "$addToSet",
    "$count",
    "$top",
    "$bottom",
    "$topN",
    "$bottomN",
    "$firstN",
    "$lastN",
    "$maxN",
    "$minN",
    "$stdDevPop",
    "$stdDevSamp",
    "$mergeObjects",
    "$median",
    "$percentile",
];

/// The fields of a `$lookup` stage.
const LOOKUP: &[&str] = &[
    "from",
    "localField",
    "foreignField",
    "as",
    "let",
    "pipeline",
];

/// The fields of a `$unionWith` stage.
const UNION_WITH: &[&str] = &["coll", "pipeline"];

fn words(list: &[&str], label: &'static str, call: bool) -> Vec<Suggestion> {
    list.iter()
        .map(|w| Suggestion {
            text: if call {
                format!("{w}(")
            } else {
                (*w).to_owned()
            },
            label,
        })
        .collect()
}

/// A part of `db.…` before the cursor.
#[derive(Debug)]
enum Seg<'a> {
    Name(&'a str),
    /// A call, with the items of its arguments.
    Call(&'a str, std::ops::Range<usize>),
}

/// The one string a call's arguments are, without its quotes.
fn string_arg(code: &Code, args: &std::ops::Range<usize>) -> Option<String> {
    (args.len() == 1 && matches!(code.items.get(args.start), Some((Lex::Str, _))))
        .then(|| code.key(args.start))
        .flatten()
}

/// What `db.…` names: its database (when `getSiblingDB` says), its
/// collection (when it names one), and the index of the first part after
/// them.
fn target(code: &Code, segs: &[Seg]) -> Option<(Option<String>, Option<String>, usize)> {
    let mut k = 0;
    let mut database = None;
    if let Some(Seg::Call("getSiblingDB", args)) = segs.first() {
        database = Some(string_arg(code, args)?);
        k = 1;
    }
    let collection = match segs.get(k) {
        Some(Seg::Call("getCollection", args)) => {
            k += 1;
            Some(string_arg(code, args)?)
        }
        Some(Seg::Name(_)) => {
            let mut names = Vec::new();
            while let Some(Seg::Name(n)) = segs.get(k) {
                names.push(*n);
                k += 1;
            }
            Some(names.join("."))
        }
        None => None,
        Some(Seg::Call(..)) => return None,
    };
    Some((database, collection, k))
}

/// One container open at the cursor inside a call's arguments.
#[derive(Debug)]
struct Frame {
    kind: char,
    /// The key it is the value of, in the document around it.
    key: Option<String>,
    /// A document's: whether a key comes next (after `{` or `,`).
    expect_key: bool,
    /// A document's: its last key followed by `:`.
    last_key: Option<String>,
}

/// Where in a filter a key is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Query {
    /// The filter itself, or one in `$and`, `$or`, `$nor`.
    Root,
    /// Inside a field's document (`{total: {…`).
    Field,
    /// In `$elemMatch`: fields of the elements, or operators.
    Both,
    /// In the array of `$and`, `$or`, `$nor`.
    Logical,
}

/// What a key position takes: the collection's fields, and words.
struct Takes {
    fields: bool,
    words: Vec<Suggestion>,
}

fn takes(fields: bool, list: &[&str], label: &'static str) -> Option<Takes> {
    Some(Takes {
        fields,
        words: words(list, label, false),
    })
}

/// A key position in a filter whose outermost document is `frames[0]`.
fn query(frames: &[Frame]) -> Option<Takes> {
    if frames.first()?.kind != '{' {
        return None;
    }
    let mut state = Query::Root;
    for f in &frames[1..] {
        let key = f.key.as_deref();
        state = match (state, f.kind, key) {
            (Query::Root | Query::Both, '[', Some("$and" | "$or" | "$nor")) => Query::Logical,
            (Query::Logical, '{', None) => Query::Root,
            (Query::Root | Query::Both, '{', Some("$elemMatch")) => Query::Both,
            (Query::Root | Query::Both, '{', Some(k)) if !k.starts_with('$') => Query::Field,
            (Query::Field, '{', Some("$not")) => Query::Field,
            (Query::Field, '{', Some("$elemMatch")) => Query::Both,
            _ => return None,
        };
    }
    match state {
        Query::Root => takes(true, TOP_OPERATORS, "op"),
        Query::Field => takes(false, FIELD_OPERATORS, "op"),
        Query::Both => takes(true, FIELD_OPERATORS, "op"),
        Query::Logical => None,
    }
}

/// A key position in a pipeline whose array is `frames[0]`; `fields`:
/// whether the collection's fields are known here (not in a `$lookup`'s
/// pipeline, which reads another collection).
fn pipeline(frames: &[Frame], fields: bool) -> Option<Takes> {
    if frames.first()?.kind != '[' || frames.len() < 2 || frames[1].kind != '{' {
        return None;
    }
    if frames.len() == 2 {
        return takes(false, STAGES, "stage");
    }
    let stage = frames[2].key.as_deref()?;
    let inner = &frames[2..];
    let top = frames.len() == 3 && frames[2].kind == '{';
    match stage {
        "$match" => query(inner).map(|t| Takes {
            fields: t.fields && fields,
            ..t
        }),
        "$group" if top => takes(false, &["_id"], "field"),
        "$group"
            if frames.len() == 4
                && frames[3].kind == '{'
                && frames[3].key.as_deref() != Some("_id") =>
        {
            takes(false, ACCUMULATORS, "acc")
        }
        "$sort" | "$project" | "$addFields" | "$set" if top => takes(fields, &[], ""),
        "$facet" if frames.len() >= 4 && frames[3].kind == '[' => pipeline(&frames[3..], fields),
        "$lookup" if top => takes(false, LOOKUP, "key"),
        "$unionWith" if top => takes(false, UNION_WITH, "key"),
        "$lookup" | "$unionWith"
            if frames.len() >= 4
                && frames[3].kind == '['
                && frames[3].key.as_deref() == Some("pipeline") =>
        {
            pipeline(&frames[3..], false)
        }
        _ => None,
    }
}

impl crate::complete::Completer for Complete {
    fn place(&self, before: &str) -> Option<Place> {
        place(before)
    }
}

fn place(before: &str) -> Option<Place> {
    // The statement the cursor is in: one that reaches it, else a new one.
    let start = split(before)
        .last()
        .filter(|s| s.end >= before.len())
        .map_or(before.len(), |s| s.range.start);
    let text = &before[start..];
    let lexemes = lex(text);
    // What is typed: a name, or a string still open.
    let (prefix, quote, code_end) = match lexemes.last() {
        Some(l) if l.range.end == text.len() => {
            let s = &text[l.range.clone()];
            match l.kind {
                Lex::Word => (s, None, l.range.start),
                Lex::Str => {
                    let q = s.chars().next()?;
                    if (s.len() >= 2 && s.ends_with(q)) || s.contains('\\') || q == '`' {
                        return None;
                    }
                    (s, Some(q), l.range.start)
                }
                Lex::Space | Lex::Punct => ("", None, text.len()),
                Lex::Comment | Lex::Regex | Lex::Number => return None,
            }
        }
        _ => ("", None, text.len()),
    };
    let typed = if quote.is_some() {
        &prefix[1..]
    } else {
        prefix
    };
    let code = Code::new(&text[..code_end]);
    let n = code.items.len();
    let form = |plain: Form| quote.map_or(plain, Form::Quoted);
    if quote.is_none() && n == 1 {
        match code.word(0) {
            Some("show") => {
                return Some(Place::new(
                    prefix,
                    None,
                    words(SHOW, "kw", false),
                    Form::Bare,
                ));
            }
            Some("use") => {
                return Some(Place::new(
                    prefix,
                    Some(Wanted::Databases),
                    Vec::new(),
                    Form::Bare,
                ));
            }
            _ => {}
        }
    }
    if code.word(0) != Some("db") {
        return None;
    }
    let mut segs: Vec<Seg> = Vec::new();
    let mut i = 1;
    loop {
        if i >= n || !code.is(i, ".") {
            return None;
        }
        if i + 1 == n {
            return if quote.is_none() {
                member(&code, &segs, prefix)
            } else {
                None
            };
        }
        let name = code.word(i + 1)?;
        if code.is(i + 2, "(") {
            match code.closing(i + 2) {
                Some(end) => {
                    segs.push(Seg::Call(name, i + 3..end - 1));
                    i = end;
                }
                None => return inside(&code, &segs, name, i + 3, prefix, typed, form),
            }
        } else {
            segs.push(Seg::Name(name));
            i += 2;
        }
    }
}

/// After a `.` of `db.…`.
fn member(code: &Code, segs: &[Seg], prefix: &str) -> Option<Place> {
    let (database, collection, k) = target(code, segs)?;
    if collection.is_none() {
        // `db.`, `db.getSiblingDB("…").`.
        let methods: Vec<&str> = DATABASE_METHODS
            .iter()
            .copied()
            .filter(|m| database.is_none() || *m != "getSiblingDB")
            .collect();
        return Some(Place::new(
            prefix,
            Some(Wanted::Collections { database }),
            words(&methods, "fn", true),
            Form::Collection,
        ));
    }
    let list: &[&str] = match segs.get(k) {
        None => READ_METHODS,
        Some(Seg::Call("find", _)) => CURSOR_METHODS,
        Some(Seg::Call("aggregate", _)) => AGGREGATE_CURSOR_METHODS,
        Some(Seg::Call(m, _)) if EXPLAINED_METHODS.contains(m) => &["explain"],
        _ => return None,
    };
    // What follows a cursor's methods is another of them, nothing else.
    if segs[k..]
        .iter()
        .skip(1)
        .any(|s| !matches!(s, Seg::Call(..)))
    {
        return None;
    }
    Some(Place::new(
        prefix,
        None,
        words(list, "fn", true),
        Form::Bare,
    ))
}

/// Inside the arguments (from item `args`) of the call `name` after
/// `segs`, not closed yet.
fn inside(
    code: &Code,
    segs: &[Seg],
    name: &str,
    args: usize,
    prefix: &str,
    typed: &str,
    form: impl Fn(Form) -> Form,
) -> Option<Place> {
    let quoted = matches!(form(Form::Bare), Form::Quoted(_));
    let n = code.items.len();
    // `getSiblingDB("…`, `getCollection("…`: names as strings.
    if quoted && args == n {
        let (database, collection, k) = target(code, segs)?;
        if collection.is_none() && k == segs.len() {
            let wanted = match name {
                "getSiblingDB" if database.is_none() => Wanted::Databases,
                "getCollection" => Wanted::Collections { database },
                _ => return None,
            };
            return Some(Place::new(
                prefix,
                Some(wanted),
                Vec::new(),
                form(Form::Bare),
            ));
        }
    }
    let (database, collection, k) = target(code, segs)?;
    let collection = collection?;
    // The containers open at the cursor, and which argument it is in.
    let mut frames: Vec<Frame> = Vec::new();
    let mut arg = 0usize;
    for j in args..n {
        let (kind, t) = code.items[j];
        if kind != Lex::Punct {
            continue;
        }
        match t {
            "{" | "[" | "(" => {
                let key = match frames.last() {
                    Some(f) if f.kind == '{' && !f.expect_key => f.last_key.clone(),
                    _ => None,
                };
                frames.push(Frame {
                    kind: t.chars().next().unwrap_or('('),
                    key,
                    expect_key: true,
                    last_key: None,
                });
            }
            "}" | "]" | ")" => {
                frames.pop()?;
            }
            "," => match frames.last_mut() {
                None => arg += 1,
                Some(f) => f.expect_key = true,
            },
            ":" => {
                if let Some(f) = frames.last_mut() {
                    f.expect_key = false;
                    f.last_key = j.checked_sub(1).and_then(|p| code.key(p));
                }
            }
            _ => {}
        }
    }
    if typed.is_empty() {
        return None;
    }
    let wanted = Wanted::Fields {
        database,
        collection,
    };
    // `distinct("…`: a field's name.
    if frames.is_empty() {
        return (quoted && name == "distinct" && arg == 0 && k == segs.len())
            .then(|| Place::new(prefix, Some(wanted), Vec::new(), form(Form::Bare)));
    }
    let top = frames.last()?;
    if top.kind != '{' || !top.expect_key {
        return None;
    }
    let after_find = matches!(segs.get(k), Some(Seg::Call("find", _)));
    let t = if k == segs.len() {
        match (name, arg) {
            ("find" | "findOne" | "countDocuments", 0) | ("distinct", 1) => query(&frames)?,
            ("find" | "findOne", 1) if frames.len() == 1 => takes(true, &[], "")?,
            ("aggregate", 0) => pipeline(&frames, true)?,
            _ => return None,
        }
    } else if after_find
        && matches!(name, "sort" | "projection" | "hint" | "min" | "max")
        && arg == 0
        && frames.len() == 1
    {
        takes(true, &[], "")?
    } else {
        return None;
    };
    Some(Place::new(
        prefix,
        t.fields.then_some(wanted),
        t.words,
        form(Form::Key),
    ))
}

#[cfg(test)]
mod tests {
    use crate::catalog::ObjectKind;
    use crate::complete::{Completer, Known, Wanted};

    fn known() -> Vec<Known> {
        let k = |name: &str, kind| Known {
            name: name.to_owned(),
            kind,
        };
        vec![
            k("_id", ObjectKind::Column),
            k("customer", ObjectKind::Column),
            k("customer.name", ObjectKind::Column),
            k("status", ObjectKind::Column),
            k("total", ObjectKind::Column),
        ]
    }

    /// The suggestions at the end of `text`, with `names` from the
    /// catalog; and what it wanted from it.
    fn at(text: &str, names: &[Known]) -> (Vec<String>, Option<Wanted>) {
        match super::Complete.place(text) {
            None => (Vec::new(), None),
            Some(p) => (
                p.suggestions(names).into_iter().map(|s| s.text).collect(),
                p.wanted,
            ),
        }
    }

    fn texts(text: &str) -> Vec<String> {
        at(text, &known()).0
    }

    #[test]
    fn helpers() {
        assert_eq!(texts("show "), ["dbs", "collections"]);
        assert_eq!(texts("show c"), ["collections"]);
        let dbs = [Known {
            name: "shop".into(),
            kind: ObjectKind::Database,
        }];
        assert_eq!(
            at("use s", &dbs),
            (vec!["shop".into()], Some(Wanted::Databases))
        );
        assert!(texts("use shop x").is_empty());
    }

    #[test]
    fn collections_and_database_methods() {
        let colls = [
            Known {
                name: "orders".into(),
                kind: ObjectKind::Collection,
            },
            Known {
                name: "order events".into(),
                kind: ObjectKind::Collection,
            },
        ];
        let (t, w) = at("db.", &colls);
        assert_eq!(
            t,
            [
                "orders",
                "getCollection(\"order events\")",
                "getCollection(",
                "getSiblingDB(",
                "runCommand(",
                "adminCommand("
            ]
        );
        assert_eq!(w, Some(Wanted::Collections { database: None }));
        let (t, w) = at("db.getSiblingDB('crm').o", &colls);
        assert_eq!(t, ["orders", "getCollection(\"order events\")"]);
        assert_eq!(
            w,
            Some(Wanted::Collections {
                database: Some("crm".into())
            })
        );
        // In a string: the name as a string.
        assert_eq!(
            at("db.getCollection(\"order", &colls).0,
            ["\"orders\"", "\"order events\""]
        );
        // A statement after another, on the next line.
        assert_eq!(
            at("show dbs\ndb.or", &colls).0,
            ["orders", "getCollection(\"order events\")"]
        );
    }

    #[test]
    fn methods() {
        let t = texts("db.orders.");
        let expected: Vec<String> = super::READ_METHODS
            .iter()
            .map(|m| format!("{m}("))
            .collect();
        assert_eq!(t, expected);
        assert_eq!(texts("db.orders.count"), ["countDocuments("]);
        assert_eq!(texts("db.getCollection('a b').fi"), ["find(", "findOne("]);
        let t = texts("db.orders.find({status: 'open'}).");
        assert_eq!(t.len(), super::CURSOR_METHODS.len());
        assert_eq!(texts("db.orders.find().sort({a: 1}).li"), ["limit("]);
        assert_eq!(
            texts("db.orders.aggregate([])."),
            [
                "batchSize(",
                "maxTimeMS(",
                "explain(",
                "toArray(",
                "pretty("
            ]
        );
        assert_eq!(texts("db.orders.distinct('status')."), ["explain("]);
        assert!(texts("db.orders.getIndexes().").is_empty());
    }

    #[test]
    fn filters() {
        // Fields, then the operators of a filter's top.
        assert_eq!(texts("db.orders.find({s"), ["status"]);
        assert_eq!(
            texts("db.orders.find({c"),
            ["customer", "\"customer.name\""]
        );
        assert_eq!(texts("db.orders.find({$c"), ["$comment"]);
        assert_eq!(texts("db.orders.find({status: 'open', $o"), ["$or"]);
        assert_eq!(
            texts("db.orders.find({total: {$g"),
            ["$gt", "$gte", "$geoWithin", "$geoIntersects"]
        );
        assert_eq!(texts("db.orders.find({total: {$gt: 5, $l"), ["$lt", "$lte"]);
        assert_eq!(texts("db.orders.find({$or: [{st"), ["status"]);
        assert_eq!(texts("db.orders.countDocuments({to"), ["total"]);
        assert_eq!(texts("db.orders.find({status: {$not: {$r"), ["$regex"]);
        assert_eq!(texts("db.orders.find({items: {$elemMatch: {st"), ["status"]);
        // A quoted key: written whole.
        assert_eq!(texts("db.orders.find({\"customer."), ["\"customer.name\""]);
        // Projection, sort: fields only; distinct's field as a string.
        assert_eq!(texts("db.orders.find({}, {to"), ["total"]);
        assert_eq!(texts("db.orders.find({}).sort({to"), ["total"]);
        assert_eq!(texts("db.orders.distinct('st"), ["'status'"]);
        let (_, w) = at("db.getSiblingDB('crm').orders.find({s", &known());
        assert_eq!(
            w,
            Some(Wanted::Fields {
                database: Some("crm".into()),
                collection: "orders".into()
            })
        );
    }

    #[test]
    fn nothing_where_a_value_goes() {
        for text in [
            "db.orders.find({status: o",
            "db.orders.find({status: 'o",
            "db.orders.find({",
            "db.orders.find({status: 1, ",
            "db.orders.find({$expr: {$e",
            "db.orders.find({total: {$in: [1",
            "db.orders.find({}) // c",
            "db.orders.find(/* s",
            "db.orders.insertOne({s",
            "select * from t where s",
            "db.orders.find({}, {}, {s",
        ] {
            assert!(texts(text).is_empty(), "{text}: {:?}", texts(text));
        }
    }

    #[test]
    fn pipelines() {
        assert_eq!(texts("db.orders.aggregate([{$ma"), ["$match"]);
        assert_eq!(
            texts("db.orders.aggregate([{$match: {}}, {$gr"),
            ["$group", "$graphLookup"]
        );
        assert_eq!(texts("db.orders.aggregate([{$match: {st"), ["status"]);
        assert_eq!(
            texts("db.orders.aggregate([{$match: {total: {$lt"),
            ["$lt", "$lte"]
        );
        assert_eq!(texts("db.orders.aggregate([{$group: {_"), ["_id"]);
        assert_eq!(
            texts("db.orders.aggregate([{$group: {_id: '$status', n: {$su"),
            ["$sum"]
        );
        assert_eq!(texts("db.orders.aggregate([{$sort: {to"), ["total"]);
        assert_eq!(
            texts("db.orders.aggregate([{$facet: {a: [{$cou"),
            ["$count"]
        );
        assert_eq!(
            texts("db.orders.aggregate([{$lookup: {fo"),
            ["foreignField"]
        );
        assert_eq!(
            texts("db.orders.aggregate([{$lookup: {from: 'c', pipeline: [{$match: {s"),
            Vec::<String>::new()
        );
        assert_eq!(
            texts("db.orders.aggregate([{$lookup: {from: 'c', pipeline: [{$li"),
            ["$limit"]
        );
        assert!(texts("db.orders.aggregate([{$o").is_empty(), "$out writes");
    }

    /// No SQL keyword is ever offered, and arbitrary text never panics.
    #[test]
    fn arbitrary_text() {
        let pieces = [
            "db",
            ".",
            "orders",
            "find",
            "(",
            ")",
            "{",
            "}",
            "[",
            "]",
            ":",
            ",",
            "'",
            "\"",
            "$",
            "s",
            " ",
            "\n",
            "/",
            "*",
            "é",
            "\\",
            "`",
            ";",
            "aggregate",
            "$group",
            "show",
            "use",
        ];
        let mut seed: u64 = 7;
        for _ in 0..20_000 {
            let mut text = String::new();
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            for k in 0..(seed % 14) {
                let r = seed.rotate_left((k * 5) as u32);
                text.push_str(pieces[(r % pieces.len() as u64) as usize]);
            }
            for s in texts(&text) {
                assert!(!s.eq_ignore_ascii_case("select"), "{text}");
            }
        }
    }
}
