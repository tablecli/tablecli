# Milestone 6 — plugins: external adapters as processes

Goal: adapters that live outside the tablecli binary, as separate executables
speaking a small documented protocol. Heavy drivers (DuckDB, ODBC, Oracle…)
stop bloating the main binary, and adapters can be written in any language.

| # | Task | Status |
|---|---|---|
| 6.1 | Protocol v1 + `tablecli-plugin` crate: host (`PluginAdapter`) and server (`serve`) | Done |
| 6.2 | Discovery and a runtime registry (built-ins + plugins) | Done |
| 6.3 | DuckDB as a first-party plugin (`tablecli-duckdb`), main binary without DuckDB | Done |
| 6.4 | Packaging: release archives, Homebrew, Nix ship the plugin next to `tablecli` | Done |
| 6.5 | Protocol spec (`docs/plugins.md`) and a reference plugin in Python, tested | Done |
| 6.6 | ODBC adapter (`odbc-api`), as a plugin | Done (build with `--features odbc-plugin`; deliberately not in releases, see docs/usage.md#odbc) |

## Why processes

| | In-process (today) | Plugin process |
|---|---|---|
| Binary size | everything linked in (DuckDB ≈ 80% of 59 MB) | main binary ≈ 10 MB; plugins installed alongside or on demand |
| Languages | Rust only | anything that reads/writes JSON lines |
| Crash isolation | a driver crash kills the UI | the plugin dies, the connection reports "closed" |
| Cost | none | one process per connection, rows serialised as JSON |

Dynamic libraries (`dlopen`) were rejected: no stable Rust ABI, `unsafe`
(denied workspace-wide), and a crashing driver still takes the UI down.
WASM was rejected for now: database drivers need sockets, files and native
libraries (DuckDB, ODBC) that WASI doesn't offer yet.

Built-in stay: SQLite, Postgres, MySQL (small, pure Rust or tiny C, everyday
use, must work with zero setup). DynamoDB stays built in for now.

## 6.1 Protocol v1

The host starts `<plugin> --tablecli-plugin` with piped stdin/stdout (stderr
goes to the tablecli log). Messages are **JSON, one object per line**
(UTF-8, `\n`-terminated), so plugins need nothing beyond a JSON library.

Requests carry an `id`; responses echo it with `result` or `error`.
Notifications have no `id`. Streaming responses send `event` lines before
the final `result`.

| Method | Params | Result |
|---|---|---|
| `hello` | `protocol: 1` | `protocol`, `adapter` (id, name, dialect, capabilities, url_schemes, file_extensions, options) |
| `parse_target` | `target` | `{values, secrets}` or `null` |
| `connect` | `values`, `secrets` | `{}` |
| `execute` | `sql`, `limit` | events `columns`, `rows`; then `{has_result_set, rows, truncated, rows_affected}` |
| `children` | `path` | catalog entries |
| `ddl` | `path` | string or `null` |
| `close` | — | `{}` (then the plugin exits) |
| `stop` (notification) | `id` | stop streaming that `execute` |
| `cancel` (notification) | — | cancel the running statement |

Values: JSON `null`, booleans, integers (`i64`/`u64`), floats with a
fraction, and strings are themselves; every other kind is tagged:
`{"t": "decimal" | "date" | "time" | "timestamp" | "timestamptz" | "interval" |
"uuid" | "json" | "bytes" (base64) | "list" | "other" | "float" (NaN/inf), "v": …}`.
Errors: `{"kind": "config" | "connect" | "query" | "cancelled" | "unsupported" |
"closed", "message": …}`.

Flow control: the pipe is the back-pressure (a plugin blocks writing when the
host stops reading). The host's `RowSink` still applies the row limit and the
memory cap; when it stops early the host sends `stop`.

Secrets travel over the pipe (private to the two processes), never in
arguments or environment variables, and plugins must not log them.

## 6.2 Discovery

Executables named `tablecli-<something>` (plus `.exe` on Windows) in, first
match wins:

1. `$TABLECLI_PLUGIN_PATH` (path list),
2. `<config dir>/plugins/`,
3. the directory of the `tablecli` executable (where releases, Homebrew and
   Nix put first-party plugins).

Each candidate is started once at startup for `hello` (≤ 2 s, in parallel);
failures are logged and skipped. A built-in adapter wins over a plugin with
the same id. `tablecli --adapters` lists both, marking plugins with their path.

## 6.3 DuckDB plugin

`tablecli-duckdb` is a second binary in the `tablecli` package
(`src/bin/tablecli-duckdb.rs`, feature `duckdb-plugin`): `serve(&DuckDbAdapter)`.
The existing adapter crate is reused unchanged. The in-process `duckdb`
feature stays for single-binary builds.

## 6.4 Packaging

dist puts every binary of the package in the archive, Homebrew's formula
installs them all to `bin/`, and Nix's `buildRustPackage` too — so the plugin
lands next to `tablecli` with no extra steps. Verified by unpacking the
release archive.

## 6.5 Spec and reference plugin

`docs/plugins.md`: the protocol for plugin authors. `examples/plugins/csv.py`:
a ~150-line Python plugin (CSV files as tables) exercising every method; the
integration tests run it when `python3` is available.

## 6.6 ODBC

`tablecli-odbc` adapter crate on `odbc-api` (MIT): typed columnar fetches
mapped to `Value` (no all-text shortcut), passwords injected from the secret
store (refused inside connection strings), served as the `tablecli-odbc`
plugin. Needs unixODBC on Linux/macOS (a runtime dependency of the plugin
only — tablecli itself keeps working without it). Tested in CI against
PostgreSQL through psqlODBC.

## Testing

- Unit: wire value round-trips (every `Value` kind, NaN, bytes, lists),
  message parsing, discovery rules.
- Integration (spawning the real `tablecli-duckdb`): hello, parse_target,
  connect, typed results, limit and memory cap, catalog, DDL, errors,
  cancel, stop, plugin crash, garbage output.
- Python reference plugin through the same host code.
- End-to-end: the TUI opening a `.duckdb` file through the plugin.
