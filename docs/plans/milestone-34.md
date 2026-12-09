# Milestone 34 — MongoDB: read

Goal: a MongoDB connection is browsed and queried as a SQL one is: its
databases and collections in the catalog, a collection opened, filtered,
sorted and counted, queries typed in the shell's syntax, documents shown
in the grid and the JSON tree, a query's plan as a tree. Nothing is
written to the database in this milestone; editing is milestone 35, the
dashboard and maintenance milestone 36 (both sketched at the end).

Why MongoDB, and why before schema diff (milestone 33, numbered first
and now done after): it is the fifth most used database and the first
that is not relational (DB-Engines, December 2026), and nothing in a
terminal has for it what tablecli has for Postgres. A new kind of
database also brings readers that another SQL feature would not.

| # | Task | Status |
|---|---|---|
| 34.1 | The adapter: connect, the catalog, a command | Done |
| 34.2 | Queries in the shell's syntax, without JavaScript | Done |
| 34.3 | Documents in the grid | Done |
| 34.4 | A collection is browsed: filter, sort, count | Done |
| 34.5 | Structure: fields from a sample, indexes, validation | Done |
| 34.6 | A query's plan as a tree | Done |
| 34.7 | Completion, documentation, CI | Done |

Status: done (2026-12-09), the trial on the published build included
(release 0.3.1, see [release-0.3.0.md](release-0.3.0.md)).

## What other tools do

Looked up on 2026-12-07; star counts are GitHub's that day.

- **`mongocli` (mongodb/mongodb-cli) does not query.** It manages Cloud
  Manager and Ops Manager deployments; the Atlas CLI does the same for
  Atlas. Data is queried with `mongosh`, a JavaScript shell on Node.js:
  `db.orders.find({status: "open"}).sort({created: -1})`.
  <https://www.mongodb.com/docs/mongocli/current/>,
  <https://www.mongodb.com/docs/mongodb-shell/>
- **Compass**, MongoDB's desktop program, has a bar with Filter, Project,
  Sort, Skip and Limit that takes the shell's way of writing values
  (unquoted keys, `ObjectId(…)`, `ISODate(…)`), a view of the fields of a
  sample of documents with their types, an aggregation built stage by
  stage, and a plan as a tree with documents returned, documents
  examined and keys examined.
  <https://www.mongodb.com/docs/compass/current/query/filter/>,
  <https://www.mongodb.com/docs/compass/current/query-plan/>
- **SQL over MongoDB** is offered by Studio 3T, NoSQLBooster and
  DataGrip, `SELECT` only in each; MongoDB's own (the Atlas SQL
  interface) is read-only, needs a paid Atlas tier and a schema for each
  collection. <https://www.mongodb.com/docs/sql-interface/>
- **In a terminal:** vi-mongo (Go, 250 stars, active) takes a filter in
  the shell's syntax and has an index tab; lazymongo (Go, 21 stars) takes
  strict JSON only; tongo and mongotui are smaller. None has a plan
  tree, a dashboard of what runs, or the profiler.
  <https://github.com/kopecmaciej/vi-mongo>,
  <https://github.com/saheersk/lazymongo>

What this says: the shell's syntax is what a MongoDB user's fingers
know, and strict JSON in its place is felt as a fault; a filter bar on
an open collection is the common way to look at data; SQL is a sales
point nobody writes in.

## Decisions taken here

- **No JavaScript.** `mongosh` is a JavaScript program; tablecli will
  not embed an engine for it. What is typed is read by a parser of our
  own that knows the shell's method calls and its way of writing values,
  and refuses the rest (variables, functions, loops) with a message that
  names `mongosh`. That covers what is typed day to day: `find`,
  `aggregate`, counts, `distinct`, commands.
- **No SQL over MongoDB.** A translator that is right needs each
  collection's schema, and wrong answers from a guessed one are worse
  than no SQL.
