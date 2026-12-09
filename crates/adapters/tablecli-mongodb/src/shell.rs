//! Statements in the shell's syntax, read into the command they run, on
//! top of [`crate::parse`] (values) and without JavaScript.
//!
//! What is read: `db.<collection>.<method>(…)` with the methods that read
//! (`find`, `findOne`, `aggregate`, `countDocuments`,
//! `estimatedDocumentCount`, `distinct`, `getIndexes`, `stats`), `find`
//! followed by the cursor methods that are a field of the `find` command
//! (`sort`, `limit`, `skip`, `projection`, `hint`, `collation`,
//! `maxTimeMS`, `batchSize`, `comment`, `allowDiskUse`, `min`, `max`,
//! `returnKey`, `showRecordId`, `noCursorTimeout`, `readConcern`), by
//! `explain` or `count`, `aggregate` by `batchSize`, `maxTimeMS` or
//! `explain` (core's `CURSOR_METHODS` and `AGGREGATE_CURSOR_METHODS`);
//! `db.getCollection("…")`,`db.getSiblingDB("…")`,
//! `db.runCommand({…})`, `db.adminCommand({…})`, `db.aggregate([…])`;
//! `show dbs`, `show collections`, `use <database>`; and a command
//! document (`{find: "orders"}`). Habits of the shell that change
//! nothing are taken: `.toArray()` and `.pretty()` after a cursor, and
//! `find`'s second argument as its projection.
//!
//! A method that writes is recognised and refused: this version reads
//! only. Anything else is an error where it starts, with its line and
//! column, that says what is read and that `mongosh` runs JavaScript.

use mongodb::bson::{Bson, Document, doc};
use tablecli_core::mongo::{AGGREGATE_CURSOR_METHODS, CURSOR_METHODS, READ_METHODS, WRITE_METHODS};

use crate::parse::{ParseError, Parser, integer_arg, is_ident_start};

/// What the shell's syntax reads, said in errors.
const WHAT_IS_READ: &str = "what is read here: db.<collection>.find(…), findOne, aggregate, \
     countDocuments, estimatedDocumentCount, distinct, getIndexes and stats; db.getCollection(\"…\"), \
     db.getSiblingDB(\"…\"), db.runCommand({…}), db.adminCommand({…}); show dbs, show collections, \
     use <database>; a command document ({find: \"orders\"}). JavaScript (variables, functions, \
     loops) runs in mongosh";

/// The methods `explain` is read before or after: those whose command the
/// server's `explain` takes (`find`, `aggregate`, `count`, `distinct`).
const EXPLAINED: &[&str] = &[
    "find",
    "findOne",
    "aggregate",
    "countDocuments",
    "estimatedDocumentCount",
    "distinct",
];

const EXPLAIN_BEFORE: &str = "explain() is read before find(…), findOne(…), aggregate([…]), \
     countDocuments(…), estimatedDocumentCount() or distinct(…)";

/// A statement, read.
#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    /// `use <database>`: later statements run there.
    Use(String),
    /// A command to run.
    Run(Run),
}

/// A command to run, where, and how its reply becomes rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Where it runs: `None` for the connection's database (or the one a
    /// `$db` field of the command names).
    pub database: Option<String>,
    pub command: Document,
    pub shape: Shape,
}

/// How a command's reply becomes rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// A cursor's documents, or else the reply as one row.
    Reply,
    /// One row, one column `count`: the reply's `n`, or the `n` of a
    /// cursor's first document (0 without one).
    Count,
    /// One row per value of the reply's `values`, in a column named so.
    Values { column: String },
    /// One row per document of the reply's array `field`.
    Array { field: &'static str },
}

impl Run {
    fn statement(database: Option<String>, command: Document, shape: Shape) -> Statement {
        Statement::Run(Self {
            database,
            command,
            shape,
        })
    }
}

/// Reads one statement (a `;` and comments may follow it).
pub fn parse(src: &str) -> Result<Statement, ParseError> {
    let mut p = Parser::new(src);
    p.skip_space()?;
    match p.peek() {
        None => Err(p.error_here("nothing to run")),
        Some('{') => {
            let command = crate::parse::parse_document(src)?;
            Ok(Run::statement(None, command, Shape::Reply))
        }
        Some(c) if is_ident_start(c) => {
            let at = p.pos();
            let word = p.ident();
            match word {
                "db" => chain(&mut p),
                "show" => show(&mut p),
                "use" => use_database(&mut p),
                _ => Err(p.error_at(at, format!("`{word}` isn't read here; {WHAT_IS_READ}"))),
            }
        }
        Some(c) => Err(p.error_here(format!("`{c}` doesn't start a statement; {WHAT_IS_READ}"))),
    }
}

/// `show dbs`, `show collections`.
fn show(p: &mut Parser) -> Result<Statement, ParseError> {
    p.skip_space()?;
    let at = p.pos();
    let what = p.ident();
    let statement = match what {
        "dbs" | "databases" => Run::statement(
            Some("admin".into()),
            doc! {"listDatabases": 1, "nameOnly": false},
            Shape::Array { field: "databases" },
        ),
        "collections" | "tables" => Run::statement(
            None,
            doc! {"listCollections": 1, "nameOnly": true, "authorizedCollections": true},
            Shape::Reply,
        ),
        "" => return Err(p.error_at(at, "expected what to show: dbs or collections")),
        other => {
            return Err(p.error_at(
                at,
                format!("`show {other}` isn't read here (show dbs and show collections are)"),
            ));
        }
    };
    p.finish()?;
    Ok(statement)
}

