# Changelog

Every change and every decision is recorded here, newest first, with the reason
behind it. Larger decisions link to a record in [`docs/decisions/`](docs/decisions/).
Format loosely follows [Keep a Changelog](https://keepachangelog.com); versions
follow [SemVer](https://semver.org) once releases start.

## [Unreleased]

### 2026-11-09 — Project start

- **Studied another terminal SQL IDE, other tools and simple browsers** before writing code; findings and
  what we copy/avoid are in `docs/research/reference-projects.md`.
  *Why:* the goal is to combine their best ideas, so their designs are the input.
- **Rust + ratatui + crossterm.** *Why:* one fast, portable, self-contained
  binary with strong typing. → [ADR 0001](docs/decisions/0001-rust-ratatui-crossterm.md)
- **Cargo workspace with one crate per adapter and a compile-time registry
  behind Cargo features.** *Why:* adding an adapter stays local to one crate,
  slim builds are possible, and there is no fragile dynamic plugin ABI.
  → [ADR 0002](docs/decisions/0002-workspace-and-adapter-registry.md)
- **Tokio + streaming `RowSink`; blocking drivers on dedicated threads.**
  *Why:* first rows paint immediately, memory is bounded, sync and async
  drivers share one contract. → [ADR 0003](docs/decisions/0003-async-streaming-execution.md)
- **Typed `Value` enum without chrono/decimal crates.** *Why:* type-aware
  display without heavy dependencies. → [ADR 0004](docs/decisions/0004-value-representation.md)
- **Secrets only in the OS keychain, keyed by a stable profile id.** *Why:* no
  plaintext passwords; renames don't touch the keychain.
  → [ADR 0005](docs/decisions/0005-secrets-in-os-keychain.md)
- **TOML profiles in `~/.config/tablecli` (XDG), also on macOS.** *Why:* where
  terminal users expect config, easy to hand-edit and version.
  → [ADR 0006](docs/decisions/0006-config-location-and-format.md)
- **Dual MIT / Apache-2.0 license.** *Why:* the project will be public; Rust
  convention. → [ADR 0007](docs/decisions/0007-licensing.md)
- **Milestone plans** in `docs/plans/` (foundation → SQLite → TUI → catalog →
  Postgres → DuckDB → MySQL → saved connections → polish). *Why:* build a
  usable vertical slice with one adapter before widening.
- **`CLAUDE.md` with `AGENTS.md` symlinked to it.** *Why:* one source of truth for
  every coding agent and human contributor.
- **Stable Rust toolchain pinned via `rust-toolchain.toml`** (developed on 1.99).
  *Why:* reproducible builds with rustfmt/clippy available.