- **The dialect says how a statement of each kind is written.** The app
  asks the connection's dialect for the statement that opens a table,
  filters it, counts it or changes a cell. MongoDB is one more dialect
  whose answers are shell statements (`db.orders.find({}).limit(1001)`),
  written to the editor like the SQL ones, so what ran is visible and can
  be edited. This is the work outside the adapter's crate, and Redis
  will use it too.
- **Built into the main binary or shipped beside it as a plugin** (as
  DuckDB is) is decided in 34.1 by measuring: a plugin if the driver
  adds more than about 1.5 MB to the release binary, since the backlog
  already wants the main binary smaller.
- **The driver** is the official `mongodb` crate (Apache-2.0; `bson` is
  MIT), async on tokio, with rustls and ring as the other adapters use.
  It supports MongoDB 4.4 and later; tested here on 6, 7 and 8.
  Compatible services (Amazon DocumentDB, Azure Cosmos DB, FerretDB) may
  work and are not promised.

## 34.1 The adapter: connect, the catalog, a command

A crate `tablecli-mongodb`. `mongodb://` and `mongodb+srv://` URLs and a
saved connection with the usual fields (hosts, user, password through
the secret store, authentication database, replica set, TLS); an SSH
tunnel where there is one host. The catalog: databases, then collections
(views and time-series collections marked as such; `system.` collections
left out, as system schemas are), a collection expanding to its fields
(from a sample, 34.5) and its indexes. `execute` takes one statement and
streams its documents as rows; in this task the statement is a command
document (`{find: "orders", filter: {…}}`), which is the server's own
language and needs only the value parser of 34.2. Cancel ends the
operation on the server (`killOp` on the operation the statement
started, found by a comment the adapter puts on it).

Done when: tests against real MongoDB 6, 7 and 8 (containers, as the
other adapters do; with authentication, and one replica set) connect,
list the catalog, run `find` and `aggregate` commands past the first
batch, stop at the row limit without reading the rest, and cancel a
slow operation; the binary's size is measured with and without the
driver and the built-in or plugin decision is recorded.

Done: `crates/adapters/tablecli-mongodb` (driver 3.10, bson 3, rustls
with ring, hickory for `mongodb+srv://`): the value parser
(`parse.rs`, tested on every prefix and suffix of valid commands and
20,000 random strings), connecting by URL or saved connection, the
catalog (databases, collections, views and time-series collections
marked, `system.` left out, indexes; fields from a sample wait for
34.5), command documents run in the connection's database or the one
`$db` names, cursors followed with `getMore` up to the row limit and
closed with `killCursors`, cancel by `killOp` on the statement's
`comment`. The feature `mongodb` builds it in (not default). Tried on
MongoDB 6.0 and 7.0 standalone and an 8.0 single-member replica set,
all with authentication: a `find` limited to 25 read 26 documents and
left no cursor on the server; a sleeping `find` and `aggregate` ended
on the server less than 10 ms after cancel on each version. Trying it
with `-e` showed that the app's read-only check refuses command
documents as SQL it doesn't know; 34.2's dialect fixes that. The driver
adds 2.7 MB to the release binary (16,158,592 to 18,890,560 bytes), so
MongoDB ships as a plugin
([ADR 0021](../decisions/0021-mongodb-as-a-plugin.md)); the plugin
binary and its packaging are a separate step.

## 34.2 Queries in the shell's syntax, without JavaScript

What is read:

- `db.<collection>.<method>(…)`, `db.getCollection("a name")`,
  `db.getSiblingDB("other")`, `db.runCommand({…})`,
  `db.adminCommand({…})`, and the helpers `show dbs`, `show
  collections`, `use <database>`.
- Methods that read: `find`, `findOne`, `aggregate`, `countDocuments`,
  `estimatedDocumentCount`, `distinct`, `getIndexes`, `stats`; chained
  `sort`, `limit`, `skip`, `projection`, `hint`, `collation`,
  `maxTimeMS`, `explain`.
- Values: JSON with the shell's freedoms (unquoted keys, single quotes,
  trailing commas, comments) and its constructors (`ObjectId`,
  `ISODate`, `new Date`, `NumberLong`, `NumberInt`, `NumberDecimal`,
  `UUID`, `BinData`, `Timestamp`, `MinKey`, `MaxKey`), regular
  expressions between slashes, and Extended JSON (`{"$oid": "…"}`).
