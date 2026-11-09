# Milestone 5 — robustness and polish before going public

Following the ratatui app recipes (panic hooks, better panics, logging with
tracing, config directories, releasing) and the light-terminal question.

| # | Task | Status |
|---|---|---|
| 5.1 | Crash reports: friendly message + report file on panic (release), full backtrace (debug) | Done |
| 5.2 | Logging with `tracing` to a file in the state dir, off unless asked (`TABLECLI_LOG`) | Done |
| 5.3 | `tablecli --version` / `tablecli paths` show the config, state and log locations | Done |
| 5.4 | Light terminals: a light theme, auto-detected from the terminal background, overridable | Done |
| 5.5 | Release checklist: `cargo install --locked`, a VHS demo tape for the README GIF | Done (GIF published when the repo goes public) |

## 5.1 Crash reports

The panic hook already restores the terminal before the message prints (the
recipe's main point). Add, without a new dependency (a few lines, CLAUDE.md
rule 8):

- Release builds: print a short "tablecli crashed — please report it" message
  with the path of a report file written to the state dir
  (`crash-<unix time>.txt`: version, OS/arch, panic message, location,
  backtrace). Like `human-panic`, but without its dependency tree.
- Debug builds: the full `std::backtrace::Backtrace` on stderr (what
  `better-panic` gives, minus colours).
- The report never includes connection values or secrets; panic messages come
  from our own code, which never formats secrets (rule 7).

## 5.2 Logging

`tracing` + `tracing-subscriber` (`fmt` and `registry`; no `env-filter`, which
pulls a regex engine, replaced by the `Targets` filter, which parses
`info,tablecli_postgres=debug`). The log is written to `<state dir>/tablecli.log`
(truncated at each start), only when `TABLECLI_LOG` (or `RUST_LOG`) is set or
`--log <level>` is passed. A terminal UI can't log to stderr, so this is the
only way to see what happens inside. Logged: connections opened/closed (adapter
and label, never options or secrets), statements' timing and row counts (not
values), errors, and slow redraws. Adapters log through `tracing` too, so core
gains a small dependency (`tracing` has no UI or driver baggage).

## 5.3 Paths

`tablecli --version` prints the version, compiled adapters and the resolved
config/state/log paths (the recipe suggests this); `tablecli --paths` prints just
the paths for scripts (a flag, not a subcommand: `paths` could be a file or
connection name). Directories stay as decided in ADR 0006 (XDG layout on
macOS too, `TABLECLI_CONFIG_DIR`/`TABLECLI_STATE_DIR` overrides) rather than
the `directories` crate's `~/Library/Application Support`, which CLI users
find surprising.

## 5.4 Light terminals

Today: syntax colours use the 16 ANSI colours, so they follow the terminal's
palette, but the chrome (bars, buttons, cursor row, popups) uses fixed dark
256-colour backgrounds. On a light terminal the cursor row (`236`) under
default (dark) text is unreadable.

- `Theme::light()` alongside `Theme::dark()`: light backgrounds (e.g. 254/253/
  252) with dark text, same contrast targets (≥ 4.5:1), selection in a
  mid blue that works with white text.
- Auto-detection at startup: ask the terminal for its background colour
  (OSC 11, answered by iTerm2, kitty, WezTerm, Ghostty, Alacritty, GNOME
  Terminal, Windows Terminal…) with a ~100 ms timeout, falling back to
  `COLORFGBG`, then dark. Measured luminance decides.
- Override: `theme = "auto" | "dark" | "light"` in a new `settings.toml` (the
  first user setting; backlog "Customisation") and `--theme`.
- Tests render both themes with `TestBackend` and check contrast of the key
  pairs.

## 5.5 Release checklist (ratatui recipe)

Done already: `Cargo.lock` committed, licences, README with keys, size/speed
release profile (`lto = "fat"`, `codegen-units = 1`, `strip`, `panic = "abort"`;
`opt-level` stays 3, speed over size), automated GitHub Releases (dist rather
than release-plz: dist builds binaries and installers; release-plz automates
version bumps and crates.io, which can be added with 4.4).

To do: `cargo install --locked` in the README; a VHS tape (`docs/demo.tape`)
that records the README GIF against a generated demo database (published with
`vhs publish`, not committed). After going public: Awesome Ratatui, the
Ratatui Discord and forum.
