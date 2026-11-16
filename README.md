<p align="center">
  <img src="assets/logo.svg" alt="tablecli" width="96" />
</p>

<h1 align="center">tablecli</h1>

<p align="center">
  A fast, light terminal UI for databases. One portable binary.
</p>

<p align="center">
  <a href="#install">install</a> · <a href="#quick-start">quick start</a> · <a href="docs/usage.md">usage &amp; keys</a> · <a href="docs/benchmarks.md">benchmarks</a> · <a href="CHANGELOG.md">changelog</a>
</p>

---

![tablecli: catalog, editor with autocomplete, results, the JSON tree and the command palette](docs/demo/demo.gif)

> **Status:** pre-release (0.1.0 release candidates). Things work and are
> tested against real servers; names and keys may still change.

## Why

- **One binary, no runtime.** About 15 MB, starts in 5 ms, nothing to
  install alongside it.
- **Light on memory.** Results stream into a virtualised grid: a million
  rows print in about 11 MiB, and the TUI holds 10,000 rows in under 15
  MiB. A row limit and a memory cap keep a big query from eating your RAM;
  on Postgres the server stops at the limit too.
  [Numbers and the script to rerun them](docs/benchmarks.md).
- **Keyboard first, mouse friendly.** `:` opens a command palette with
  every command and action, `?` lists every key, and everything can be
  clicked, scrolled and resized.

## Databases

| Built in | As a plugin |
|---|---|
| SQLite, PostgreSQL, MySQL / MariaDB, SQL Server, ClickHouse, DynamoDB | DuckDB (ships alongside; also opens CSV, Parquet and JSON files), any ODBC source |

A new database is [one small Rust crate](docs/adapters.md), or a
[plugin in any language](docs/plugins.md) speaking a small JSON protocol.

## What it does

- **Browse:** a lazy catalog of databases, schemas, tables, views and
  columns, cached so big schemas open at once; find anything by name;
  table structure with keys, indexes, checks and triggers; definitions
  shown formatted.
- **Query:** a SQL editor with highlighting, autocomplete that knows your
  tables, aliases and CTEs, formatting, vim-style editing, `EXPLAIN` as a
  tree, history and saved queries; tabs that keep running in the
  background.
- **Work with results:** sort, filter, hide and reorder columns, follow
  foreign keys both ways, edit cells and rows (applied after review), view
  JSON as a foldable tree, compare two result sets, copy as TSV, CSV,
  Markdown, JSON or `INSERT`s, export to CSV, JSON or Parquet.
- **Connect:** saved connections with folders, passwords in the OS
  keychain (never in files), SSH tunnels or any port-forward command,
  databases found in your Docker containers, and project connections and
  queries shared through git in `.tablecli/`.
- **Stay safe:** read-only mode, write protection per connection
  (confirm writes, warn on `UPDATE` without `WHERE`), a `prod` badge.
- **Script it:** `tablecli db -e "select …"` prints CSV, TSV, JSON or a
  table without the TUI.

## Install

Prebuilt binaries, installers and a Homebrew tap come with the first
release. Until then, build from source (Rust 1.88 or newer):

```sh
cargo install --locked --git https://github.com/tgdn/tablecli tablecli
```

[Building from source](docs/usage.md#building-from-source) covers the
DuckDB and ODBC plugins and slimmer builds.

## Quick start

```sh
tablecli                              # the connections picker
tablecli --demo                       # a sample shop database to try it on
tablecli app.db                       # a SQLite file
tablecli postgres://me@localhost/app  # asks for the password if needed
tablecli sales.parquet                # CSV, Parquet, JSON files, through DuckDB
tablecli "local pg"                   # a saved connection, by name
tablecli app.db -e "select * from users" > users.csv   # no TUI
```

| Key | Does |
|---|---|
| `:` | Command palette: every command and action |
| `?` | Every key for where you are |
| `Ctrl+Enter` (or `F5`) | Run the statement under the cursor |
| `Esc` / `i` | Leave / start typing in the editor |
| `1` `2` `3` | Catalog, editor, results |
| `c` / `n` | Connections / new connection |

Everything else, with settings and file locations, is in
[docs/usage.md](docs/usage.md).

## Contributing

Start with [the architecture](docs/architecture.md). Plans are in
[docs/plans](docs/plans/README.md), decisions in
[docs/decisions](docs/decisions/README.md), and the
[changelog](CHANGELOG.md) records every change and the reason for it.
[Benchmarks](docs/benchmarks.md) come with the script that produced them.

Questions and ideas: [GitHub Discussions](https://github.com/tgdn/tablecli/discussions).
Bugs: [issues](https://github.com/tgdn/tablecli/issues).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state
otherwise, any contribution you submit shall be dual licensed as above,
without any additional terms or conditions.