/// Characters a database's name can't have.
const NOT_IN_NAMES: &[char] = &['/', '\\', '.', ' ', '"', '$', '*', '<', '>', ':', '|', '?'];

/// `use <database>`: the rest of the statement, one name.
fn use_database(p: &mut Parser) -> Result<Statement, ParseError> {
    p.skip_space()?;
    let at = p.pos();
    let rest = p.source().get(at..).unwrap_or("");
    let len = rest
        .find(|c: char| c.is_whitespace() || c == ';')
        .unwrap_or(rest.len());
    let name = &rest[..len];
    if name.is_empty() {
        return Err(p.error_at(at, "expected a database's name after `use`"));
    }
    if let Some(bad) = name.chars().find(|c| NOT_IN_NAMES.contains(c)) {
        return Err(p.error_at(
            at,
            format!("`{name}` isn't a database's name (`{bad}` can't be in one)"),
        ));
    }
    p.seek(at + len);
    p.finish()?;
    Ok(Statement::Use(name.to_owned()))
}

/// A method call read: its name, where it starts, its arguments.
struct Call<'a> {
    name: &'a str,
    at: usize,
    args: Vec<Bson>,
}

/// Says whether a method named so (at that offset) is read where it is
/// called: `None` if it is, else the error. Asked before its arguments
/// are read, so that a call that isn't read is named for itself, not for
/// something in its arguments.
type Check<'c> = &'c dyn Fn(&Parser, &str, usize) -> Option<ParseError>;

/// A part of a chain: a name, where it starts, and the arguments if it
/// is called.
type Part<'a> = (&'a str, usize, Option<Vec<Bson>>);

/// The next `.name(…)` or `.name`, if a `.` comes next (`Ok(None)` at the
/// end of the chain); a call's name goes through `check` first.
fn next_part<'a>(p: &mut Parser<'a>, check: Check) -> Result<Option<Part<'a>>, ParseError> {
    p.skip_space()?;
    if !p.eat('.') {
        return Ok(None);
    }
    p.skip_space()?;
    let at = p.pos();
    if !p.peek().is_some_and(is_ident_start) {
        return Err(p.error_here("expected a name after `.`"));
    }
    let name = p.ident();
    p.skip_space()?;
    if p.eat('(') {
        if let Some(e) = check(p, name, at) {
            return Err(e);
        }
        let args = p.arguments()?;
        Ok(Some((name, at, Some(args))))
    } else {
        Ok(Some((name, at, None)))
    }
}

/// `db.…`, after `db`.
fn chain(p: &mut Parser) -> Result<Statement, ParseError> {
    let mut database: Option<String> = None;
    let mut collection: Option<String> = None;
    loop {
        let in_collection = collection.is_some();
        let check = |p: &Parser, name: &str, at: usize| {
            if WRITE_METHODS.contains(&name) {
                Some(refused(p, name, at))
            } else if in_collection {
                (!READ_METHODS.contains(&name) && name != "explain")
                    .then(|| p.error_at(at, format!("`{name}` isn't read here; {WHAT_IS_READ}")))
            } else {
                (!matches!(
                    name,
                    "getSiblingDB" | "getCollection" | "runCommand" | "adminCommand" | "aggregate"
                ))
                .then(|| p.error_at(at, format!("`db.{name}` isn't read here; {WHAT_IS_READ}")))
            }
        };
        let Some((name, at, args)) = next_part(p, &check)? else {
            return Err(if collection.is_some() {
                p.error_here("expected a method after the collection: .find(…), .aggregate([…]), …")
            } else if p.at_end() || p.peek() == Some(';') {
                p.error_here("expected a collection or a method after `db`")
            } else {
                p.error_here(format!("expected `.`; {WHAT_IS_READ}"))
            });
        };
        let Some(args) = args else {
            // A part of the collection's name (`db.system.profile`).
            match &mut collection {
                Some(c) => {
                    c.push('.');
                    c.push_str(name);
                }
                None => collection = Some(name.to_owned()),
            }
            continue;
        };
        let call = Call { name, at, args };
        if let Some(coll) = collection {
            return method(p, database, Bson::String(coll), call);
        }
        match name {
            "getSiblingDB" if database.is_none() => {
                database = Some(name_argument(p, &call, "a database")?);
            }
            "getCollection" => collection = Some(name_argument(p, &call, "a collection")?),
            "runCommand" | "adminCommand" => {
                let [Bson::Document(command)] = call.args.as_slice() else {
                    return Err(p.error_at(at, format!("{name}(…) takes one command document")));
                };
                let command = command.clone();
                p.finish()?;
                let database = if name == "adminCommand" {
                    Some("admin".into())
                } else {
                    database
                };
                return Ok(Run::statement(database, command, Shape::Reply));
            }
            // A database's own pipeline (`$currentOp`, `$documents`).
            "aggregate" => return method(p, database, Bson::Int32(1), call),
            _ => {
                return Err(p.error_at(at, format!("`db.{name}` isn't read here; {WHAT_IS_READ}")));
            }
        }
    }
}

/// The name `call` takes as its one argument.
fn name_argument(p: &Parser, call: &Call, what: &str) -> Result<String, ParseError> {
    match call.args.as_slice() {
        [Bson::String(s)] if !s.is_empty() => Ok(s.clone()),
        _ => Err(p.error_at(
            call.at,
            format!("{}(…) takes the name of {what}, a string", call.name),
        )),
    }
}

fn refused(p: &Parser, name: &str, at: usize) -> ParseError {
    p.error_at(
        at,
        format!(
            "`{name}` writes, and this version of tablecli reads only; db.runCommand({{…}}) runs \
             the server's commands (insert, update, delete, …), behind the same guards as SQL"
        ),
    )
}

