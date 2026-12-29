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
| 4 | Tag `v0.3.5`, the release build | Done (2026-12-29): every job of the release build passed |
| 5 | Check what was published (installer on two Linux images and two architectures, macOS checksum, Homebrew) | Done (2026-12-29), below |

## What was checked after publishing

- The release is published, not a draft and not a prerelease, and is the
  latest one.
- The installer script, run in fresh `rockylinux:8` and `ubuntu:22.04`
  containers on amd64 and arm64: each installs a binary that reports
  `tablecli 0.3.5`.
- The macOS arm64 archive: its SHA-256 is the one in the Homebrew
  formula, and its binary reports `tablecli 0.3.5` and has `--diff`.
- The Homebrew formula is at 0.3.5.

Not checked: the Windows archive beyond its build, and the macOS x86_64
binary beyond its checksum in the formula.
