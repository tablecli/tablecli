<p align="center">
  <img src="assets/logo.svg" alt="tablecli" width="96" />
</p>

<h1 align="center">tablecli</h1>

<p align="center">
  A fast, light terminal UI for databases. One portable binary.
</p>

<p align="center">
  <a href="https://tablecli.github.io">website</a> · <a href="#install">install</a> · <a href="#quick-start">quick start</a> · <a href="docs/usage.md">usage &amp; keys</a> · <a href="docs/benchmarks.md">benchmarks</a> · <a href="docs/comparison.md">comparison</a> · <a href="CHANGELOG.md">changelog</a>
</p>

---

![tablecli: catalog, editor with autocomplete, results, the JSON tree and the command palette](docs/demo/demo.gif)

> **Status:** 0.3.4, for macOS and Linux (Windows is a preview).
> Everything is tested against real servers. Since 0.1.0 the settings
> files and the plugin protocol stay compatible.

## Why tablecli?

[Harlequin](https://harlequin.sh) showed how good a SQL IDE in the terminal
can be, and tablecli owes it a lot. tablecli exists for one reason:
**nothing to install first**. It's a single binary (about 15 MB, no Python,
no runtime, no virtualenv) that starts instantly and runs the same on a
laptop, a server over SSH or a minimal container. Download it, point it at
a database, a folder of Parquet files or an S3 bucket, and go.

- 🪶 **Light on memory.** Written in Rust; results stream into a virtualised
  grid, so a big query won't eat your RAM. [Benchmarks](docs/benchmarks.md),
  and [how it compares](docs/comparison.md) with other terminal tools.
- ⌨️ **Keyboard first, mouse friendly.** `:` for every command, `?` for every
  key; click, scroll and resize anything.

## Databases

| Stable | Experimental | Planned |
|---|---|---|
| ✅ SQLite | 🧪 SQL Server | ⏳ Redis |
| ✅ PostgreSQL | 🧪 ClickHouse | ⏳ libSQL / Turso |
| ✅ MySQL / MariaDB | 🧪 DynamoDB | ⏳ Cloudflare D1 |
| ✅ DuckDB (and CSV, Parquet, JSON files) | 🧪 MongoDB (reads only, for now) | ⏳ BigQuery |
| ✅ Folders of data files | 🧪 Any ODBC source | ⏳ Snowflake |
| | 🧪 S3 buckets of data files | ⏳ Trino |

Experimental adapters work and are tested against real servers, but they
are newer and less used: expect rough edges, and please report them.

Adding one is [a small Rust crate](docs/adapters.md) or a
[plugin in any language](docs/plugins.md).

DuckDB comes as a separate, optional program next to `tablecli`:
`tablecli-duckdb`, about 47 MB, because it contains the whole DuckDB engine
(a C++ database; the tablecli code in it is about 1 MB, the S3 client
4 MB). It runs only when you open a DuckDB database, a data file, a folder
or a bucket, and a crash in it can't take the app down. For the lighter
install, delete `tablecli-duckdb`: everything else works.

