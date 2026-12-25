# Plugins

A plugin is an executable that gives tablecli a new kind of database. It can
be written in any language: tablecli starts it and talks to it over
stdin/stdout using JSON, one object per line. DuckDB (`tablecli-duckdb`)
and MongoDB (`tablecli-mongodb`, reads only for now) ship this way, in
the release archives, the installers, Homebrew and Nix, and
[`examples/plugins/tablecli-csv`](../examples/plugins/tablecli-csv)
is a complete plugin in about 200 lines of Python.

## Installing

Name the executable `tablecli-<name>` (`tablecli-<name>.exe` on Windows), make
it executable, and put it in one of these places, checked in order:

1. a directory listed in `$TABLECLI_PLUGIN_PATH`;
2. `<config dir>/plugins/` (`tablecli --paths` shows the config directory);
3. the directory containing the `tablecli` binary (where releases, Homebrew
   and Nix install first-party plugins).

`tablecli --adapters` lists the adapters it found, with each plugin's path,
and explains why any candidate was rejected. A built-in adapter wins over a
plugin with the same id. The first plugin found for an id wins over later
ones.

The first time tablecli sees a candidate it runs it once to ask for its
description (`hello`); a plugin has 5 seconds to answer. The answer is
kept in `plugins.json` in the state directory and used at later starts,
so a plugin isn't started again until one of its connections is opened or
its file changes (size or modification time), or tablecli is updated.
Then it runs one plugin process per open connection. While you develop a
plugin whose `hello` answer changes without the executable changing (a
script that imports other files), `touch` the executable or delete
`plugins.json`.

## Protocol (version 1)

tablecli starts the plugin as `tablecli-<name> --tablecli-plugin`:

- **stdin**: requests from tablecli.
- **stdout**: replies. Only protocol messages go here.
- **stderr**: anything else (logs, driver warnings). tablecli copies it to its
  debug log (`--log debug`), never to the screen.

Each message is one JSON object on one line, UTF-8 encoded and ended by
`\n`. Lines that aren't JSON are ignored, but a plugin shouldn't print
them.

### Requests, replies, events

A **request** has an `id` (an integer chosen by tablecli), a `method`, and
`params`:

```json
{"id": 4, "method": "execute", "params": {"sql": "select 1", "limit": 10000}}
```

The **reply** echoes the `id` and carries either a `result` or an `error`:

```json
{"id": 4, "result": {"has_result_set": true, "rows": 1, "truncated": false, "rows_affected": null}}
{"id": 4, "error": {"kind": "query", "message": "no such table: users"}}
```

A streaming request (`execute`) first sends **events**, which carry the same
`id` and an `event` field, and then its reply.

A **notification** has no `id` and gets no reply (`stop`, `cancel`).

Requests may arrive while others are still running, e.g. catalog requests
during a long query. Answer them in any order, but write each line in one
piece.

### Errors

```json
{"kind": "config" | "connect" | "query" | "cancelled" | "unsupported" | "closed" | "transaction_lost", "message": "…"}
```

The message is shown to the user as is: pass the database's own error text
through. `transaction_lost` says the session ended while a transaction was
open (the transaction is gone; tablecli stops showing one as open): a
plugin that reconnects on its own returns it rather than running the
statement on the new session.

### Methods

#### `hello`

The first request, always. `params`:
`{"protocol": 1, "messages": true, "documents": true}`. If you don't
speak that version, reply with a `config` error. `messages` says the
host takes `message` events during `execute` (see there); a host that
doesn't send it (tablecli 0.1.0) must get none. `documents` says the
host takes results whose rows differ, as documents do: `columns_added`
events, `absent` cells and `exact` values (see `execute`); a host that doesn't send it
(0.2.2 and earlier) must get neither. Both were added to version 1 in that
order, so a plugin that ignores them works as before. The result
describes the adapter:

```json
{
  "protocol": 1,
  "adapter": {
    "id": "csv",                       // lowercase letters, digits, - and _ (≤ 32)
    "name": "CSV files",
    "dialect": "sqlite",               // ansi | postgres | mysql | sqlite | duckdb | sqlserver | clickhouse | mongodb: quoting and statement splitting
    "capabilities": {"cancel": true, "ddl": true, "transactions": true,
                     "dashboard": false, "dashboard_own_connection": false,
                     "diagram": true},
    "url_schemes": ["csv"],            // targets like csv://… on the command line
    "file_extensions": ["csv"],        // targets like sales.csv
    "label": "{path:file}",            // optional: how to name a connection ({key}, {key:file})
    "describe": false,                 // optional: true if you answer `describe` (instead of `label`)
    "options": [
      {
        "key": "path", "label": "Folder or file",
        "kind": "path",                // text | port | integer | path | bool | secret | {"select": [["value", "Label"], …]}
        "required": true, "default": null,
        "placeholder": "./data", "help": "Every .csv file becomes a table"
      }
    ]
  }
}
```