/// A document argument (`None`, `null` or absent: `None`).
fn document_arg(
    p: &Parser,
    call: &Call,
    i: usize,
    what: &str,
) -> Result<Option<Document>, ParseError> {
    match call.args.get(i) {
        None | Some(Bson::Null) => Ok(None),
        Some(Bson::Document(d)) => Ok(Some(d.clone())),
        Some(_) => Err(p.error_at(call.at, format!("{}(…): {what} is a document", call.name))),
    }
}

/// A whole number argument, at least `min`.
fn number_arg(p: &Parser, call: &Call, min: i64) -> Result<i64, ParseError> {
    match (call.args.len(), integer_arg(&call.args, 0)) {
        (1, Some(n)) if n >= min => Ok(n),
        _ => Err(p.error_at(
            call.at,
            format!(
                "{}(…) takes a whole number{}",
                call.name,
                if min >= 0 { " (0 or more)" } else { "" }
            ),
        )),
    }
}

fn at_most(p: &Parser, call: &Call, n: usize) -> Result<(), ParseError> {
    if call.args.len() > n {
        return Err(p.error_at(
            call.at,
            format!(
                "{}(…) takes at most {n} argument(s), not {}",
                call.name,
                call.args.len()
            ),
        ));
    }
    Ok(())
}

/// What `explain(…)`'s argument asks: `queryPlanner` (none),
/// `executionStats`, `allPlansExecution` (or `true`).
fn verbosity(p: &Parser, call: &Call) -> Result<String, ParseError> {
    match call.args.as_slice() {
        [] | [Bson::Boolean(false)] => Ok("queryPlanner".into()),
        [Bson::Boolean(true)] => Ok("allPlansExecution".into()),
        [Bson::String(v)]
            if matches!(
                v.as_str(),
                "queryPlanner" | "executionStats" | "allPlansExecution"
            ) =>
        {
            Ok(v.clone())
        }
        _ => Err(p.error_at(
            call.at,
            "explain(…) takes queryPlanner, executionStats or allPlansExecution",
        )),
    }
}

/// Copies the fields of `options` into `cmd`.
fn merge(cmd: &mut Document, options: Option<Document>) {
    for (k, v) in options.into_iter().flatten() {
        cmd.insert(k, v);
    }
}

/// A collection's method (or a database's `aggregate`, on `1`), and what
/// follows it.
fn method<'a>(
    p: &mut Parser<'a>,
    database: Option<String>,
    collection: Bson,
    mut call: Call<'a>,
) -> Result<Statement, ParseError> {
    let mut explain: Option<String> = None;
    if call.name == "explain" {
        // `db.orders.explain("executionStats").find(…)`.
        explain = Some(verbosity(p, &call)?);
        let check = |p: &Parser, name: &str, at: usize| {
            (!EXPLAINED.contains(&name)).then(|| p.error_at(at, EXPLAIN_BEFORE))
        };
        let next = next_part(p, &check)?;
        let Some((name, at, Some(args))) = next else {
            return Err(p.error_here("expected the method explained: .find(…) or .aggregate([…])"));
        };
        call = Call { name, at, args };
        if !EXPLAINED.contains(&name) {
            return Err(p.error_at(at, EXPLAIN_BEFORE));
        }
    }
    if WRITE_METHODS.contains(&call.name) {
        return Err(refused(p, call.name, call.at));
    }
    if !READ_METHODS.contains(&call.name) {
        return Err(p.error_at(
            call.at,
            format!("`{}` isn't read here; {WHAT_IS_READ}", call.name),
        ));
    }
    let statement = match call.name {
        "find" => find(p, database, collection, &call, explain)?,
        "aggregate" => aggregate(p, database, collection, &call, explain)?,
        _ => {
            let (command, shape) = simple(p, collection, &call)?;
            // Nothing follows these but `.pretty()`, which changes nothing,
            // and `.explain(…)` after those that have a plan.
            let after = call.name;
            let explained = EXPLAINED.contains(&after);
            let nothing = |p: &Parser, at: usize| {
                p.error_at(at, format!("nothing is read after {after}(…) here"))
            };
            let check = |p: &Parser, name: &str, at: usize| {
                (name != "pretty" && !(explained && name == "explain")).then(|| nothing(p, at))
            };
            while let Some((name, at, args)) = next_part(p, &check)? {
                let Some(args) = args else {
                    return Err(nothing(p, at));
                };
                let m = Call { name, at, args };
                match name {
                    "explain" if explain.is_none() => explain = Some(verbosity(p, &m)?),
                    "pretty" if m.args.is_empty() => {}
                    _ => return Err(nothing(p, at)),
                }
            }
            match explain {
                Some(verbosity) => Run::statement(
                    database,
                    doc! {"explain": command, "verbosity": verbosity},
                    Shape::Reply,
                ),
                None => Run::statement(database, command, shape),
            }
        }
    };
    p.finish()?;
    Ok(statement)
}

