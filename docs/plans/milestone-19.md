# Milestone 19 — going public

Goal: the repository can be made public with nothing in it, or in its
history, that shouldn't be; a stranger finds a clear README, can install a
0.1.0 release from Homebrew or a script, and knows how to contribute and
report a vulnerability. Making the repository public is the owner's step,
not part of any commit.

| # | Task | Status |
|---|---|---|
| 19.1 | Audit the whole history (every commit, message and author): secrets, tokens, hostnames, IP addresses, personal paths and e-mail addresses, private notes; findings reported, any rewrite of history decided by the owner | Done |
| 19.2 | README for strangers: what it is in one screen, a fresh demo GIF, install without private-repo caveats, the comparison table the owner approves | Done |
| 19.3 | Project files: CONTRIBUTING, SECURITY, CODE_OF_CONDUCT, issue and pull request templates; Discussions | Done |
| 19.4 | CI back on: free for public repositories, so every push and pull request runs it again; the `[skip ci]` and no-tags habits end; the Nix flake builds again (never passed CI since the SQLite link fix) and `nix run` goes back in the README | Done |
| 19.5 | Version 0.1.0: crates.io name and publishing order checked, the Homebrew formula published by dist, release notes | Done, except crates.io, which is in the backlog |

Notes:

- The repository is public since 2026-12-01, and lives in the `tablecli`
  organization: `github.com/tablecli/tablecli` (the old address redirects).
  The Homebrew tap is `tablecli/homebrew-tap`, so the install command is
  `brew install tablecli/tap/tablecli`.
- Done since: private vulnerability reporting, secret scanning with push
  protection and Dependabot security updates are on; Discussions were
  already. The Homebrew tap and its token exist (4.3 waits for the first
  release that isn't a pre-release).
- 19.4 closed on 2026-12-01: CI passes on Linux and Windows (three runs in
  a row), and the flake builds and runs on Linux and macOS from the
  committed `flake.lock`. What the first runs found is in the CHANGELOG
  entries of that day. GitHub's arm64 macOS runners are scarce: the first
  macOS Nix job was cancelled before it got a runner and passed when run
  again.
- Until 0.1.0 is released, only `cargo install --git` and `nix run` can
  work: the installer scripts and the Homebrew formula come with the
  first release that isn't a pre-release.
- 0.1.0 was released on 2026-12-01, for macOS and Linux, with Windows
  as a preview. The Homebrew formula is in `tablecli/homebrew-tap`, and
  `releases/latest` points at it, so every install command in the README
  works. Not done: crates.io (`cargo install tablecli`), and the
  benchmark pages still show the numbers of 0.1.0-rc.3.
- 0.1.0-rc.4 was released from this repository on 2026-12-01 to try the
  release workflow before 0.1.0: all five targets built, and the shell
  installer and the binaries were tried on macOS (Apple silicon) and
  Linux (arm64). Left for 0.1.0 itself: the Homebrew job, which
  pre-releases skip, and someone running the Windows build by hand.

- The owner checks S3 with a real bucket before 0.1.0; otherwise the
  README marks S3 support as new.
- After 0.1.0 the configuration format, the plugin protocol and
  `state.db` count as stable: changes stay backward compatible or bump
  the protocol and the migration, as they already do.