- Several statements in the editor, separated by `;` or by lines, with
  `//` and `/* */` comments: the statement under the cursor runs, as
  with SQL.

A method that writes (`insertOne`, `updateMany`, `deleteOne`, `drop`,
…) is recognised and refused in this milestone, saying that this
version reads only. Anything else is an error at the place it starts,
saying what is read and that `mongosh` runs JavaScript.

Done when: each form above runs against a real server with the result
`mongosh` gives for it; a test feeds the parser arbitrary text and it
never panics; an error names the line and column.

Done: the plugin binary first (`tablecli-mongodb`, feature
`mongodb-plugin`, not default until 34.7; tested through the plugin host
in CI), which brought the transport across the plugin protocol. Then
`Dialect::MongoDb` in core (`mongo.rs`): the splitter (strings, both
comments, regular expressions, brackets; a line starting or ending with
`.` or `,` continues the statement), colours, the collection preview in
the shell's syntax, and the read/write guard by the statement's shape
with one list of reading commands and methods that the adapter's own
read-only refusal uses too
([ADR 0022](../decisions/0022-mongodb-reads-and-writes.md)). The
statement parser (`tablecli-mongodb/src/shell.rs`) turns each form into
one command; `use` changes the connection's database for every tab on
it until a reconnect. Accepted habits: `.toArray()`, `.pretty()`,
`find`'s projection and options arguments, a negative `limit`, and
`.count()` after `find` (with `count(true)` honouring skip and limit).
Tested on MongoDB 6, 7 and 8 with known answers, through the plugin,
and through the app (statement under the cursor, statements over
several lines, read-only mode, the production confirmation, `use`).
Trying it: thirteen statements gave the same rows as `mongosh` 7 on the
same data; error positions are counted in the statement, not the editor
(as for SQL); a write method on a production connection is confirmed
first and then refused by the adapter, since the guard only says
"writes"; a full export doesn't re-run MongoDB statements, because
`export::is_read_only` reads SQL (for 34.3); the editor's placeholder
and some messages still say "SQL" (for 34.7).

## 34.3 Documents in the grid

A result is rows of documents. Columns are `_id`, then the top-level
fields of the first page in the order first seen; a field no document
of the page has yet appears when one does (the DynamoDB adapter has
this as a known gap; both are fixed by the same change if the grid can
take a column late, else it is said in the footer). A nested document
or an array is a JSON cell, opened in the JSON tree as JSON columns are
today. Types keep their meaning: an ObjectId as its 24 characters, a
date as a timestamp, a Decimal128 as a decimal, a long as an integer,
binary as bytes or a UUID. A command's reply, one document, is one row.
Export (CSV, JSON, JSON Lines) and copy work as for any result.

Done when: a collection whose documents differ (fields missing, nested
documents, arrays, every BSON type) shows without loss in the grid and
the JSON tree, and exports to JSON Lines that `mongoimport` reads back
as the same documents.

Done: the grid takes a column after rows (ADR 0023): core has
`Value::Absent` and `ResultEvent::ColumnsAdded` (`RowSink::add_columns`),
the grid, export, headless output and dashboards pad the rows already
held, and the plugin protocol carries both behind a `documents` flag in
`hello` (an older host gets the first columns, null for absent, and a
warning naming the fields left out). MongoDB and DynamoDB both add the
fields of a later batch or page as columns; an absent cell is a dimmed
`·`, NULL stays NULL, the row view leaves absent fields out and a JSON
export leaves them out of the document. Values whose plain JSON would
lose their type carry their Extended JSON (`Value::Exact`, ADR 0024),
which JSON and JSON Lines exports write; CSV and the grid keep the text
shown. The JSON tree reads Extended JSON in the shell's syntax for a
MongoDB connection, and a full export re-runs a MongoDB statement that
only reads, through the dialect. A test through the app
(`mongodb_tests::documents_that_differ`) covers the late column, absent
against null, the tree on a nested value and on `serverStatus`, CSV and
JSON Lines exports of a result re-run past the row limit, and imports
the JSON Lines with `mongoimport` in the container: canonical Extended
JSON of both collections from `mongosh` (with `promoteValues: false`, or
a whole double reads as an int) is identical. Driving the binary against
MongoDB 8 showed the late columns, the absent marks, the message on an
absent cell, and nested documents and server replies in the tree, with
`y` copying `NumberLong("5")`. Left: an exported document's fields
follow the column order, not each document's own; `mongoimport` gives
the same values but a document whose fields came in another order is
not byte for byte the same (noted for 34.4, where a collection is
browsed).