/// The methods without a cursor after them.
fn simple(p: &Parser, collection: Bson, call: &Call) -> Result<(Document, Shape), ParseError> {
    Ok(match call.name {
        "findOne" => {
            at_most(p, call, 3)?;
            let mut cmd = doc! {"find": collection};
            cmd.insert(
                "filter",
                document_arg(p, call, 0, "the filter")?.unwrap_or_default(),
            );
            if let Some(projection) = document_arg(p, call, 1, "the projection")? {
                cmd.insert("projection", projection);
            }
            merge(&mut cmd, document_arg(p, call, 2, "the options")?);
            cmd.insert("limit", 1);
            cmd.insert("singleBatch", true);
            (cmd, Shape::Reply)
        }
        "countDocuments" => {
            at_most(p, call, 2)?;
            let filter = document_arg(p, call, 0, "the filter")?.unwrap_or_default();
            let mut pipeline = vec![Bson::Document(doc! {"$match": filter})];
            let mut cmd = doc! {"aggregate": collection};
            for (k, v) in document_arg(p, call, 1, "the options")?.unwrap_or_default() {
                match k.as_str() {
                    "skip" => pipeline.push(Bson::Document(doc! {"$skip": v})),
                    "limit" => pipeline.push(Bson::Document(doc! {"$limit": v})),
                    _ => {
                        cmd.insert(k, v);
                    }
                }
            }
            pipeline.push(Bson::Document(
                doc! {"$group": {"_id": 1, "n": {"$sum": 1}}},
            ));
            cmd.insert("pipeline", pipeline);
            cmd.insert("cursor", Document::new());
            (cmd, Shape::Count)
        }
        "estimatedDocumentCount" => {
            at_most(p, call, 1)?;
            let mut cmd = doc! {"count": collection};
            merge(&mut cmd, document_arg(p, call, 0, "the options")?);
            (cmd, Shape::Count)
        }
        "distinct" => {
            at_most(p, call, 3)?;
            let Some(Bson::String(field)) = call.args.first() else {
                return Err(p.error_at(call.at, "distinct(…) takes a field's name first"));
            };
            let mut cmd = doc! {"distinct": collection, "key": field.as_str()};
            if let Some(query) = document_arg(p, call, 1, "the filter")? {
                cmd.insert("query", query);
            }
            merge(&mut cmd, document_arg(p, call, 2, "the options")?);
            (
                cmd,
                Shape::Values {
                    column: field.clone(),
                },
            )
        }
        "getIndexes" => {
            at_most(p, call, 0)?;
            (doc! {"listIndexes": collection}, Shape::Reply)
        }
        "stats" => {
            at_most(p, call, 1)?;
            let mut cmd = doc! {"collStats": collection};
            match call.args.first() {
                None => {}
                Some(Bson::Document(d)) => merge(&mut cmd, Some(d.clone())),
                Some(_) => match integer_arg(&call.args, 0) {
                    Some(scale) if scale > 0 => {
                        cmd.insert("scale", scale);
                    }
                    _ => {
                        return Err(p.error_at(
                            call.at,
                            "stats(…) takes a scale (1024 for KiB) or {scale: …}",
                        ));
                    }
                },
            }
            (cmd, Shape::Reply)
        }
        // `READ_METHODS` lists only the methods above, `find` and
        // `aggregate`.
        other => return Err(p.error_at(call.at, format!("`{other}` isn't read here"))),
    })
}

/// The error for a method that isn't read after `after(…)`: which are.
fn not_after(p: &Parser, name: &str, at: usize, after: &str, read: &[&str]) -> ParseError {
    let hint = if after == "aggregate" {
        "; a sort or a limit is a stage of the pipeline"
    } else {
        "; JavaScript runs in mongosh"
    };
    p.error_at(
        at,
        format!(
            "`{name}` isn't read after {after}(…) here ({} are){hint}",
            read.join(", ")
        ),
    )
}

