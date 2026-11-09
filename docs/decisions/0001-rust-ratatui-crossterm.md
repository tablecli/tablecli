# 0001 — Rust + ratatui + crossterm

- **Status:** Accepted (2026-11-09)

## Context
The goal is one portable, fast, lightweight terminal tool for browsing many kinds
of databases. another terminal SQL IDE and other tools prove the concept in Python/Textual, but they
need a Python environment, start slowly and install drivers at runtime.

## Decision
Rust (edition 2024, stable toolchain) with [ratatui](https://ratatui.rs) 0.30 and
its default crossterm backend.

## Alternatives
- **Go + Bubble Tea:** comparable portability, weaker type system for the adapter
  and value model; the user explicitly asked for Rust.
- **termion / termwiz backends:** termion has no Windows support; crossterm is the
  ratatui default and works on macOS, Linux and Windows.

## Consequences
- A single static binary per platform; no runtime to install.
- Embedded engines (SQLite, DuckDB) compile from C/C++ sources, which costs build
  time but keeps the binary self-contained (see 0002).