The options drive tablecli's connection form, URL parsing and saved
connections. Options of kind `secret` (passwords, tokens) are stored in the
OS keychain and are never written to files.

**Several adapters in one plugin.** A plugin may serve more than one
adapter (the DuckDB plugin serves DuckDB and Files): its `hello` result
also lists all of them in `"adapters": [{…}, {…}]`, each described like
`adapter`, and tablecli shows each as its own database type. Every
session then names the one it wants: `params` of `hello` are
`{"protocol": 1, "adapter": "files"}`, and the plugin serves that adapter
for the rest of the session (`adapter` in the result is that one). An
unknown name is a `config` error. Without `adapter`, serve the first.
Plugins with one adapter can ignore all of this.

#### `parse_target`

`params`: `{"target": "data/sales.csv"}`. This turns a command-line target
into option values. tablecli only asks when the target's scheme or extension
is one you declared. The result is `{"values": {...}, "secrets": {...}}`, or
`null` if you don't accept the target. It may also carry `"notes": [...]`,
strings tablecli shows once when the target is opened (for example URL
options you ignore; never a secret). The answer should depend on the
target only: tablecli keeps it for the run and doesn't ask again for the
same target (an error or no answer isn't kept).

#### `describe`

Only sent if `hello` said `"describe": true` and gave no `label`.
`params`: `{"values": {...}}`. The result is a short name for a connection
with those values, e.g. `"warehouse"` or `"db.example.com/app"`. tablecli
asks once per set of values and keeps the answer for the run. It waits at
most 0.5 s, showing the first path option's file name or the first required
option meanwhile; an answer that comes later (up to 20 s, for a slow first
start) is used from then on. An error, or no answer, is kept too: that
fallback stays for the rest of the run.

#### `connect`

`params`: `{"values": {"path": "./data"}, "secrets": {"password": "…"}}`.
Defaults have already been applied and required options checked. Open the
connection; the result is `{}`. Each plugin process serves one connection.
Secrets arrive only here, over the pipe: never log them.

A plugin that reaches a server over the network may say how the
connection is protected, as learned when connecting, so that tablecli
warns about a remote connection that isn't encrypted or whose server
wasn't verified, as it does for its own adapters:

```json
{"transport": {"encryption": "none", "fix": "TLS: Verify full (tls=true)"}}
```

`encryption` is `none`, `unverified` (encrypted, certificate not checked)
or `verified`; `fix` names the setting that would encrypt and verify, as
the connection form and URLs name it. Without `transport` (files, or a
plugin that doesn't say), nothing is said.

#### `execute`

`params`: `{"sql": "…", "limit": 10000}`. `limit` is the maximum number of rows
the user wants, or `null` for no limit. Stream the result:

```json
{"id": 7, "event": "columns", "columns": [{"name": "id", "type": "integer"}, {"name": "name", "type": "text"}]}
{"id": 7, "event": "rows", "rows": [[1, "Ada"], [2, "Grace"]]}
{"id": 7, "event": "rows", "rows": [[3, "Linus"]]}
{"id": 7, "result": {"has_result_set": true, "rows": 3, "truncated": false, "rows_affected": null}}
```

- Send `columns` once, before any rows, even for an empty result. Statements
  without a result set (`INSERT`, `CREATE`) send no events and reply with
  `has_result_set: false` and `rows_affected` when known.
- Send rows in batches of a few hundred.
- Stop at `limit` rows. If more existed, say `truncated: true`.
- **Messages from the server** (a notice, a warning, the lines of a verbose
  maintenance command) go in `message` events, in the order they came
  between the rows, and only if `hello` said `"messages": true`:

  ```json
  {"id": 7, "event": "message", "severity": "NOTICE", "text": "vacuuming \"public.users\""}
  ```

  `severity` is the database's own word for it (`NOTICE`, `WARNING`,
  `INFO`, `Note`…), `text` the message (a detail or hint on lines of its
  own). tablecli keeps the first 1,000 messages of a statement, and at
  most 1 MiB of their text (one that doesn't fit is cut, and those after
  it are counted). A plugin that stops sending earlier may say
  how many more came with `"messages_dropped": n` in the result. Plugins
  built on `tablecli_plugin::server` do all of this themselves.
- **Rows that differ** (documents, items of a key-value store), only if
  `hello` said `"documents": true`. A field first seen after rows were
  sent becomes a column then, in a `columns_added` event; the rows sent
  before lack it, and the rows after have it, after the others:

  ```json
  {"id": 7, "event": "columns_added", "columns": [{"name": "extra", "type": "bool"}]}
  ```

  A field a row doesn't have is `{"t": "absent", "v": null}`, which is
  not a null: tablecli shows it blank and leaves it out of a JSON
  export. A value whose type the tags below don't keep in a JSON export
  is sent with its exact form in the source's own JSON, which tablecli
  writes in its place in a JSON or JSON Lines export (MongoDB's Extended
  JSON, so `mongoimport` reads it back as the same type); `v` is what is
  shown, in the usual encoding:

  ```json
  {"t": "exact", "v": {"t": "other", "v": "65a1b2c3d4e5f60718293a4b"}, "json": "{\"$oid\": \"65a1b2c3d4e5f60718293a4b\"}"}
  ```

  To a host that didn't say `documents`, plugins built on
  `tablecli_plugin::server` send the columns of `columns` only, a null
  for an absent cell, an exact value's `v`, and a `message` naming the
  fields not shown.
- You don't need flow control: when tablecli stops reading, your writes
  block.
- **Values:**

  | Kind | Encoding |
  |---|---|
  | NULL, booleans, strings | plain JSON |
  | Integers | plain JSON numbers (64-bit, signed or unsigned) |
  | Floats | plain JSON numbers with a fraction (`2.0`, not `2`) |
  | Everything else | `{"t": tag, "v": value}` |

  Tags: `decimal`, `date`, `time`, `timestamp`, `timestamptz`, `interval`,
  `uuid`, `json` and `other` take a text value. `bytes` takes base64. `list`
  takes an array of values. `float` takes `"NaN"` or `"inf"`. `absent`
  (with `"v": null`) is a field the row doesn't have, and `exact` (with
  `"json"`) a value with its source's own JSON, both sent only to a host
  that takes documents. Unknown tags display as text.

