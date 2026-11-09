# 0006 — TOML profiles in an XDG-style config dir, also on macOS

- **Status:** Accepted (2026-11-09)

## Context
Profiles must be easy to read, edit by hand and keep in dotfiles. Rust's
`directories` crate maps macOS config to `~/Library/Application Support`, which
terminal users rarely look at; most CLI tools (gh, another terminal SQL IDE, other tools) use
`~/.config`.

## Decision
- Config dir: `$TABLECLI_CONFIG_DIR`, else `$XDG_CONFIG_HOME/tablecli`, else
  `~/.config/tablecli` on macOS and Linux; `%APPDATA%\tablecli` on Windows.
  Computed by hand, no extra crate.
- Profiles in `connections.toml`, with a `version` field for migrations. Written
  atomically (temp file in the same directory, `fsync`, rename) with `0600`
  permissions on Unix.
- TOML because it is human-friendly and is also the planned format for settings,
  keymaps and themes.

## Alternatives
- **JSON (other tools):** fine for machines, worse for hand-editing (no comments).
- **SQLite for everything:** good for history (planned), overkill for profiles.

## Consequences
- History and caches will go to the state/cache dirs following the same rules.
