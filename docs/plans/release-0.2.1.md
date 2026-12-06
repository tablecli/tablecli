# Release 0.2.1

What has been merged since 0.2.0 (2026-12-04), released as a patch:
milestone 32, keys across schemas. Fixes and tests, nothing added that
needs learning; the settings files, the plugin protocol (still version
1) and the state database are untouched.

| # | Step | Status |
|---|---|---|
| 1 | Checks before the version is set | Done |
| 2 | Set the version, with its release notes | Done |
| 3 | Tag, and watch the release build | Done |
| 4 | Check what was published | Done |
| 5 | Say that it is out | Done |

## 1. Checks before the version is set

- **CI is green on `main`**, the Windows job included: it was on the
  last commit of milestone 32. It has to be green again on the commit
  the version is set on.
- **Nothing a 0.2.0 user has needs changing.** The changes since 0.2.0
  are in how keys are read from the catalog, how a diagram names its
  tables, two labels, and tests. No file that is saved (settings,
  connections, state, a saved diagram's Mermaid text) changed its form:
  a diagram saved by 0.2.0 reads back as the same diagram.

## 2. Set the version, with its release notes

One commit, as for 0.2.0: `version = "0.2.1"` in the workspace
`Cargo.toml` (the package and each internal dependency), `Cargo.lock`,
the README's status line, and a `## [0.2.1] - <date>` section in
`CHANGELOG.md`, which becomes the GitHub release notes, written from the
decision log of milestone 32.

## 3. Tag, and watch the release build

`git tag -a v0.2.1` on that commit once its CI run is green, then `git
push origin v0.2.1`: the tag starts `release.yml` (cargo-dist), as for
0.2.0. A failed job is fixed on `main` and the tag made again only if
nothing was published.

Done on 2026-12-06: CI was green on the version commit, the tag was
pushed, and every job of the release build passed the first time.

## 4. Check what was published

What 0.2.0 checked, and what this release is for:

- The release page has every archive, both installers and the notes.
- **The shell installer in a fresh Linux container** (Ubuntu 22.04,
  x86_64 and arm64): it installs, `tablecli --version` says 0.2.1, SQL
  piped in runs against a SQLite file.
- **The macOS archive**, downloaded to a scratch directory and run from
  there with settings and state of its own: on a SQLite file with a key
  of two columns, `o` runs a condition with both columns; on a DuckDB
  file with a copy of itself attached, through the plugin beside it, a
  key of two columns is read once.
- **The Homebrew formula** in the tap is at 0.2.1 with the checksums of
  the published archives. Upgrading the installed copy is its owner's
  to do.
- `releases/latest` points at 0.2.1.

Done on 2026-12-06, all five as written. The README's installer command
in fresh Ubuntu 22.04 containers (x86_64 and arm64) installed a
`tablecli` that says 0.2.1 and runs SQL piped in against a SQLite file.
The macOS archive (Apple silicon), unpacked in a scratch directory with
settings and state of its own: on a SQLite file, `o` on a key of two
columns runs `WHERE "region" = 'us' AND "sku" = 'A'`; on a DuckDB file
with a copy of itself attached, through the plugin beside it, `o` runs
`WHERE "sku" = 'A' AND "region" = 'us'` and shows the one row. The same
steps on the 0.2.0 archive repeat the condition once per database, so
the check tells the two versions apart. The formula's four checksums are
those of the release's archives.

## 5. Say that it is out

A commit that marks this plan done and records the release in the
changelog, as 0.2.0's did.

## Not in this release

- **Older Linux** (glibc before 2.34), which the 0.2.0 plan left for
  0.2.1. It changes how the release is built and still needs its trial
  run (a draft pull request that uploads archives, tried in those
  distributions' containers). Fixes that are ready do not wait for it:
  it goes into the release after its trial.
- Schema diff (milestone 33).
