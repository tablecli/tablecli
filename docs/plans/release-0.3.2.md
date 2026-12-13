# Release 0.3.2

What has been merged since 0.3.1 (2026-12-09), released as a patch: the
movement keys of `[keys]` (`move_left`, `move_down`, `move_up`,
`move_right`, ADR 0028), asked for by someone on another keyboard
layout, and the message that lists what went wrong while starting.

| # | Step | Status |
|---|---|---|
| 1 | Checks before the version is set | Done |
| 2 | Set the version, with its release notes | Done |
| 3 | Tag, and watch the release build | To do |
| 4 | Check what was published | To do |
| 5 | Say that it is out | To do |

## 1. Checks before the version is set

- **CI is green on `main`**, the Windows job included, on the merge of
  the change, and again on the commit the version is set on.
- **Nothing a 0.3.1 user has needs changing.** `settings.toml` gains
  four optional names in `[keys]`; a file without them behaves as
  before, `start_typing = "j"` alone included. Connections, the state
  database, saved diagrams and the plugin protocol (version 1) are
  untouched, and nothing in the build or the packaging changed, so the
  archives are not tried first this time.
- **One thing a 0.3.1 user will see:** a settings file with a mistake in
  it that went unnoticed now opens a message at each start until the
  mistake is corrected.
- **The plan the release run makes is read before the tag** (`dist plan
  --tag=v0.3.2`: five targets, nothing a runner would mask), after what
  happened to 0.3.0.

## 2. Set the version, with its release notes

One commit: `version = "0.3.2"` in the workspace `Cargo.toml` (the
package and each internal dependency), `Cargo.lock`, the README's status
line, and a `## [0.3.2] - <date>` section in `CHANGELOG.md`, which
becomes the GitHub release notes.

## 3. Tag, and watch the release build

`git tag -a v0.3.2` on that commit once its CI run is green, then `git
push origin v0.3.2`.

## 4. Check what was published

- The release page has the five archives, both installers and the
  notes, and `releases/latest` points at it.
- The shell installer in a fresh Linux container, x86_64 and arm64:
  `tablecli --version` says 0.3.2 and a statement runs.
- The change itself, on the published build: the archive for Apple
  silicon in a scratch directory, with the Colemak-DH settings of
  `docs/usage.md`, moves with them, and a mistake in `[keys]` is shown
  at start.
- The Homebrew formula in the tap is at 0.3.2 with the checksums of the
  published archives.

## 5. Say that it is out

A commit that marks this plan done and records the release in the
changelog.
