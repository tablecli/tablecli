# Release 0.3.0

What has been merged since 0.2.2 (2026-12-07): MongoDB, reading
(milestone 34), as a second plugin shipped beside `tablecli`; status
reports to the terminal (milestone 37); and the fixes found on the way.
A minor version: a new database and a new executable in every archive.

| # | Step | Status |
|---|---|---|
| 1 | The archives with the MongoDB plugin: a trial run | Done |
| 2 | Checks before the version is set | Done |
| 3 | Set the version, with its release notes | Done |
| 4 | Tag, and watch the release build | Done (as 0.3.1) |
| 5 | Check what was published | Done |
| 6 | Say that it is out | Done |

## 1. The archives with the MongoDB plugin: a trial run

Every archive gains a third executable, `tablecli-mongodb`, built for
five targets it has never been built for in a release: the MongoDB
driver with rustls and a DNS resolver, cross-compiled for Apple
silicon, inside the `manylinux_2_28` containers for Linux, and for
Windows. `dist plan` lists it in each archive; that is a plan, not a
build. So it is tried as the glibc change was for 0.2.2: a draft pull
request whose only change is `pr-run-mode = "upload"`, which builds
every archive and both installers and publishes nothing. The pull
request is closed, not merged.

Done when, from the archives that run uploads:

- each of the five archives holds `tablecli`, `tablecli-duckdb` and
  `tablecli-mongodb`;
- on Linux, x86_64 and arm64, `tablecli-mongodb` asks for at most
  `GLIBC_2.28`, and in containers of Rocky Linux 8 and Debian 11
  `tablecli --adapters` lists the plugin and a `find` runs through it
  against a MongoDB server in another container;
- the macOS archive for Apple silicon does the same from a scratch
  directory;
- the installers and the Homebrew formula's text install the third
  executable.

