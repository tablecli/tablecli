# 22. MongoDB: which statements read, told from their shape

## Context

tablecli has two guards that must know whether a statement writes:
read-only mode (`--read-only`, or a connection's Read only box) refuses
anything that may write, and a production connection asks before it
runs one (`protect.rs`). Both ask core, synchronously and without the
connection: `read_only_violation(sql, dialect)` and `destructive(sql,
dialect)`, which read SQL by its words. MongoDB's statements aren't
SQL: until now `--read-only` refused every one of them, as SQL it
didn't know.

The MongoDB adapter also refuses writes on a read-only connection, with
a list of command names of its own (34.1). Two lists can disagree.

What a MongoDB statement does is known exactly only once it is parsed
into the command it runs, and the parser lives in the adapter (it
builds BSON with the driver's crate, which core must not depend on). A
plugin's adapter is in another process, and the guards run before any
connection is asked.

## Decision

**The dialect decides, in core, from the statement's shape; the lists
are core's, and the adapter checks the commands it builds against the
same lists.**

- `Dialect::MongoDb`'s guard (`tablecli_core::mongo`) lexes the
  statement (strings, regular expressions, comments, brackets) and reads
  its shape: `db.<collection>.<method>(…)` followed by cursor methods,
  `db.runCommand({…})` and `db.adminCommand({…})`, a bare command
  document, `show …`, `use …`.
- It reads when it is a method known to read (`find`, `findOne`,
  `aggregate`, `countDocuments`, `estimatedDocumentCount`, `distinct`,
  `getIndexes`, `stats`) followed only by the cursor methods in core's
  `CURSOR_METHODS` (after `find`: `sort`, `limit`, `skip`, `projection`,
  `hint`, `collation`, `maxTimeMS`, `batchSize`, `comment`,
  `allowDiskUse`, `min`, `max`, `returnKey`, `showRecordId`,
  `noCursorTimeout`, `readConcern`, `explain`, `toArray`, `pretty`,
  `count`) or `AGGREGATE_CURSOR_METHODS` (after `aggregate`:
  `batchSize`, `maxTimeMS`, `explain`, `toArray`, `pretty`), which the
  adapter's parser accepts exactly (a test in its crate checks both
  ways); a command whose name is in the list of commands
  known to read; an `explain` of a command that reads; or a helper.
  An `aggregate` with a `$out` or `$merge` key anywhere in it writes.
- Everything else writes: a command the list doesn't know, a method
  that writes, a call the shape doesn't know, JavaScript. As an unknown
  SQL statement is, it is refused in read-only mode and confirmed on a
  production connection.
- The adapter refuses on a read-only connection by looking at each
  command it is about to send (after parsing), with
  `mongo::command_reads` and `mongo::stage_writes`. It also takes the
  lists of methods that read and write from core.
- A test in the adapter's crate runs the statements of its own tests
  through both, and checks that whenever the adapter would send a
  command that writes, core's guard said "writes".

## Alternatives

- **Ask the adapter.** A method on `Adapter` that classifies a
  statement, answered by the adapter's own parser: exact, but the
  guards are synchronous and run without a connection, and for a plugin
  every keystroke-level question would be a round trip to another
  process (the protocol has no such call; `parse_target` shows what a
  blocking call costs at startup). It would also be a second way to
  classify, beside the dialect's, for SQL.
- **Move the whole parser to core.** One parser, but core would need a
  BSON-free value tree that the adapter converts, a rewrite of the
  value parser of 34.1 for no gain to the user; and the guard only
  needs the shape, never the values.
- **Trust the adapter alone.** Read-only would hold (the adapter
  refuses), but the production confirmation is the app's, and the app
  would have to treat every MongoDB statement as a write (asking before
  each `find`) or none.

## Consequences

- The app's guards are right for MongoDB without knowing it: they ask
  the dialect, as for SQL. `--read-only` lets a `find` through and
  refuses `db.runCommand({insert: …})` before connecting.
- Shape and parser can still disagree on a statement neither test
  covers. The direction of a disagreement matters: core is the more
  conservative (a `$out` key anywhere, any unknown call, any command it
  doesn't list is a write), and on a read-only connection the adapter
  checks the real command again, so a disagreement can cost a needless
  confirmation, not a write on a read-only connection.
- A command that only reads but isn't listed (there are many
  diagnostic commands) is refused in read-only mode until it is added
  to the list; the message names it.
