# tablecli

A fast, portable terminal UI for browsing databases — one tool for SQLite,
Postgres, DuckDB, MySQL and more. Written in Rust with [ratatui](https://ratatui.rs).

> **Status:** early development. The name is provisional.

![tablecli: catalog, editor with autocomplete, results and the cell viewer](docs/demo/demo.gif)

## Features

- **SQLite, PostgreSQL, MySQL/MariaDB, DynamoDB (PartiQL)** built in, and
  **DuckDB** as a plugin that ships alongside. DuckDB can query Parquet, CSV
  and JSON files directly (`select * from 'events.parquet'`).
- **Plugins:** any executable that speaks a small JSON protocol can add a
  database, in any language. See [docs/plugins.md](docs/plugins.md) and the
  Python example in [`examples/plugins`](examples/plugins).
- **Data catalog** — lazily loaded tree of databases, schemas, tables, views,
  columns, indexes, functions; preview rows, show DDL, insert names.
- **Query editor** with SQL syntax highlighting and autocomplete (keywords,
  tables, `table.` columns); runs the statement under the
  cursor, the selection, or the whole buffer.
- **Streaming results** in a virtualised grid: the first rows appear
  immediately and only visible rows are drawn. Typed values (NULLs, numbers,
  JSON, dates, arrays…), cell viewer, copy cell/row (OSC 52, works over SSH).
- **Cancel** running queries (Esc).
- **Bounded memory:** results stop at a row limit and a memory cap instead of
  exhausting RAM; current memory use is shown in the top bar.
- **Saved connections** in `~/.config/tablecli/connections.toml`;
  **passwords in the OS keychain** (macOS, Windows, Linux), never in files.
- **Tabs**: each with its own query and results; queries keep running in
  background tabs; tabs are saved per connection and restored when you
  reopen it.
- **Query history** (`H`).

## Install

> Prebuilt releases start with v0.1.0 (see
> [milestone 4](docs/plans/milestone-4.md)); until then, build from source.

```sh
# Homebrew (macOS, Linux)
brew install tgdn/tap/tablecli

# macOS / Linux installer
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/tgdn/tablecli/releases/latest/download/tablecli-installer.sh | sh

# Nix (Linux, macOS): run without installing, or install
nix run github:tgdn/tablecli
nix profile install github:tgdn/tablecli

# Windows (PowerShell)
powershell -ExecutionPolicy Bypass -c "irm https://github.com/tgdn/tablecli/releases/latest/download/tablecli-installer.ps1 | iex"
```

Archives for macOS (Apple silicon, Intel), Linux (x86_64, arm64, glibc 2.35+)
and Windows are attached to each [release](https://github.com/tgdn/tablecli/releases).

From source (Rust 1.88+):

```sh
cargo install --locked --git https://github.com/tgdn/tablecli tablecli
# or, from a clone:
git clone https://github.com/tgdn/tablecli && cd tablecli
cargo build --release --locked  # binary at target/release/tablecli
```

`--locked` builds with the exact dependency versions in `Cargo.lock`, the
ones that are tested.

This builds two binaries: `tablecli` (about 10 MB) and the DuckDB plugin
`tablecli-duckdb` (about 50 MB, since it compiles DuckDB from source). Keep
them in the same directory. Adapters are Cargo features:

```sh
# without DuckDB (no plugin binary)
cargo build --release --locked --no-default-features --features sqlite,postgres,mysql,dynamodb
# DuckDB inside one self-contained binary instead of a plugin
cargo build --release --locked --features duckdb
# also build the ODBC plugin (needs unixODBC: `brew install unixodbc`,
# `apt install unixodbc-dev`; built into Windows)
cargo build --release --locked --features odbc-plugin
```

**ODBC** reaches any database with an ODBC driver: SQL Server, Oracle, Db2,
Snowflake, Databricks, and so on. Put `tablecli-odbc` next to `tablecli` and
connect with a DSN or a connection string. The password goes in the Password
field, which is stored in the keychain, never in the connection string.

## Usage

```sh
tablecli                                   # opens the connections picker
tablecli app.db                            # SQLite file
tablecli analytics.duckdb                  # DuckDB file
tablecli duckdb:                           # in-memory DuckDB (query files)
tablecli postgres://me@localhost/app       # Postgres URL (sslmode=… supported)
tablecli mysql://root@127.0.0.1:3306/shop  # MySQL / MariaDB URL
tablecli dynamodb://eu-west-1?profile=dev  # DynamoDB (standard AWS credentials)
tablecli "odbc:DSN=warehouse"              # any ODBC data source (with the ODBC plugin)
tablecli "local pg"                        # a saved connection, by name
tablecli --limit 500 app.db                # cap rows per result (default 10000)
tablecli --max-result-mb 64 app.db         # cap memory per result (default 256 MiB)
tablecli --adapters                        # list adapters: built in and plugins
```

### Keys

tablecli is modal, like vim: in **INSERT** mode the editor takes
text; press `Esc` for **NORMAL** mode, where single keys are commands. The
badge in the bottom-left shows the mode, and `?` lists every key.

| Where | Keys |
|---|---|
| Anywhere (NORMAL) | `1` `2` `3` focus catalog/editor/results · `Tab` next pane · `?` keys · `q` quit (asks) · `c` connections · `H` history · `n` new connection · `t` new tab · `W` close tab (or click its `×`, or middle-click) · `T` rename tab · `[` `]` switch tabs · `B` toggle catalog · `<` `>` `+` `-` resize panes (or drag the borders) · `Esc` cancel running query |
| Any mode | `⌘↵` / `Ctrl+Enter` / `Alt+Enter` run · `Ctrl+C` cancel · `⌘T`/`⌘W` new/close tab · `⌘1`…`⌘9` jump to tab · `⌘B` toggle catalog · `Ctrl+Q` quit now · F-keys as aliases |
| Editor (INSERT) | readline keys (`Ctrl+W` word, `Ctrl+U` line, `Ctrl+A`/`E`, `Ctrl+K`, …) · `Ctrl+Z` undo · `Tab`/`Enter` accept suggestion · `↑↓` choose · `Esc` close popup, then NORMAL mode |
| Editor (NORMAL) | `i` `a` `o` type · `r` run statement/selection · `R` run all · `hjkl w b 0 $ g G` move · `u` undo |
| Catalog | `↑↓` (`j k`) move · `←→` (`h l`) collapse/expand · `Enter`/`o`/double-click open table in a new tab · `p` preview rows · `s` show DDL · `i` insert name · `r` refresh · `n` new connection · `e` edit · `S` save ad-hoc connection · `D` delete · `x` disconnect (closes an unsaved one) |
| Results | click a cell · double-click to view · wheel / Shift+wheel scroll · `h j k l` move · `PgUp PgDn` page · `g G` first/last row · `0 $` first/last column · `Enter` view cell · `y` copy cell · `Y` copy row |
| Connections list | `↑↓` (`j k`) select · click selects, double-click opens · `Enter`/`o` open · `e` edit (save, for a recent file) · `d` delete (remove, for a recent file; asks first) · `x` disconnect · `n` new · `/` filter · `Esc` close — or use the buttons |
| Cell viewer | `↑↓` `PgUp PgDn` scroll · `c` (or `y`) copy · `Esc` close |
| Connection form | click or `↑ ↓` field · `Enter`/click opens a dropdown · `← →` cycle · buttons Test/Save/Cancel · `⌘T` test · `Ctrl+S`/`⌘S` save · `Esc` cancel |

Terminal editing keys (`Ctrl+W`, `Ctrl+U`, `Ctrl+A`, …) are never taken over,
so they behave as in your shell — also over SSH. `⌘` is used for app
shortcuts, and `Ctrl+Enter`/`⌘↵` are distinguishable
from Enter, in terminals that support the kitty keyboard protocol (kitty,
WezTerm, Ghostty, iTerm2 with CSI u). The other bindings work everywhere.

### Where things are stored

| What | Where |
|---|---|
| Saved connections (no secrets) | `$TABLECLI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/tablecli`, else `~/.config/tablecli/connections.toml` |
| Passwords | OS credential store, service `tablecli`: macOS Keychain, Windows Credential Manager, Linux Secret Service — or the Linux kernel keyring on headless servers (cleared on reboot). Or set a **password command** on the connection (`pass show db/prod`, `op read …`) and nothing is stored |
| Query history and other state | `$TABLECLI_STATE_DIR`, else `$XDG_STATE_HOME/tablecli`, else `~/.local/state/tablecli/state.db` (SQLite) |
| Debug log (only with `--log debug` or `TABLECLI_LOG=debug`) | `tablecli.log` in the state directory. It holds timings, row counts and errors, never secrets, connection settings or cell values |
| Crash reports | `crash-<time>.txt` in the state directory; the message after a crash says which file |

**Settings** live in `settings.toml` next to `connections.toml`. For now it
has one key, `theme = "auto" | "dark" | "light"`. `auto` (the default) asks the
terminal for its background colour, so light terminals get the light theme.
`--theme` overrides it for one run.

`tablecli --paths` prints these locations; `tablecli --version` adds the
version and compiled adapters.

## Adding a database

A new database is one small crate implementing two traits — see
[`docs/adapters.md`](docs/adapters.md). The SQLite adapter is the reference.
That crate can be built into tablecli or shipped as a plugin. A plugin can
also be written in any other language; see [`docs/plugins.md`](docs/plugins.md).

Inspired by a terminal SQL IDE,
other tools and
simple browsers.

## Documentation

- [Architecture](docs/architecture.md)
- [Plans and backlog](docs/plans/README.md)
- [Decision records](docs/decisions/README.md)
- [Changelog](CHANGELOG.md) — every change and the reason for it

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise,
any contribution you submit shall be dual licensed as above, without any
additional terms or conditions.
