<p align="center">
  <img src="assets/logo.svg" alt="tablecli" width="96" />
</p>

<h1 align="center">tablecli</h1>

<p align="center">
  A fast, light terminal UI for databases. One portable binary.
</p>

<p align="center">
  <a href="#install">install</a> · <a href="docs/usage.md">usage &amp; keys</a> · <a href="docs/plugins.md">plugins</a> · <a href="docs/plans/README.md">roadmap</a> · <a href="CHANGELOG.md">changelog</a>
</p>

---

![tablecli: catalog, editor with autocomplete, results and the cell viewer](docs/demo/demo.gif)

> **Status:** early development.

- **Many databases, one tool:** SQLite, PostgreSQL, MySQL/MariaDB,
  SQL Server, ClickHouse and DynamoDB built in; DuckDB as a plugin that ships alongside (it queries
  Parquet, CSV and JSON files directly); any ODBC data source with the
  optional ODBC plugin.
- **Fast and light:** a 10 MB binary that starts instantly. Results stream
  into a virtualised grid, so the first rows show at once, and stop at a row
  limit and a memory cap instead of exhausting RAM.
- **Everything at hand:** a lazy catalog (schemas, tables, columns, indexes,
  DDL), a SQL editor with highlighting and autocomplete, tabs that keep
  running in the background and come back when you reopen a connection,
  query history, a cell viewer that pretty-prints JSON, and copy that works
  over SSH.
- **Keyboard and mouse:** modal like vim (`?` lists every key),
  with clickable buttons, tabs and resizable panes.
- **Safe with secrets:** passwords live in the OS keychain or come from a
  password command, never in config files or logs.
- **Extensible:** a database is one small Rust crate, or a plugin in any
  language that speaks a [small JSON protocol](docs/plugins.md).
- **Robust:** crash reports instead of a garbled terminal, an opt-in debug
  log, and light and dark themes picked from your terminal.

## Install

> Prebuilt releases, the installers and the Homebrew tap arrive with v0.1.0.
> Until then, [build from source](docs/usage.md#building-from-source).

```sh
brew install tgdn/tap/tablecli                                  # Homebrew (macOS, Linux)
curl -LsSf https://github.com/tgdn/tablecli/releases/latest/download/tablecli-installer.sh | sh
nix run github:tgdn/tablecli                                    # Nix
cargo install --locked --git https://github.com/tgdn/tablecli tablecli
```

Windows: `powershell -ExecutionPolicy Bypass -c "irm https://github.com/tgdn/tablecli/releases/latest/download/tablecli-installer.ps1 | iex"`.
Archives for macOS, Linux (x86_64, arm64, glibc 2.35+) and Windows are on the
[releases page](https://github.com/tgdn/tablecli/releases).

## Quick start

```sh
tablecli                                   # the connections picker
tablecli app.db                            # a SQLite file
tablecli postgres://me@localhost/app       # asks for the password if needed
tablecli analytics.duckdb                  # DuckDB, through the plugin
tablecli sales.parquet                     # CSV, Parquet, JSON files, through DuckDB
tablecli "local pg"                        # a saved connection, by name
tablecli --demo                            # a sample database to try it on
tablecli "local pg" -e "select * from users" > users.csv   # no TUI: print results
```

Press `n` to add a connection, `?` for keys. More in
[docs/usage.md](docs/usage.md): every key, where files are stored, settings,
and build options (including the ODBC plugin).

## Contributing

- [Architecture](docs/architecture.md) — read this first
- [Adding a database](docs/adapters.md) — one crate implementing two traits
- [Plugins](docs/plugins.md) — the protocol, and a Python example in
  [`examples/plugins`](examples/plugins)
- [Benchmarks](docs/benchmarks.md) — startup, memory and speed, with the script to rerun them
- [Plans and roadmap](docs/plans/README.md) · [Decision records](docs/decisions/README.md) ·
  [Changelog](CHANGELOG.md) (every change and the reason for it)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise,
any contribution you submit shall be dual licensed as above, without any
additional terms or conditions.