/// `find(filter, projection, options)` and what follows it.
fn find(
    p: &mut Parser,
    database: Option<String>,
    collection: Bson,
    call: &Call,
    mut explain: Option<String>,
) -> Result<Statement, ParseError> {
    at_most(p, call, 3)?;
    let mut cmd = doc! {"find": collection.clone()};
    let filter = document_arg(p, call, 0, "the filter")?.unwrap_or_default();
    cmd.insert("filter", filter.clone());
    if let Some(projection) = document_arg(p, call, 1, "the projection")? {
        cmd.insert("projection", projection);
    }
    merge(&mut cmd, document_arg(p, call, 2, "the options")?);
    // `count(…)`: the documents the filter matches, as the shell counts
    // them (without skip and limit, unless asked).
    let mut count: Option<bool> = None;
    let check = |p: &Parser, name: &str, at: usize| {
        (!CURSOR_METHODS.contains(&name)).then(|| not_after(p, name, at, "find", CURSOR_METHODS))
    };
    while let Some((name, at, args)) = next_part(p, &check)? {
        let Some(args) = args else {
            return Err(p.error_at(at, format!("expected `(` after `{name}`")));
        };
        let m = Call { name, at, args };
        if explain.is_some() || count.is_some() {
            if name == "pretty" && m.args.is_empty() {
                continue;
            }
            // `find(…).count().explain()`: the count's plan.
            if name == "explain" && explain.is_none() {
                explain = Some(verbosity(p, &m)?);
                continue;
            }
            return Err(p.error_at(
                at,
                format!("nothing is read after explain() or count() here, not `{name}`"),
            ));
        }
        match name {
            "sort" | "projection" | "collation" => {
                let Some(d) = document_arg(p, &m, 0, "its argument")?.filter(|_| m.args.len() == 1)
                else {
                    return Err(p.error_at(at, format!("{name}(…) takes a document")));
                };
                cmd.insert(name, d);
            }
            "hint" => match m.args.as_slice() {
                [h @ (Bson::Document(_) | Bson::String(_))] => {
                    cmd.insert("hint", h.clone());
                }
                _ => return Err(p.error_at(at, "hint(…) takes an index's keys or its name")),
            },
            "limit" => {
                let n = number_arg(p, &m, i64::MIN)?;
                match n {
                    0 => {
                        cmd.remove("limit");
                    }
                    // The shell's negative limit: one batch of that many.
                    n if n < 0 => {
                        cmd.insert("limit", n.saturating_neg());
                        cmd.insert("singleBatch", true);
                    }
                    n => {
                        cmd.insert("limit", n);
                    }
                }
            }
            "skip" => {
                cmd.insert("skip", number_arg(p, &m, 0)?);
            }
            "maxTimeMS" => {
                cmd.insert("maxTimeMS", number_arg(p, &m, 0)?);
            }
            "explain" => explain = Some(verbosity(p, &m)?),
            "count" => match m.args.as_slice() {
                [] | [Bson::Boolean(false)] => count = Some(false),
                [Bson::Boolean(true)] => count = Some(true),
                _ => {
                    return Err(p.error_at(
                        at,
                        "count(…) takes true (count with skip and limit) or nothing",
                    ));
                }
            },
            "batchSize" => {
                cmd.insert("batchSize", number_arg(p, &m, 0)?);
            }
            "comment" => match m.args.as_slice() {
                [c] => {
                    cmd.insert("comment", c.clone());
                }
                _ => return Err(p.error_at(at, "comment(…) takes one value")),
            },
            "min" | "max" => match m.args.as_slice() {
                [Bson::Document(d)] => {
                    cmd.insert(name, d.clone());
                }
                _ => {
                    return Err(
                        p.error_at(at, format!("{name}(…) takes an index's bound, a document"))
                    );
                }
            },
            // `allowDiskUse()` is `allowDiskUse(true)`, as in the shell.
            "allowDiskUse" | "returnKey" | "showRecordId" | "noCursorTimeout" => {
                let on = match m.args.as_slice() {
                    [] => true,
                    [Bson::Boolean(b)] => *b,
                    _ => {
                        return Err(
                            p.error_at(at, format!("{name}(…) takes true, false or nothing"))
                        );
                    }
                };
                cmd.insert(name, on);
            }
            "readConcern" => match m.args.as_slice() {
                [Bson::String(level)] => {
                    cmd.insert("readConcern", doc! {"level": level.as_str()});
                }
                _ => {
                    return Err(p.error_at(
                        at,
                        "readConcern(…) takes a level: \"local\", \"majority\", …",
                    ));
                }
            },
            "toArray" | "pretty" if m.args.is_empty() => {}
            _ => return Err(not_after(p, name, at, "find", CURSOR_METHODS)),
        }
    }
    if let Some(with_skip_limit) = count {
        let mut c = doc! {"count": collection, "query": filter};
        let mut keep = vec!["hint", "collation", "maxTimeMS", "comment", "readConcern"];
        if with_skip_limit {
            keep.extend(["skip", "limit"]);
        }
        for k in keep {
            if let Some(v) = cmd.get(k) {
                c.insert(k, v.clone());
            }
        }
        if let Some(verbosity) = explain {
            return Ok(Run::statement(
                database,
                doc! {"explain": c, "verbosity": verbosity},
                Shape::Reply,
            ));
        }
        return Ok(Run::statement(database, c, Shape::Count));
    }
    if let Some(verbosity) = explain {
        return Ok(Run::statement(
            database,
            doc! {"explain": cmd, "verbosity": verbosity},
            Shape::Reply,
        ));
    }
    Ok(Run::statement(database, cmd, Shape::Reply))
}

