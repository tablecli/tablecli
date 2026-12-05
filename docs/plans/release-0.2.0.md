# Release 0.2.0

What has been merged since 0.1.0 (2026-12-01), released as one version:
milestones 28 to 31. A minor version: new features, nothing removed, and
the settings files, the plugin protocol (still version 1) and the state
database stay compatible, as 0.1.0 promised.

| # | Step | Status |
|---|---|---|
| 1 | Checks before the version is set | Done |
| 2 | Set the version, with its release notes | Done |
| 3 | Tag, and watch the release build | Done |
| 4 | Check what was published | Done |
| 5 | Say that it is out | Done |

## 1. Checks before the version is set

- **CI is green on `main`**, the Windows job included: it was on
  2026-12-04, after two fixes to tests (line endings of the captured
  plans on Windows, a MySQL test that read a server counter too early).
  It has to be green again on the commit the version is set on.
- **0.1.0 and this build share settings and state, both ways.** Done on
  2026-12-04 with the 0.1.0 from Homebrew: tabs saved by 0.1.0 (a query,
  a diagram around a table) open in this build; tabs saved by this build
  (a diagram at two steps, a result shown as a chart, a dashboard) open
  in 0.1.0, which restores all five and shows the dashboard's tab as its
  query. No error either way.
- **A plugin written for 0.1.0 still works**: the protocol is version 1;
  `dashboard` and the `message` event are optional and sent only to a
  host that says it takes them. The plugin tests cover a host and a
  plugin of each kind.

## 2. Set the version, with its release notes

One commit, as for 0.1.0: `version = "0.2.0"` in the workspace
`Cargo.toml` (the package and each internal dependency), `Cargo.lock`,
the README's status line, and a `## [0.2.0] - <date>` section in
`CHANGELOG.md`, which becomes the GitHub release notes. Its draft:

> Four days after 0.1.0, mostly from what its first readers asked for.
>
> - **Dashboard:** one click from any connection: sessions, who blocks
>   whom, queries per second with a line over time, table and index
>   sizes, slow queries; a query cancelled or a session ended from its
>   row. Postgres, MySQL and MariaDB, SQLite and DuckDB. On a connection
>   of its own; nothing is polled in the background.
> - **Maintenance:** each database's own actions (`VACUUM`, `ANALYZE`,
>   `REINDEX`, …), each saying what it does and what it locks, on a
>   table or a database, confirmed before it runs.
> - **Charts:** any result with a number column as a line or bar chart,
>   a first chart guessed from the columns, the columns chosen from
>   labels on the chart.
> - **Query plans:** MariaDB's `EXPLAIN` and `ANALYZE` as a tree, like
>   Postgres, SQLite and SQL Server; Postgres steps named as Postgres
>   names them, with loops, workers and subplans; a long step wraps under
>   itself; the step that really took the most time is the one marked.
> - **Diagram:** a row in the catalog; three levels of detail; a table
>   with what is one or two steps around it, walked from table to table.
> - **Results:** columns use the width there is; `F` fits one column.
>   Notices and warnings from the server are shown.
> - **In a shell:** SQL piped in runs (`echo "select 1" | tablecli db`).
>   `Ctrl+C` asks to quit when there is nothing to cancel or copy, and a
>   second one leaves.
> - **Fixed:** a terminal window closed on tablecli could leave it
>   running at full CPU; characters typed with AltGr on Windows (`@`,
>   `{`, `[`) could not be typed; a plan of an unexpected shape could
>   crash SQLite's plan view.

The decision log keeps the detail. The section is written from it when
the version is set, so it says what is in the tree that day.

## 3. Tag, and watch the release build

`git tag -a v0.2.0` on that commit once its CI run is green, then `git
push origin v0.2.0`: the tag starts `release.yml` (cargo-dist), which
builds the five targets, the shell and PowerShell installers and the
Homebrew formula, and publishes the GitHub release. The build takes
about as long as 0.1.0's did; a failed job is fixed on `main` and the
tag made again only if nothing was published.

Done on 2026-12-04: CI was green on the version commit, the tag was
pushed, and every job of the release build passed the first time.

## 4. Check what was published

- The release page has every archive, both installers and the notes.
- **The shell installer in a fresh Linux container** (Ubuntu 22.04,
  x86_64 and arm64): it installs, `tablecli --version` says 0.2.0, a
  SQLite file opens, SQL piped in runs.
- **The macOS archive**, downloaded to a scratch directory and run from
  there: version, a SQLite file, the DuckDB plugin beside it.
- **The Homebrew formula** in the tap is at 0.2.0 with the checksums of
  the published archives. Upgrading the installed copy is its owner's
  to do.
- `releases/latest` points at 0.2.0.

Done on 2026-12-04, all five as written. The README's installer command
in fresh Ubuntu 22.04 containers (x86_64 and arm64) installed `tablecli`
and `tablecli-duckdb`, which said 0.2.0 and ran SQL piped in against a
SQLite file. The macOS archive (Apple silicon), unpacked in a scratch
directory with settings and state of its own, opened a SQLite file, ran
a DuckDB file through the plugin beside it, showed an analyzed plan from
a MariaDB 11.4 server as a tree, and left on a second `Ctrl+C`. The
formula's four checksums are those of the release's archives.

## 5. Say that it is out

A commit that marks this plan done and records the release in the
changelog, as 0.1.0's did. The readers who asked for something are told
by the project's author; the install line is the README's.

## Not in this release

- **Older Linux** (glibc before 2.34: RHEL 8, Debian 11, Ubuntu 20.04,
  Amazon Linux 2). Building the Linux targets in `manylinux_2_28`
  containers was investigated and has a config ready; it changes the
  release pipeline, so it gets a trial run of its own (a draft pull
  request that uploads archives, tried in those distributions'
  containers) and goes into 0.2.1.
- Schema diff (now milestone 33).
- Benchmarks and the comparison page are not measured again: nothing in
  this release changes start time or streaming.