#### `stop` (notification)

`params`: `{"id": 7}`. tablecli has all the rows it wants (its row or memory
limit), so stop fetching and finish `execute` 7 normally.

#### `cancel` (notification)

The user pressed Esc or Ctrl+C: interrupt the running statement and fail it
with a `cancelled` error. Only sent if `capabilities.cancel` is true.

Set `capabilities.transactions` to true only if every `execute` runs on the
same database session and that session understands `BEGIN`, `COMMIT` and
`ROLLBACK`: tablecli then offers manual-commit mode and sends those
statements through `execute`. Absent means false.

A table's **structure** (`I` in the catalog) needs nothing from a plugin:
tablecli reads it with catalog queries through `execute`, chosen by the
`dialect` (SQLite pragmas, Postgres `pg_catalog`, SQL Server `sys` views, MySQL and others
`information_schema`). A plugin whose engine answers those gets it for free.

#### `children`

`params`: `{"path": [["schema", "main"], ["table", "users"]]}`. These are the
catalog nodes under a path; the root is `[]`. The result is an array of
entries:

```json
[{"name": "users", "kind": "table", "detail": "1.2k rows", "has_children": true}]
```

Kinds: `database`, `schema`, `folder`, `table`, `view`, `materialized_view`,
`foreign_table`, `column`, `index`, `function`, `procedure`, `sequence`,
`trigger`, `collection`, `dictionary`, `file`. Columns (`kind: "column"`, with the type as
`detail`) feed autocomplete. `"open": true` on an entry (optional) opens it
when its parent first loads: the database the connection was made to,
among the server's others.

#### `ddl`

`params`: `{"path": […]}`. The result is the object's definition as a string,
or `null`. Only requested if `capabilities.ddl` is true.

`capabilities.diagram` says the tables have keys tablecli can read to
draw an entity-relationship diagram (the catalog's **Diagram** row,
`:erd`): it reads them with SQL in the connection's dialect, as it does
for a table's structure. Set it to `false` for sources whose objects
aren't tables with keys; left out, it follows `ddl`.

#### `dashboard`

`params`: `{}`. The connection's dashboard: pages tablecli shows in a tab
of their own (who is connected, what runs, how busy and how big). Only
requested if `capabilities.dashboard` is true; a plugin built for an
earlier tablecli is never asked. With `capabilities.dashboard_own_connection`
also true, tablecli opens a second connection with the same settings for
the dashboard (another plugin process, through the same tunnel) and asks
it there, so the dashboard answers while a long query runs on the tab's;
without it, the dashboard uses the tab's connection. Asked once, when the
dashboard is first shown: write the pages for the server you reach (its
version, what is installed). The result is `null` for no dashboard, or:

