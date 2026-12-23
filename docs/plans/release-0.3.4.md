# Release 0.3.4

What has been merged since 0.3.3 (2026-12-15), released as a patch.

## What it carries

- `--connections`: the saved connections as a table, CSV, TSV, JSON or
  JSON Lines (name, adapter, environment), for scripts and pickers.
- `contrib/rex/`: a command-palette action and a connections pane for
  Rex (milestone 38). They need `--connections`, so they need this
  release.
- The first three commits of schema diff (milestone 33) are in the
  source and reach nothing a user can run yet.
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
`:diff` command and page (33.3 and 33.4). Steps 3 to 5 are run again
then, on the commit that is tagged.

## Steps

| # | Step | Status |
|---|---|---|
| 1 | The Postgres URL fix on `main`, CI green | Done (2026-12-23) |
| 2 | Version 0.3.4 and its notes, in one commit | Done (2026-12-23) |
| 3 | Checks before the tag (notes, the release plan the build makes) | Passed on 2026-12-23; to be run again |
| 4 | Tag `v0.3.4`, the release build | Planned |
| 5 | Check what was published (installer on two Linux images and two architectures, macOS checksum, Homebrew) | Planned |