MongoDB comes the same way, as `tablecli-mongodb` (about 5 MB, most of it
the MongoDB driver), which runs only when you connect to MongoDB. It
reads: browse collections with a filter, sort and count, documents in the
grid and as JSON trees, shell statements (`db.orders.find({…})`,
`aggregate`, …) in the editor with completion, structure, plans as trees
and exports. Writing comes next. See [MongoDB](docs/usage.md#mongodb).

## Features

- 🗂️ **Catalog:** browse and search tables and columns; structure, keys and
  definitions.
- 🧭 **ER diagrams:** the **Diagram** row under a connection draws its
  tables and their foreign keys right in the terminal; read a large schema
  around one table (one or two steps away), jump from table to table and
  back, and condense the boxes to keys or names. Find a table, open it,
  copy the Mermaid. Mermaid `erDiagram` files draw too, no database
  needed.
- ✍️ **Editor:** highlighting, schema-aware autocomplete, formatting, vim
  keys, history and saved queries; `EXPLAIN` as a tree with the step doing
  the most work marked on Postgres, MariaDB, SQLite and SQL Server.
- 📊 **Results:** sort, filter, follow foreign keys, edit cells, JSON as a
  tree, compare two results; a page per result set of a script.
- 🔀 **Schema diff:** `:diff public staging:public` compares two schemas,
  of one connection or two, table by table, and writes the script that
  turns one into the other; steps that lose data come commented out.
  A folder of SQL files can be a side (SQLite, DuckDB); `--diff` does it
  without the TUI, for CI.
- 📈 **Charts:** any result with a number is one click from a chart, lines
  over time or bars by name, guessed from its columns; choose what goes
  across and up, read exact values with a marker.
- 🩺 **Dashboard:** one click from any connection: sessions, who blocks
  whom, queries per second with a line over time, table and index sizes,
  slow queries; cancel a query or end a session from the row. Maintenance
  actions that say what they do and what they lock. Postgres, MySQL and
  MariaDB, SQLite and DuckDB; on ClickHouse, queries running (kill one),
  merges, mutations, parts, replication and recent slow queries.
- 📁 **Files and S3:** a folder or an S3 bucket in the catalog; CSV, Parquet
  and JSON files open like tables, partitions as one table, SQL across them.
- 📤 **Export:** copy or save as CSV, JSON, Markdown, `INSERT`s or Parquet.
- 🔌 **Connections:** SSH tunnels, Docker discovery, project connections
  shared in git.
- 🔒 **Careful with credentials:** passwords in the OS keychain, never in
  files; read-only mode; confirmation before writes on connections marked
  production (destructive ones on staging). Encryption follows each
  database's own default, and tablecli warns when a remote connection
  isn't encrypted or verified.
- 🎨 **Themes:** dark, light, nord, gruvbox, dracula, solarized; preview
  with `:theme`, change any colour.
- 🤖 **Scriptable:** `tablecli db -e "select …"`, or SQL piped in, prints CSV,
  JSON or a table.

![tablecli dashboard on Postgres: the overview with figures over time, sessions, a blocked query freed from the Locks page, and the Maintenance page](docs/demo/dashboard.gif)

![tablecli charts: revenue by week as a line with a marker reading a value, then revenue by category as bars](docs/demo/chart.gif)

![tablecli query plans: the estimated plan of a three-table join on Postgres as a tree with the heaviest step marked, then the analysed plan with time, rows and loops per step](docs/demo/explain.gif)

## Install

macOS and Linux:

```sh
# Homebrew
brew install tablecli/tap/tablecli
# or the installer script
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/tablecli/tablecli/releases/latest/download/tablecli-installer.sh | sh
# or Nix
nix run github:tablecli/tablecli
```

Or download an archive for macOS (Apple silicon, Intel) or Linux (x86_64,
arm64) from the [releases page](https://github.com/tablecli/tablecli/releases)
and keep `tablecli`, `tablecli-duckdb` and `tablecli-mongodb` side by
side. The macOS binaries aren't notarised by Apple: one downloaded with a
browser may be refused until its quarantine mark is removed (`xattr -d
com.apple.quarantine tablecli tablecli-duckdb tablecli-mongodb`);
Homebrew and the installer script don't set that mark.

The Linux binaries need glibc 2.28 or later: RHEL, Rocky and AlmaLinux 8
and 9, Amazon Linux 2023, Debian 11, Ubuntu 20.04 and anything newer.
Amazon Linux 2, Ubuntu 18.04 and CentOS 7 are older than that.

**Windows is a preview.** A build is published with every release and
passes the automated tests, but nobody has used it by hand yet. To try
it:

```sh
powershell -ExecutionPolicy Bypass -c "irm https://github.com/tablecli/tablecli/releases/latest/download/tablecli-installer.ps1 | iex"
```

From source (Rust 1.95 or newer):

```sh
cargo install --locked --git https://github.com/tablecli/tablecli tablecli
```

[Building from source](docs/usage.md#building-from-source) covers the
DuckDB, MongoDB and ODBC plugins and slimmer builds.

## Quick start

```sh
tablecli                              # the connections picker
tablecli --demo                       # a sample shop database to try it on
tablecli app.db                       # a SQLite file
tablecli postgres://me@localhost/app  # asks for the password if needed
tablecli 'postgres://me@db.example.com/app?sslmode=require'  # quote a URL with ? or &
tablecli sales.parquet                # CSV, Parquet, JSON files, through DuckDB
tablecli ~/data                       # a folder of data files
tablecli s3://bucket/sales            # an S3 bucket or prefix (AWS credentials as usual)
tablecli mongodb://me@localhost/shop  # MongoDB (reads only, for now)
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

Questions and ideas: [GitHub Discussions](https://github.com/tablecli/tablecli/discussions).
Bugs: [issues](https://github.com/tablecli/tablecli/issues).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state
otherwise, any contribution you submit shall be dual licensed as above,
without any additional terms or conditions.