```json
{"pages": [
  {"name": "Overview", "title": "The server at a glance", "about": "How busy and how big",
   "figures": {"sql": "SELECT …",
               "figures": [{"column": "used", "label": "Connections", "unit": "count",
                            "max": "max_connections", "counter": false}]}},
  {"name": "Sessions", "title": "Who is connected", "about": "One row per session",
   "rows": {"sql": "SELECT pid, …",
            "actions": [{"label": "Cancel the query", "about": "Stops what the session runs",
                         "statement": "SELECT pg_cancel_backend({pid})", "writes": true}]}},
  {"name": "Maintenance", "title": "…", "about": "…",
   "actions": [{"name": "Analyze", "about": "Refreshes the planner's statistics",
                "locks": "Nothing that blocks", "statement": "ANALYZE (VERBOSE)"},
               {"name": "Vacuum", "about": "Makes dead rows' space reusable",
                "locks": "Reads and writes go on", "statement": "VACUUM (VERBOSE) {object}",
                "scope": "table", "outside_transaction": true},
               {"name": "Refresh concurrently", "about": "…", "locks": "…",
                "statement": "REFRESH MATERIALIZED VIEW CONCURRENTLY {object}",
                "scope": "materialized_view",
                "only_if": "SELECT EXISTS (… {object_text}::regclass …)"}]},
  {"name": "Queries", "title": "…", "about": "…",
   "note": "Needs the extension pg_stat_statements: CREATE EXTENSION pg_stat_statements"}
]}
```

Each page has a `name` (its label), a `title`, an `about` line, and one
of:

- `figures`: a query returning one row, and how to show its columns. A
  figure's `unit` is `count`, `bytes`, `percent`, `seconds` or `text`;
  `max` names a column holding its maximum (drawn as a bar); a `counter`
  only grows and is shown as a rate between two readings, never as its
  value.
- `rows`: a query whose rows are shown in the grid (at most 1,000), and
  actions on a row. `{column}` in an action's `statement` is replaced by
  that column's value of the row, written as a literal by tablecli;
  `{{` and `}}` are braces. An action with `writes` (absent means true) is
  not offered on a read-only connection; every action asks before it
  runs.
- `actions`: maintenance actions, each with what it does (`about`) and
  what it locks (`locks`), in plain words: tablecli shows them, and the
  statement, and asks before it runs one as the user's own statement, in
  a tab on the tab's connection (it waits its turn, can be cancelled,
  shows the server's messages, is in the history; write the verbose form
  where your database has one). Optional, added in this order to version
  1, so a plugin that leaves them out works as before: `scope` is
  `database` (absent: the connection's database, listed on the page,
  whose `about` should name it), `table`, `materialized_view` or
  `dictionary` (listed from that object's menu in the catalog, `{object}`
  in the statement replaced by its qualified, quoted name, `{object_text}`
  by that name as a string literal, `{name_text}` and `{database_text}` by
  its own name and its database's as string literals; an unknown scope is
  left out); `outside_transaction` (true: it can't run inside a
  transaction, so tablecli never opens one for it and refuses while one
  is open); `only_if` (a query, with the same places, whose first value
  says whether the action is offered for that object); `choices` (a
  query, with the same places: the action is offered once for each of its
  rows, `{choice}` in the statement replaced by the row's first value as a
  string literal and its last value shown after the action's name; with
  no row it isn't offered). None is offered on a read-only connection.
- `note`: what the page needs and how to get it, shown instead of a page
  the role or the server can't give.

Every query must be a read that passes tablecli's read-only check as it
is. A page whose query fails shows the error in its place; the others
still work. A page of a kind tablecli doesn't know is left out.

#### `close`

Release everything and exit after replying `{}`. tablecli also closes your
stdin; treat end of input as `close`. A plugin that doesn't exit within two
seconds is killed.

### Run without tablecli

If started without `--tablecli-plugin`, print a short explanation to stderr
and exit with a non-zero status. To test a plugin by hand, pipe requests
into it:

```sh
printf '%s\n' '{"id":1,"method":"hello","params":{"protocol":1}}' | tablecli-csv --tablecli-plugin
```

## Writing a plugin in Rust

Implement `tablecli_core::Adapter` as for a built-in adapter (see
[adapters.md](adapters.md)), then serve it:

```rust
fn main() -> std::process::ExitCode {
    tablecli_plugin::server::main(&MyAdapter)
}
```

The same adapter crate can then be built into tablecli or shipped as a
plugin; DuckDB and MongoDB are both.