Done on 2026-12-09, in a draft pull request (#2) whose release run
built all five targets and both installers and published nothing:

- each archive holds the three executables (`tablecli-mongodb` is 4.5 MB
  for Apple silicon, 5.0 and 5.8 MB for Linux arm64 and x86_64);
- on Linux, both architectures, the three executables ask for
  `GLIBC_2.28` at most; in containers of Rocky Linux 8 and Debian 11,
  `tablecli --adapters` lists both plugins, a `find` with a sort and an
  `aggregate` with `$group` run through `tablecli-mongodb` against a
  MongoDB 8 server in another container, and a DuckDB file opens: four
  runs, all right;
- the Apple silicon archive, from a scratch directory with settings of
  its own, lists the plugin beside it, runs a `find` against the server
  and refuses `insertOne`;
- the shell and PowerShell installers and the formula's text install
  `tablecli-mongodb`.

The Windows archive and the macOS one for Intel were built and not run.

## 2. Checks before the version is set

- **CI is green on `main`**, the Windows job included, and again on the
  commit the version is set on.
- **Nothing a 0.2.2 user has needs changing.** The settings file gains
  one optional key (`status_reports`); connections, the state database
  and saved diagrams keep their form. The plugin protocol is still
  version 1: a 0.2.2 `tablecli-duckdb` beside a 0.3.0 `tablecli`, and
  the other way round, work as before (`docs/plugins.md`).
- **The release notes say what is true about writing.** tablecli's own
  MongoDB features only read and the shell's methods that write are
  refused, but a server command and an `aggregate` ending in `$out` or
  `$merge` are sent, behind the guards SQL has.

Done on 2026-12-09: CI was green on `main` (one Windows run failed on
a test of the state database that opens it from sixteen threads at once,
passed when run again and on the next commit: timing, not this
release's code). A 0.2.2 `tablecli-duckdb` beside the new `tablecli`,
and the new plugin beside a 0.2.2 `tablecli`, open a DuckDB file and run
a statement. The release notes carry the paragraph on what writes.

## 3. Set the version, with its release notes

One commit, as for 0.2.x: `version = "0.3.0"` in the workspace
`Cargo.toml` (the package and each internal dependency), `Cargo.lock`,
the README's status line, and a `## [0.3.0] - <date>` section in
`CHANGELOG.md`, which becomes the GitHub release notes.

## 4. Tag, and watch the release build

`git tag -a v0.3.0` on that commit once its CI run is green, then `git
push origin v0.3.0`. A failed job is fixed on `main` and the tag made
again only if nothing was published.

**The `v0.3.0` tag built nothing** (2026-12-09). Its release run planned
the five targets and skipped every build: GitHub dropped the plan job's
output because it "may contain secret", the release notes having a URL
with a user and a password as an example, and the job that makes the
release page ran all the same. Nothing installable was published; the
empty page was marked a prerelease within minutes, so that 0.2.2 stayed
the latest release, and the Homebrew formula was not touched. The trial
of step 1 could not have shown it: a pull request has no tag, so its
plan carries the unreleased notes.

The release is made again as **0.3.1**: the note reworded, a step in CI
that refuses such a URL in the release notes, and the plan the release
run makes read beforehand (`dist plan --tag=v0.3.1`: five targets, no
credentials). The `v0.3.0` tag is left where it is, and its page points
at 0.3.1. The steps below are done with 0.3.1.

## 5. Check what was published

- The release page has every archive, both installers and the notes.
- **The shell installer in fresh Linux containers** (Rocky Linux 8 and
  Debian 11, x86_64 and arm64): it installs the three executables,
  `tablecli --version` says 0.3.1, SQL piped in runs against a SQLite
  file, a DuckDB file opens through its plugin, and a MongoDB `find`
  runs through `tablecli-mongodb`.
- **MongoDB from the documentation alone, on the published build**
  (what milestone 34's last task left open): the macOS archive in a
  scratch directory with settings of its own, following the MongoDB
  section of `docs/usage.md` from its first command.
- **The Homebrew formula** in the tap is at 0.3.1 with the checksums of
  the published archives and installs `tablecli-mongodb`. Upgrading the
  installed copy is its owner's to do.
- `releases/latest` points at 0.3.1.

Done on 2026-12-09, on 0.3.1:

- the `v0.3.1` release run built the five targets and published; the
  page has the five archives, their checksums, both installers, the
  formula and the notes, and `releases/latest` points at it;
- the shell installer, in fresh containers of Rocky Linux 8, Debian 11
  and Ubuntu 22.04, x86_64 and arm64 (six runs): three executables
  installed, `tablecli --version` says 0.3.1, both plugins listed, a
  statement against SQLite, a DuckDB file through its plugin and a
  MongoDB `find` with a sort through `tablecli-mongodb` against a
  MongoDB 8 server in another container. (Debian 11's package mirror
  did not serve `curl` or `xz` that day, so the Debian runs used an
  image of Debian 11 that has them; the installer and the binaries were
  the published ones.);
- MongoDB from the documentation alone, with the published archive for
  Apple silicon in a scratch directory (its checksum the published
  one): the plugin listed, the server and documents of "A server to try
  it on", the URL of "Connecting" with its password prompt, the catalog,
  `orders` opened with Enter, the filters `total > 100` and
  `customer.city ~ os` with the statements the table gives, a `find`
  with a sort typed in the editor, `:explain analyze` with the tree the
  section shows, `updateMany` refused, and a write command refused with
  `--read-only`;
- the formula in the tap is at 0.3.1, its four checksums those of the
  published archives, and it installs `tablecli-mongodb`;
- the `v0.3.0` page, a prerelease without files, says it was never
  built and points at 0.3.1.

Not tried: the Windows archive and the macOS one for Intel (built, not
run); `brew upgrade` on a machine.

## 6. Say that it is out

A commit that marks this plan and milestone 34's last line done and
records the release in the changelog.

## Not in this release

- MongoDB writing (milestone 35) and its dashboard (milestone 36).