/// `aggregate(pipeline, options)` and what follows it.
fn aggregate(
    p: &mut Parser,
    database: Option<String>,
    collection: Bson,
    call: &Call,
    mut explain: Option<String>,
) -> Result<Statement, ParseError> {
    at_most(p, call, 2)?;
    let Some(Bson::Array(pipeline)) = call.args.first() else {
        return Err(p.error_at(
            call.at,
            "aggregate(…) takes the pipeline, an array of stages",
        ));
    };
    let mut cmd = doc! {"aggregate": collection, "pipeline": pipeline.clone()};
    let mut cursor = Document::new();
    for (k, v) in document_arg(p, call, 1, "the options")?.unwrap_or_default() {
        if k == "batchSize" {
            cursor.insert(k, v);
        } else {
            cmd.insert(k, v);
        }
    }
    cmd.insert("cursor", cursor);
    let check = |p: &Parser, name: &str, at: usize| {
        (!AGGREGATE_CURSOR_METHODS.contains(&name))
            .then(|| not_after(p, name, at, "aggregate", AGGREGATE_CURSOR_METHODS))
    };
    while let Some((name, at, args)) = next_part(p, &check)? {
        let Some(args) = args else {
            return Err(p.error_at(at, format!("expected `(` after `{name}`")));
        };
        let m = Call { name, at, args };
        match name {
            "explain" if explain.is_none() => explain = Some(verbosity(p, &m)?),
            "batchSize" => {
                let n = number_arg(p, &m, 0)?;
                if let Ok(c) = cmd.get_document_mut("cursor") {
                    c.insert("batchSize", n);
                }
            }
            "maxTimeMS" => {
                cmd.insert("maxTimeMS", number_arg(p, &m, 0)?);
            }
            "toArray" | "pretty" if m.args.is_empty() => {}
            _ => {
                return Err(not_after(
                    p,
                    name,
                    at,
                    "aggregate",
                    AGGREGATE_CURSOR_METHODS,
                ));
            }
        }
    }
    if let Some(verbosity) = explain {
        return Ok(Run::statement(
            database,
            doc! {"explain": cmd, "verbosity": verbosity},
            Shape::Reply,
        ));
    }
    Ok(Run::statement(database, cmd, Shape::Reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Run {
        match parse(src) {
            Ok(Statement::Run(r)) => r,
            other => panic!("{src}: {other:?}"),
        }
    }

    fn err(src: &str) -> ParseError {
        match parse(src) {
            Err(e) => e,
            Ok(s) => panic!("{src}: read as {s:?}"),
        }
    }

    #[test]
    fn reads_find_and_its_chain() {
        let r = run(
            "db.orders.find({status: 'open'}, {total: 1})\n  .sort({at: -1})\n  .skip(5).limit(10)\n  .hint({status: 1}).collation({locale: 'fr'}).maxTimeMS(500).toArray();",
        );
        assert_eq!(r.database, None);
        assert_eq!(r.shape, Shape::Reply);
        assert_eq!(
            r.command,
            doc! {
                "find": "orders", "filter": {"status": "open"}, "projection": {"total": 1},
                "sort": {"at": -1}, "skip": 5_i64, "limit": 10_i64, "hint": {"status": 1},
                "collation": {"locale": "fr"}, "maxTimeMS": 500_i64,
            }
        );
        assert_eq!(
            run("db.orders.find()").command,
            doc! {"find": "orders", "filter": {}}
        );
        assert_eq!(
            run("db.orders.find({}).limit(-3)").command,
            doc! {"find": "orders", "filter": {}, "limit": 3_i64, "singleBatch": true}
        );
        assert_eq!(
            run("db.orders.find().limit(5).limit(0)").command,
            doc! {"find": "orders", "filter": {}}
        );
        assert_eq!(
            run("db.orders.find({}).projection({a: 0}).pretty()").command,
            doc! {"find": "orders", "filter": {}, "projection": {"a": 0}}
        );
    }

    /// Sample arguments for each cursor method.
    fn sample_args(method: &str) -> &'static str {
        match method {
            "sort" | "projection" | "hint" | "min" | "max" => "{a: 1}",
            "collation" => "{locale: 'fr'}",
            "limit" | "skip" | "maxTimeMS" | "batchSize" => "5",
            "comment" | "readConcern" => "'local'",
            "allowDiskUse" | "returnKey" | "showRecordId" => "true",
            _ => "",
        }
    }

    /// The parser reads exactly core's lists of cursor methods after
    /// `find` and `aggregate`, which the app's guard reads (ADR 0022).
    #[test]
    fn cursor_methods_agree_with_the_guards_lists() {
        let guard =
            |s: &str| tablecli_core::read_only_violation(s, tablecli_core::Dialect::MongoDb);
        for m in CURSOR_METHODS {
            let src = format!("db.orders.find({{}}).{m}({})", sample_args(m));
            assert!(parse(&src).is_ok(), "{src}: {:?}", parse(&src).err());
            assert!(guard(&src).is_none(), "{src}");
        }
        for m in AGGREGATE_CURSOR_METHODS {
            let src = format!("db.orders.aggregate([]).{m}({})", sample_args(m));
            assert!(parse(&src).is_ok(), "{src}: {:?}", parse(&src).err());
            assert!(guard(&src).is_none(), "{src}");
        }
        // Not in a list: refused by both, named in the parser's error.
        for src in [
            "db.orders.find().forEach(printjson)",
            "db.orders.find().readPref('secondary')",
            "db.orders.aggregate([]).sort({a: 1})",
            "db.orders.aggregate([]).comment('x')",
        ] {
            let e = err(src);
            assert!(e.message.contains("isn't read after"), "{src}: {e}");
            assert!(guard(src).is_some(), "{src}");
        }
    }

    #[test]
    fn reads_the_cursor_methods_that_shape_a_read() {
        assert_eq!(
            run(
                "db.orders.find({}).batchSize(50).comment('report').allowDiskUse()\
                 .hint({a: 1}).min({a: 2}).max({a: 9}).returnKey(true).showRecordId()\
                 .noCursorTimeout().readConcern('majority')"
            )
            .command,
            doc! {
                "find": "orders", "filter": {}, "batchSize": 50_i64, "comment": "report",
                "allowDiskUse": true, "hint": {"a": 1}, "min": {"a": 2}, "max": {"a": 9},
                "returnKey": true, "showRecordId": true, "noCursorTimeout": true,
                "readConcern": {"level": "majority"},
            }
        );
        assert_eq!(
            run("db.orders.find({}).allowDiskUse(false)").command,
            doc! {"find": "orders", "filter": {}, "allowDiskUse": false}
        );
        assert_eq!(
            run("db.orders.aggregate([{$match: {}}]).batchSize(10).maxTimeMS(100)").command,
            doc! {
                "aggregate": "orders", "pipeline": [{"$match": {}}],
                "cursor": {"batchSize": 10_i64}, "maxTimeMS": 100_i64,
            }
        );
        // A count keeps the fields that apply to it.
        assert_eq!(
            run("db.orders.find({a: 1}).comment('c').batchSize(5).count()").command,
            doc! {"count": "orders", "query": {"a": 1}, "comment": "c"}
        );
        for (src, says) in [
            ("db.orders.find().batchSize(-1)", "whole number"),
            ("db.orders.find().min(1)", "index's bound"),
            ("db.orders.find().returnKey(1)", "true, false or nothing"),
            (
                "db.orders.find().readConcern({level: 'local'})",
                "takes a level",
            ),
            ("db.orders.find().comment()", "one value"),
        ] {
            let e = err(src);
            assert!(e.message.contains(says), "{src}: {e}");
        }
    }

    #[test]
    fn reads_names_and_databases() {
        let r = run("db.getSiblingDB('shop').getCollection('my orders').find()");
        assert_eq!(r.database.as_deref(), Some("shop"));
        assert_eq!(r.command.get_str("find").ok(), Some("my orders"));
        assert_eq!(
            run("db.system.profile.find()").command.get_str("find").ok(),
            Some("system.profile")
        );
        assert_eq!(
            run("db.getCollection('a').b.find()")
                .command
                .get_str("find")
                .ok(),
            Some("a.b")
        );
        assert_eq!(
            run("db . orders . find ( )").command.get_str("find").ok(),
            Some("orders")
        );
        let r = run("db.adminCommand({listDatabases: 1})");
        assert_eq!(
            (r.database.as_deref(), r.shape),
            (Some("admin"), Shape::Reply)
        );
        let r = run("db.getSiblingDB('x').runCommand({dbStats: 1})");
        assert_eq!(r.database.as_deref(), Some("x"));
        assert_eq!(r.command, doc! {"dbStats": 1});
        assert_eq!(run("{ping: 1}").command, doc! {"ping": 1});
    }

    #[test]
    fn reads_the_other_methods() {
        let r = run("db.orders.findOne({_id: 1})");
        assert_eq!(
            r.command,
            doc! {"find": "orders", "filter": {"_id": 1}, "limit": 1, "singleBatch": true}
        );
        let r = run("db.orders.countDocuments({status: 'open'}, {limit: 10, maxTimeMS: 5})");
        assert_eq!(r.shape, Shape::Count);
        assert_eq!(
            r.command,
            doc! {"aggregate": "orders", "maxTimeMS": 5, "pipeline": [
                {"$match": {"status": "open"}}, {"$limit": 10},
                {"$group": {"_id": 1, "n": {"$sum": 1}}},
            ], "cursor": {}}
        );
        let r = run("db.orders.estimatedDocumentCount()");
        assert_eq!(
            (r.command, r.shape),
            (doc! {"count": "orders"}, Shape::Count)
        );
        let r = run("db.orders.distinct('status', {total: {$gt: 1}})");
        assert_eq!(
            r.command,
            doc! {"distinct": "orders", "key": "status", "query": {"total": {"$gt": 1}}}
        );
        assert_eq!(
            r.shape,
            Shape::Values {
                column: "status".into()
            }
        );
        assert_eq!(
            run("db.orders.getIndexes()").command,
            doc! {"listIndexes": "orders"}
        );
        assert_eq!(
            run("db.orders.stats()").command,
            doc! {"collStats": "orders"}
        );
        assert_eq!(
            run("db.orders.stats(1024)").command,
            doc! {"collStats": "orders", "scale": 1024_i64}
        );
        let r = run(
            "db.orders.aggregate([{$match: {}}], {allowDiskUse: true, batchSize: 5}).toArray()",
        );
        assert_eq!(
            r.command,
            doc! {"aggregate": "orders", "pipeline": [{"$match": {}}], "allowDiskUse": true, "cursor": {"batchSize": 5}}
        );
        let r = run("db.aggregate([{$documents: [{a: 1}]}])");
        assert_eq!(r.command.get_i32("aggregate").ok(), Some(1));
        let r = run("db.orders.find({a: 1}).count()");
        assert_eq!(
            (r.command, r.shape),
            (doc! {"count": "orders", "query": {"a": 1}}, Shape::Count)
        );
        let r = run("db.orders.find({}).skip(2).limit(3).count(true)");
        assert_eq!(
            r.command,
            doc! {"count": "orders", "query": {}, "skip": 2_i64, "limit": 3_i64}
        );
    }

    #[test]
    fn reads_explain() {
        let r = run("db.orders.find({a: 1}).sort({b: 1}).explain('executionStats')");
        assert_eq!(
            r.command,
            doc! {"explain": {"find": "orders", "filter": {"a": 1}, "sort": {"b": 1}}, "verbosity": "executionStats"}
        );
        let r = run("db.orders.explain().find({a: 1})");
        assert_eq!(
            r.command,
            doc! {"explain": {"find": "orders", "filter": {"a": 1}}, "verbosity": "queryPlanner"}
        );
        let r = run("db.orders.aggregate([]).explain(true)");
        assert_eq!(
            r.command,
            doc! {"explain": {"aggregate": "orders", "pipeline": [], "cursor": {}}, "verbosity": "allPlansExecution"}
        );
        assert!(
            err("db.orders.find().explain('everything')")
                .message
                .contains("executionStats")
        );
        // Counts and distinct, explain after or before them: the command
        // they run, explained, and its reply as it comes.
        let explained = |src: &str| {
            let r = run(src);
            assert_eq!(r.shape, Shape::Reply, "{src}");
            r.command
        };
        assert_eq!(
            explained("db.orders.countDocuments({a: 1}).explain('executionStats')"),
            doc! {"explain": {"aggregate": "orders", "pipeline": [{"$match": {"a": 1}}, {"$group": {"_id": 1, "n": {"$sum": 1}}}], "cursor": {}}, "verbosity": "executionStats"}
        );
        assert_eq!(
            explained("db.orders.explain().estimatedDocumentCount()"),
            doc! {"explain": {"count": "orders"}, "verbosity": "queryPlanner"}
        );
        assert_eq!(
            explained("db.orders.distinct('a', {b: 2}).pretty().explain()"),
            doc! {"explain": {"distinct": "orders", "key": "a", "query": {"b": 2}}, "verbosity": "queryPlanner"}
        );
        assert_eq!(
            explained("db.orders.findOne({_id: 1}).explain()"),
            doc! {"explain": {"find": "orders", "filter": {"_id": 1}, "limit": 1, "singleBatch": true}, "verbosity": "queryPlanner"}
        );
        assert_eq!(
            explained("db.orders.find({a: 1}).skip(2).count(true).explain()"),
            doc! {"explain": {"count": "orders", "query": {"a": 1}, "skip": 2_i64}, "verbosity": "queryPlanner"}
        );
        // Once, and not after what has no plan.
        assert!(
            err("db.orders.distinct('a').explain().explain()")
                .message
                .contains("nothing is read after distinct")
        );
        assert!(
            err("db.orders.getIndexes().explain()")
                .message
                .contains("nothing is read after getIndexes")
        );
        assert!(
            err("db.orders.explain().stats()")
                .message
                .starts_with("explain() is read before find")
        );
    }

    #[test]
    fn reads_helpers() {
        let r = run("show dbs");
        assert_eq!(r.database.as_deref(), Some("admin"));
        assert_eq!(r.shape, Shape::Array { field: "databases" });
        assert_eq!(
            run("show collections;")
                .command
                .get_i32("listCollections")
                .ok(),
            Some(1)
        );
        assert_eq!(parse("use shop"), Ok(Statement::Use("shop".into())));
        assert_eq!(
            parse("  use my-db ; // x"),
            Ok(Statement::Use("my-db".into()))
        );
        assert!(err("use").message.contains("name"));
        assert!(err("use a.b").message.contains("`.`"));
        assert!(err("use a b").message.contains("after"));
        assert!(err("show users").message.contains("show dbs"));
    }

    #[test]
    fn refuses_writes() {
        for src in [
            "db.orders.insertOne({a: 1})",
            "db.orders.updateMany({}, {$set: {a: 1}})",
            "db.orders.deleteOne({})",
            "db.orders.drop()",
            "db.orders.createIndex({a: 1})",
            "db.dropDatabase()",
            "db.createCollection('x')",
            "db.orders.findOneAndUpdate({}, {})",
            "db.orders.bulkWrite([])",
            "db.orders.renameCollection('b')",
        ] {
            let e = err(src);
            assert!(
                e.message.contains("reads only") && e.message.contains("db.runCommand"),
                "{src}: {e}"
            );
        }
        let e = err("db.orders\n  .insertOne({})");
        assert_eq!((e.line, e.column), (2, 4));
    }

    #[test]
    fn errors_say_where_and_what() {
        let e = err("var x = db.orders.find()");
        assert_eq!((e.line, e.column), (1, 1));
        assert!(
            e.message.contains("mongosh") && e.message.contains("show dbs"),
            "{e}"
        );
        let e = err("db.orders.find().forEach(printjson)");
        assert_eq!(e.column, 18);
        assert!(e.message.contains("mongosh"), "{e}");
        let e = err("db.orders.find({a: x})");
        assert_eq!(e.column, 20);
        let e = err("db.orders.find({\n  a: 1,\n  b: }\n)");
        assert_eq!((e.line, e.column), (3, 6), "{e}");
        assert!(err("db.orders.nothing()").message.contains("isn't read"));
        assert!(err("db.orders").message.contains("expected a method"));
        assert!(err("db").message.contains("after `db`"));
        assert!(
            err("db.orders.find() db.b.find()")
                .message
                .contains("after")
        );
        assert!(
            err("db.orders.aggregate([]).sort({})")
                .message
                .contains("stage")
        );
        assert!(
            err("db.orders.find().limit('x')")
                .message
                .contains("whole number")
        );
        assert!(err("db.orders.find(1)").message.contains("filter"));
        assert!(
            err("db.runCommand('ping')")
                .message
                .contains("command document")
        );
        assert!(err("db.orders.count()").message.contains("isn't read"));
        assert!(err("").message.contains("nothing"));
        assert!(err("1 + 1").message.contains("mongosh"));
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

    /// Arbitrary text never makes the statement parser panic: every
    /// prefix and suffix of valid statements, and random pieces of the
    /// syntax.
    #[test]
    fn arbitrary_text_never_panics() {
        let valid = [
            "db.getSiblingDB('shop').orders.find({a: /x[/]y/i, d: ISODate('2026-12-08')}, {a: 1}).sort({a: -1}).skip(1).limit(-2).explain('executionStats')",
            "db.orders.aggregate([{$match: {}}, {$group: {_id: '$s', n: {$sum: 1}}}], {allowDiskUse: true}).toArray()",
            "db.orders.find({}).count(true); // é 😀",
            "db.runCommand({find: 'a', $db: 'b'})",
            "show dbs",
            "use shop",
            "db.orders.distinct('s', {a: 1})",
        ];
        for s in valid {
            assert!(parse(s).is_ok(), "{s}: {:?}", parse(s));
            for (i, _) in s.char_indices() {
                let _ = parse(&s[..i]);
                let _ = parse(&s[i..]);
            }
        }
        const PIECES: &[&str] = &[
            "db",
            ".",
            "orders",
            "find",
            "findOne",
            "aggregate",
            "explain",
            "count",
            "sort",
            "limit",
            "getSiblingDB",
            "getCollection",
            "runCommand",
            "show",
            "use",
            "dbs",
            "(",
            ")",
            "{",
            "}",
            "[",
            "]",
            ":",
            ",",
            ";",
            "'",
            "\"",
            "/",
            "//",
            "/*",
            "*/",
            "\n",
            " ",
            "1",
            "-1",
            "true",
            "null",
            "$out",
            "é",
            "😀",
            "\\",
        ];
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        for _ in 0..20_000 {
            let n = rng.below(20);
            let mut s = String::new();
            for _ in 0..n {
                if rng.below(10) == 0 {
                    let c = char::from_u32(u32::try_from(rng.next() % 0x11_0000).unwrap_or(0))
                        .unwrap_or('x');
                    s.push(c);
                } else {
                    s.push_str(PIECES[rng.below(PIECES.len())]);
                }
            }
            let _ = parse(&s);
        }
    }
}
