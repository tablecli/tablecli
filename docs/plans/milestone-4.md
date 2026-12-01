# Milestone 4 — distribution: releases, installers, Homebrew

Goal: anyone can install tablecli with one command on macOS, Linux and
Windows, and every release is reproducible from a git tag.

| # | Task | Status |
|---|---|---|
| 4.1 | Release pipeline with `dist`: binaries for 5 targets, checksums, GitHub Releases on `v*` tags | Done |
| 4.2 | Installers: shell (macOS/Linux), PowerShell (Windows) | Done |
| 4.3 | Homebrew tap `tablecli/homebrew-tap`, formula published by the release job | Planned: the repository is public (2026-12-01); still needs the tap repository and the `HOMEBREW_TAP_TOKEN` secret |
| 4.4 | crates.io: `cargo install tablecli` (publish core, store, adapters, binary) | Blocked: final name |
| 4.5 | First release `v0.1.0`: CHANGELOG `[Unreleased]` → `0.1.0`, tag, verify installs | Pending |
| 4.6 | Nix flake: `nix run github:tablecli/tablecli`, `nix develop`; CI builds it on Linux and macOS | Done |
| 4.7 | Later: nixpkgs, homebrew-core, Scoop, AUR, winget | Backlog |

## 4.1 Release pipeline

[`dist`](https://opensource.axo.dev/cargo-dist/) (axodotdev) generates
`.github/workflows/release.yml` from `dist-workspace.toml`. Pushing a tag
`vX.Y.Z` builds, in parallel:

| Target | Runner | Notes |
|---|---|---|
| `aarch64-apple-darwin` | `macos-15` | Apple silicon |
| `x86_64-apple-darwin` | `macos-15-intel` | Intel Macs, native |
| `aarch64-unknown-linux-gnu` | `ubuntu-22.04-arm` | native (no cross toolchain for DuckDB's C++), glibc 2.35 |
| `x86_64-unknown-linux-gnu` | `ubuntu-22.04` | built on the oldest supported runner so the glibc requirement stays low (2.35) |
| `x86_64-pc-windows-msvc` | `windows-2022` | |

Artifacts are `.tar.xz`/`.zip` archives with the binary, licences, README
and CHANGELOG, plus `.sha256` files. Release notes come from the CHANGELOG
section matching the version. Builds use `[profile.dist]` (= release: fat
LTO, one codegen unit, stripped).

*Why dist:* it is the standard for Rust binaries (used by ruff, uv,
oranda…). It generates the CI, installers and Homebrew formula from one
config file, so we don't maintain hand-written release YAML. Alternatives:
hand-written workflow plus `cross` (more to maintain); GoReleaser (Rust
support is less mature).

*Why not musl static binaries:* DuckDB is bundled C++, which builds poorly
against musl. glibc builds on Ubuntu 22.04 cover current distributions; musl
can come later with a slim feature set.

## 4.3 Homebrew

`brew install tablecli/tap/tablecli`. The release workflow's `publish-homebrew-formula`
job commits `Formula/tablecli.rb` to `tablecli/homebrew-tap`, using a
fine-grained token stored as the `HOMEBREW_TAP_TOKEN` secret (contents:
write on the tap repo only). The formula downloads release assets, so the
main repository must be public first. homebrew-core needs notability
(stars, forks, a stable release) and comes later.

## 4.4 crates.io

`cargo install` builds from crates.io sources, so every workspace crate must
be published (`tablecli-core`, `tablecli-store`, the adapters, then
`tablecli`). Published names are permanent, so this waits until the name is
final.

## 4.6 Nix

`flake.nix` packages the binary with nixpkgs' `rustPlatform.buildRustPackage`
(from `Cargo.lock`; no extra system libraries, since drivers are pure Rust
or bundled C/C++), exposes it as the default app, and has a dev shell with
cargo, clippy, rustfmt and rust-analyzer. `.github/workflows/nix.yml` builds
and runs it on Linux and macOS whenever the flake or dependencies change.
Getting into nixpkgs itself (`nix-env -iA nixpkgs.tablecli`) comes after the
first stable release.
