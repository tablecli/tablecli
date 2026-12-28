# Release 0.3.5

What has been merged since 0.3.4 (2026-12-25), released as a patch. It
is not held for more features because 0.3.4's Linux builds carry zbus
5.19.0, which RUSTSEC-2026-0724 covers.

## What it carries

- ClickHouse (milestone 39, tasks 39.4 and 39.5): the plan as a tree,
  each read with the granules and parts its indexes leave; maintenance
  from a table's menu (optimize, drop, detach and attach a partition,
  stop and start merges) and a dictionary's (reload).
- ClickHouse is listed with the stable databases in the README. Tested
  on 25.8 on a single node; not on clusters or ClickHouse Cloud. Cell
  editing stays refused (39.6) and the recording is still to make
  (39.7).
- Schema diff (milestone 33, first slice of 33.6): `--diff` prints the
  script without the TUI, with an exit code that says whether the sides
  differ; a folder of SQL files, or one file, as a side on SQLite and
  DuckDB; the changed lines of a long definition marked on the page.
- Fixed: DuckDB's `main` is not a system schema (diagrams and diffs of
  a whole connection left its tables out); a DuckDB diff script names
  no database of the file opened, so it runs on a copy of another name;
  an unknown connection's message in `:diff`.
- zbus 5.19.1 (RUSTSEC-2026-0724), and two yanked crates replaced.

## Steps

| # | Step | Status |
|---|---|---|
| 1 | Everything above on `main`, CI green | Done (2026-12-29) |
| 2 | Version 0.3.5 and its notes, in one commit | Done (2026-12-29) |
| 3 | Checks before the tag (notes, the release plan the build makes) | Passed (2026-12-29): the build reports 0.3.5, the notes hold nothing a runner would mask, five archives and 16 artifacts, not a prerelease |
| 4 | Tag `v0.3.5`, the release build | Planned |
| 5 | Check what was published (installer on two Linux images and two architectures, macOS checksum, Homebrew) | Planned |
