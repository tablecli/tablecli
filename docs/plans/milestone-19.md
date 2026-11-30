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
| 19.4 | CI back on: free for public repositories, so every push and pull request runs it again; the `[skip ci]` and no-tags habits end; the Nix flake builds again (never passed CI since the SQLite link fix) and `nix run` goes back in the README | Planned |
| 19.5 | Version 0.1.0: crates.io name and publishing order checked, the Homebrew formula published by dist, release notes | Planned |

Notes:

- When the repository goes public (the owner's switch): turn on private
  vulnerability reporting (Settings → Code security), which SECURITY.md
  points to; GitHub offers it only for public repositories. Enable GitHub
  Discussions, re-enable `macos-latest` in `.github/workflows/nix.yml` (once
  minutes are free), and let CI run without `[skip ci]` to close 19.4.

- The owner checks S3 with a real bucket before 0.1.0; otherwise the
  README marks S3 support as new.
- After 0.1.0 the configuration format, the plugin protocol and
  `state.db` count as stable: changes stay backward compatible or bump
  the protocol and the migration, as they already do.
