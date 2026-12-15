# Release 0.3.3

One fix since 0.3.2 (2026-12-14), released by itself as a patch because
of whom it stops: through PgBouncer in transaction pooling mode with
prepared statements, which is what Neon's pooled endpoints are, the
first table opened and every later one failed (or, with as many columns
of other types, showed wrong values). Someone connecting with the
connection string Neon shows first would have concluded that tablecli
does not work with their database.

| # | Step | Status |
|---|---|---|
| 1 | Checks before the version is set | Done |
| 2 | Set the version, with its release notes | Done |
| 3 | Tag, and watch the release build | To do |
| 4 | Check what was published | To do |
| 5 | Say that it is out | To do |

## 1. Checks before the version is set

- **CI is green on `main`** on the fix, the Windows job included, and
  the new test ran there against a PgBouncer container (three seconds on
  the Linux runner; skipped on Windows like the other container tests).
- **The fix was seen in the app**, not only in its test: through a
  PgBouncer 1.26 in transaction mode with `max_prepared_statements`, in
  front of Postgres 17, tables of three, five and one columns opened one
  after another and again, and the dashboard after a table, which is
  where 0.3.2 failed.
- **Nothing a 0.3.2 user has needs changing.** Settings, connections,
  the state database and the plugin protocol (version 1) are untouched,
  and nothing in the build or the packaging changed, so the archives are
  not tried first. The other commits since 0.3.2 are recordings and
  their scripts, and the README's link to the website.
- **Not checked:** a Neon database itself (the pooler was set up like
  Neon's, on a local server), and other poolers (Supavisor, PgCat).
- **The plan the release run makes is read before the tag** (`dist plan
  --tag=v0.3.3`: five targets, nothing a runner would mask).

## 2. Set the version, with its release notes

One commit: `version = "0.3.3"` in the workspace `Cargo.toml` (the
package and each internal dependency), `Cargo.lock`, the README's status
line, and a `## [0.3.3] - <date>` section in `CHANGELOG.md`, which
becomes the GitHub release notes.

## 3. Tag, and watch the release build

`git tag -a v0.3.3` on that commit once its CI run is green, then `git
push origin v0.3.3`.

## 4. Check what was published

- The release page has the five archives, both installers and the
  notes, and `releases/latest` points at it.
- The shell installer in a fresh Linux container, x86_64 and arm64:
  `tablecli --version` says 0.3.3 and a statement runs.
- The fix itself, on the published build: the archive for Apple silicon
  in a scratch directory, through a PgBouncer in transaction mode with
  prepared statements, opens tables of different shapes one after
  another.
- The Homebrew formula in the tap is at 0.3.3 with the checksums of the
  published archives.

## 5. Say that it is out

A commit that marks this plan done and records the release in the
changelog.
