# 09 — Execution polish and release build

## Scope
- Cancel running query (`Ctrl+C` / `Esc` while running) via `Canceller`.
- Run all statements in the buffer (`Ctrl+Shift+Enter` / `F6`), results of the
  last row-returning statement shown, others summarised.
- Query history in SQLite in the state dir (written before fetch), browsable
  overlay (`Ctrl+H`), insert into editor.
- Release profile: LTO, `codegen-units = 1`, `panic = "abort"`, `strip`; record
  binary sizes per feature set in the changelog.
- README with screenshots/asciinema, install instructions.
