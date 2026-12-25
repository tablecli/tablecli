# Release 0.3.4

What has been merged since 0.3.3 (2026-12-15), released as a patch.

## What it carries

- `--connections`: the saved connections as a table, CSV, TSV, JSON or
  JSON Lines (name, adapter, environment), for scripts and pickers.
- `contrib/rex/`: a command-palette action and a connections pane for
  Rex (milestone 38). They need `--connections`, so they need this
  release.
- Schema diff (milestone 33, tasks 33.1 to 33.4): `:diff` compares two
  schemas of one connection or two on a page of its own, and puts the
  script that turns one into the other in a new editor tab.
- ClickHouse (milestone 39, tasks 39.1 and 39.2): an error is the
  server's message, the catalog opens the URL's database and hides
  inner tables, and the structure page shows engine, keys, sizes,
  parts, skip indexes, a view's query and a dictionary's source.
- The ClickHouse dashboard (milestone 39, task 39.3): Overview,
  Queries (kill a query), Merges, Mutations (kill one), Tables, Parts,
  Replication and its queue (only with replicated tables), Disks and
  Recent (slow and failed queries). Taken in on 2026-12-24, with two
  fixes found trying it: no row action on a dashboard page without rows
  (every database's dashboard), and the Recent page's `type` column as
  wide as its values; Replication and Queue are tested on a node that
  replicates.
- `Shift+Tab` goes to the previous pane (it went to the next one).
- Indexes on the structure page and in the schema diff are read and
  written as defined (a Postgres index's order, method, `INCLUDE` and
  predicate; a MySQL index's prefix lengths, `DESC` parts and type).
- Rows received before a statement's error are kept, on every database.
- Postgres URLs: `channel_binding` is honoured, and an option tablecli
  does not understand is named in a message, where it was dropped
  without a word (below).

## The Postgres URL fix

Hosted Postgres services hand out URLs ending in
`?sslmode=require&channel_binding=require`. tablecli read `sslmode` and
dropped the rest, so "require" was not enforced.

- `channel_binding` = `disable`, `prefer` (the default, as libpq) or
  `require`, from the URL and as a connection option in the form.
- Any other URL option is named once in a startup message
  ("URL options ignored: …", keys only); the connection still opens.
- Tried by hand on a Postgres with TLS: `require` connects with SCRAM,
  and is refused when the server authenticates without binding
  (password authentication) or when `sslmode` is `disable`. The test
  container has no TLS, so the success of `require` has no automated
  test.
- The documentation's Postgres examples say to put a URL with `?` or
  `&` in single quotes.

## Held for schema diff

Decided on 2026-12-23, after step 3: the tag waits for milestone 33's
`:diff` command and page (33.3 and 33.4). They were merged the same
day, with the ClickHouse work; steps 3 to 5 are run on the commit that
is tagged.

## The ClickHouse dashboard taken in

Decided on 2026-12-24: the dashboard (39.3), merged after the version
was set and not yet tagged, ships in 0.3.4. The notes' heading is
dated 2026-12-25, the day of the tag; step 3 was run again on the
commit that is tagged.

## Steps

| # | Step | Status |
|---|---|---|
| 1 | The Postgres URL fix on `main`, CI green | Done (2026-12-23) |
| 2 | Version 0.3.4 and its notes, in one commit | Done (2026-12-23); the ClickHouse dashboard added to them on 2026-12-24 |
| 3 | Checks before the tag (notes, the release plan the build makes) | Passed on 2026-12-23, and again on 2026-12-25 before the tag |
| 4 | Tag `v0.3.4`, the release build | Done (2026-12-25): every job of the release build passed |
| 5 | Check what was published (installer on two Linux images and two architectures, macOS checksum, Homebrew) | Done (2026-12-25), below |

## What was checked after publishing

- The release is published, not a draft and not a prerelease, and is the
  latest one.
- The installer script, run in fresh `rockylinux:8` and `ubuntu:22.04`
  containers on amd64 and arm64: each installs a binary that reports
  `tablecli 0.3.4`.
- The macOS arm64 archive: its SHA-256 is the one in the Homebrew
  formula, and its binary reports `tablecli 0.3.4` and has
  `--connections`.
- The Homebrew formula is at 0.3.4 with the four archives of this
  release.

Not checked: the Windows archive beyond its build, and the macOS x86_64
binary beyond its checksum in the formula.