## 34.4 A collection is browsed: filter, sort, count

Opening a collection from the catalog writes and runs
`db.orders.find({}).limit(1001)`. On it, as on a table:

- `/` filters. The usual forms (`status = open`, `total > 100`, a bare
  word for "contains") become a filter document, the value written as
  the type the field has in the documents shown (a number, a date, an
  ObjectId, else text); text that starts with `{` is taken as the filter
  document itself, as Compass's bar does.
- `s` sorts on the column (`.sort({total: -1})`).
- `#` counts (`countDocuments` with the filter); the estimate shown at
  once is the collection's own (`estimatedDocumentCount`).
- Moving past the last row loads more, as now.
- A field that leads an index is marked in the header, as a key column
  is on a table: a filter or a sort on it is the one the server can
  answer without reading the collection.

Done when: tests through the app (keys pressed, the statement that is
run, the rows shown) cover each of these on a real server, with fields
of each type and a field that some documents lack.

Done: the statements that browse a relation are written by the
dialect's `Browser` in core (ADR 0025); the SQL dialects write exactly
what they wrote before (compared on 34,944 combinations), MongoDB writes
shell statements the adapter parses, built in or through the plugin.
Opening a collection runs `db.orders.find({}).limit(1001)`
(`getCollection("…")` for an odd name, `getSiblingDB("…")` for another
database than the session's, which the app follows through `use`). `/`
reads `field = v`, `!=`/`<>`, `<`, `<=`, `>`, `>=`, `~` (contains), `is
null`, `is not null` and a bare word; values are written as the field's
type in the documents shown (`NumberLong`, `NumberDecimal`, `ISODate`,
`ObjectId`, numbers, booleans, else text), contains as an escaped
case-insensitive regex, a dotted name as a path; `{…}` is the filter
itself, refused if anything follows its closing brace, and the parser's
error is shown with a caret under its place. `is null` is `{f: null}`,
which also matches documents without the field, as in the shell. `s`,
`#` and the estimate (`estimatedDocumentCount`) work as on a table; more
rows re-run the statement with a doubled limit (`.limit(2001)`, …), as
SQL does: each load reads the earlier documents again (at most about
twice the documents finally shown in all), and a sort on a field with
ties may order the ties differently between runs; `skip` would cost the
same on the server. `_id` is marked `PK` and each field leading an
index `IX`, from `getIndexes()`, which `table_info` now reads (`I` shows
the indexes; fields are 34.5). Editing is refused: this version reads
MongoDB only. `mongodb_tests::a_collection_is_browsed` covers each case
on a real server, and the plugin's test runs the dialect's statements
and `table_info` through the plugin. Driving the binary through the
plugin against MongoDB 7 showed the statements in the editor, the marks,
`~2.5k` then the exact count, the caret under a bad filter, and the
refusal on `e`, `a` and `d`; it also showed a bare word searching a
field of nested documents (now left out) and an empty result showing
the first hint (now "No rows match the filter"). Left: an exported
document's fields still follow the column order (noted in 34.3); a
filter's value is typed from the documents loaded, so a field whose
type differs in documents not shown is matched as typed.

## 34.5 Structure: fields from a sample, indexes, validation

`I` on a collection shows: its fields from a sample of documents (the
path, the types seen, the share of documents that have it), the way
Compass's schema view does, saying how many were sampled; its indexes
(keys, unique, sparse, partial, TTL, hidden, size, uses since the
server started); its validation rule; its options (capped, time series,
collation). `s` shows statements that would create it again
(`createCollection` with its options, a `createIndex` for each index).
The catalog's fields under a collection come from the same sample, read
when the collection is expanded and kept.

Done when: tested on a real server against collections built for it; a
sample of an empty collection, and of one whose documents share no
field, show something sensible.

Done: the server counts the sample (ADR 0026). Core's
`mongo::fields_statement` is one `aggregate`, a read the guards let
through: `$sample` of 1,000 documents (as Compass; quick on a large
collection, where it is a random cursor), five levels of nested
documents and of documents in arrays (the fields of an array's first
hundred elements, the types of all of them), each (path, type) counted
once per document, `maxTimeMS` 20 s. Its rows, a few hundred at most,
become a `Sample` in core, which keeps the 200 most common fields and
counts the rest; the plugin protocol is unchanged, as the statement goes
through `execute`. `table_info` also reads `listCollections` (the
options, as Extended JSON), `getIndexes()` (each index's whole spec),
`$collStats` (sizes) and `$indexStats` (uses and since when), and an
estimate; when sizes or uses are refused, a "Not read" line says what
and why (`not authorized on shop (the user lacks the indexStats
privilege)`) and the rest shows. `TableInfo` gained `sample`,
`collection_options` and `unread`, and `IndexInfo` `spec`, `size` and
`uses`, which the SQL adapters leave empty. The page lists the fields
(path with dots, share of documents, types with their shares, arrays as
`array of …`), the indexes as columns (keys with `text`, `2dsphere`,
`hashed`; size; uses, their start said once; unique, sparse, partial
with its filter, TTL, hidden, weights), what a view is a view of and its
pipeline, the validation rule with its level and action, and every other
option. The catalog lists a collection's or view's top-level fields with
their type (or `mixed`) from the same statement, run by the adapter when
it is expanded and kept until `r`. `s` (the adapter's `ddl`, now a
capability) shows `use`, `db.createCollection("name", {…})` with the
options as listed, or `db.createView(…)`, and a `createIndex` for each
index but `_id_`, in the shell's syntax with each value's type; they are
shown and refused if run. Tested on MongoDB 6, 7 and 8 in the adapter
(mixed, nested and array fields, fields some documents lack, each index
kind and option, validation, capped, time-series, clustered, collated,
a view, an empty collection, one with no shared field, and a user
without the privileges), through the plugin (the same sample and
statements as built in) and through the app. The statements `s` shows
were replayed in `mongosh` on MongoDB 6 and 7 and recreated the same
options and indexes. Driving the binary through the plugin against
MongoDB 7 showed every page as tested, and two things now changed: each
index row repeated the same "since" time and wrapped, and an array's
element types gave a share only to the rarer ones. On the way, `s` `s`
on a browsed table's column sorted the first column on the second press
(the cursor went back to it on the re-run): the cursor now stays on its
column by name, on SQL tables and collections alike. Left: a field's
share is rounded down, so the types of a mixed field can add up to
99 %; the catalog lists top-level fields only (nested ones are on `I`).

## 34.6 A query's plan as a tree

`X` on a `find`, an `aggregate`, a count or a `distinct` asks the server
to explain it and draws the winning plan as the tree other databases
have: each stage in words with the server's name beside it (`reads
every document (COLLSCAN)`, `index scan (IXSCAN) on status_1`), and
with `:explain analyze` (the statement is run; these only read) the
documents returned, the documents and keys examined, and the time, the
stage doing the most work marked. A plan that reads every document to
return few says so. Both formats the server has (the classic one and
the slot-based engine's) are read, from plans captured on real servers
of each tested version, as milestone 31 did for the SQL databases.

Done when: plans captured from MongoDB 6, 7 and 8 for a collection
scan, an index scan, a covered query, a sort in memory, an `$lookup`
and a `$group` draw as trees and are kept as test fixtures; a plan of a
shape not seen before is shown as text and never crashes the view.

Done: the adapter returns the explain reply as one row, and the app
reads it next to the SQL plan readers (ADR 0027), so the plugin needed
nothing new. Core's `mongo::explain_statement` writes what is sent: a
method's statement with `.explain("queryPlanner")` (`"executionStats"`
for `:explain analyze`) at its end, an explain it had replaced, or a
command document inside `{explain: …, verbosity: …}`; what has no plan
says which statements have one. The adapter's parser now also reads
`.explain()` after `countDocuments`, `estimatedDocumentCount`,
`distinct`, `findOne` and `find(…).count()`. The reader takes the
classic engine's plans, the slot-based engine's (`queryPlan` with the
execution stages' figures gathered by plan node id) and the aggregation
shape, `$facet`, `$unionWith` and a `$lookup` with its own plan
included; each stage is said in words with the server's name (about
forty known: scans, fetch, sorts, projections, limit and skip, counts,
distinct scan, `OR`, `AND_*`, `SORT_MERGE`, `IDHACK` and `EXPRESS_*`,
`EOF`, text, geo, clustered scans, the joins, and the pipeline stages),
a stage not known with its name and fields; the plan model is
unchanged. Run, each stage gives the documents returned, documents and
keys examined and its time; the stage with the most time of its own is
marked, or the one that examined the most when no stage took a
millisecond, and a collection scan that examines at least 1,000
documents to return a tenth or fewer says so above the tree, naming an
index only when the server had no other plan, no hint was given and the
filter is one an index answers. The engine, the statement's time and
the number of rejected plans are said below. The guard still refuses
`:explain analyze` of an aggregate ending in `$out` or `$merge`; `X`
on one draws its plan and writes nothing (tested). Plans of the twelve
statements the task lists and of `$facet`, `$unionWith`, text, geo,
clustered, `EOF` and the other counts were captured from MongoDB 6.0,
7.0 and 8.0 with both verbosities; 98 are kept with the tree each draws
(`explain/mongodb_plans/`): on 6.0 and 7.0 a collection scan, an index
scan with a fetch and a sort, a covered query, a sort in memory, a
count, a distinct, an `_id` lookup, `$group` and `$lookup`, on 8.0
every one. The
slot-based format comes from 6.0 (`$group`, by default), 7.0 (with
`internalQueryFrameworkControl: "trySbeEngine"`) and 8.0 (`$group` and
`$lookup` by default, the rest with `trySbeEngine`); 6.0 has no switch
to run a `find` with it. Sharded plans were not captured (no cluster)
and are shown as text. Tested with hostile replies (not JSON, not an
object, truncated, stages made up or without fields, escape sequences,
a pipeline thousands of stages long), through the app against MongoDB 7
(`X` on a scan and an index, `:explain analyze` of a find and an
aggregate, the counts and `distinct`, the `$out` refusal, `X` on what
`/` and `s` wrote) and through the plugin (the same document as built
in). Driving the binary through the plugin against MongoDB 8 showed two
things now changed: the message for a statement without a plan was too
long for the status bar, and a `$out` stage was drawn as its bare name.
Also done, as its own change: on a collection with a collation, an
index's line says its collation only when it differs, and short; and
`s` now writes `collation: {locale: "simple"}` for an index made with
the simple collation, which it left out (replaying the statements gave
that index the collection's collation). Left: sharded plans; the times
the server gives are whole milliseconds, so on small collections the
mark follows documents and keys examined.

## 34.7 Completion, documentation, CI

In the editor, `db.` completes collections, a collection's `.` its
methods, and inside a filter the collection's fields (from the sample)
and the operators (`$gt`, `$in`, …). `docs/usage.md`, the README's list
of databases and the adapters table say what MongoDB has in this
version and that it reads only. CI runs the adapter's tests against a
MongoDB service.

Done when: a first-time reader can connect, open a collection, filter
it and read a plan from the documentation alone, tried by doing it on
the published build.

Done: completion is asked of the dialect, as browsing is (ADR 0025's
seam): core's `Dialect::completer()` returns a `Completer` for MongoDB
(`mongo/complete.rs`) that reads the text before the cursor and says
which words and which of the catalog's names go there; the SQL dialects
have none and complete as before. It offers the collections after
`db.` and the database methods, the read methods after a collection
(from `READ_METHODS`), what may follow `find(…)` and `aggregate(…)`, the
fields (nested ones as their quoted path) and operators at a filter's
or projection's keys, the stages in a pipeline and the accumulators in
`$group`, `show`'s words and `use`'s databases, and no SQL keyword. The
catalog now lists a collection's nested fields level by level, from the
sample it keeps, which completion loads when it needs them. The words a
MongoDB user reads go through the dialect too: the placeholder, a
browsed collection's `filter / …` in the results' title, the plan run on
a write, `F`, the copy menu (no `INSERT`), the reports of a run without
the TUI; `--help` and the messages shared by every database say
"statements". A method that writes is refused at once on every MongoDB
connection (core's `unsupported`, asked before the production
confirmation), where a production connection confirmed it and the
adapter then refused it; the guards still know it as a write for
milestone 35. `mongodb-plugin` is a default feature and
`tablecli-mongodb` is in the release archives (`dist plan`: in all
five); the plugin is 4.7 MB (release, macOS arm64), `tablecli` alone
unchanged; without the plugin beside it a URL and a saved connection
say where it goes. The app's MongoDB tests run in the default build, so
CI's workspace test runs them, the plugin's and the adapter's (MongoDB
6.0, 7.0, 8.0 replica set); the two steps with extra features are gone
and Windows builds the plugin. `docs/usage.md` has a MongoDB section,
every example run through the plugin against MongoDB 8. Trying it from
that section alone, on a local build, found: the placeholder said
"Write SQL here" while the connection asked for its password, and the
write refusal was cut off by the status bar (both fixed); the doc
needed to say to wait for the container to start, that `X` in the
results pane is the columns menu (plans are `X` in the editor or
`:explain`), and the `authSource` rule (all added). The trial on
the published build was done with release 0.3.1. Left: `--ssh` with MongoDB was not tried (no SSH server
here); steps that tie for the most work are all marked (as on every
database); MongoDB containers aren't listed among Docker's; and, from
the earlier tasks, an exported document's fields follow the column
order, a filter's value is typed from the documents loaded, a field's
share is rounded down, sharded plans are text, and times are whole
milliseconds.

## After this milestone

- **Milestone 35, MongoDB: write.** The methods that write, behind the
  same guards as SQL (confirmation on a production connection, nothing
  in read-only mode); a cell edited becomes `updateOne` on the
  document's `_id` with `$set`, shown before it runs; a document added,
  removed, or edited whole in `$EDITOR`; indexes created, dropped and
  hidden; import of JSON Lines.
- **Milestone 36, MongoDB: dashboard and maintenance.** Pages, each
  from a command the server already has: what runs now, with an
  operation ended from its row (`$currentOp`, `killOp`); operations per
  second over time, connections and cache (`serverStatus`); collections
  and indexes by size, and indexes nobody uses (`$collStats`,
  `$indexStats`); slow operations from the profiler, whose level is set
  from here; a replica set's members and their lag. Maintenance:
  `compact`, `validate`, the profiling level, hiding an index, each
  saying what it does and what it blocks. Each page says what is
  missing where the user's role or the service does not allow it (Atlas
  free clusters refuse `compact`, `validate` and the profiler).
- **Redis and Valkey**, after MongoDB, on the same change to how the
  app writes statements: keys as a tree by their `:` parts (listed with
  `SCAN`, never `KEYS`), a key opened as rows by its type, commands in
  the editor, a dashboard from `INFO`, the slow log and the client list.

## Not planned

- JavaScript in the editor, and SQL over MongoDB (both above).
- Managing Atlas, Cloud Manager or Ops Manager: that is what MongoDB's
  own command-line tools are for.
- Change streams and GridFS, until someone asks.
