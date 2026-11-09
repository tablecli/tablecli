# Milestone 3 — feedback round: terminal-safe keys, mouse, layout, robustness

User feedback after milestone 2, split into tasks. Done in order; each ends
with tests, a CHANGELOG entry and its own commit(s).

| # | Task | Status |
|---|---|---|
| 3.1 | Don't hijack terminal/readline Ctrl keys (`Ctrl+W`, `Ctrl+U`, …) | Planned |
| 3.2 | Tree navigation: arrows and vim keys only, no extra shortcuts | Planned |
| 3.3 | Readable contrast for the mode badge and tab names | Planned |
| 3.4 | One "Connections" button; create connections from its modal | Planned |
| 3.5 | Click result cells (select, double-click to view, wheel) | Planned |
| 3.6 | Scrollbars on results, catalog and editor | Planned |
| 3.7 | Resizable panes (mouse drag + keys), persisted in `state.db` | Planned |
| 3.8 | Connection form: dropdowns for database type and choices, full mouse support | Planned |
| 3.9 | Autocomplete tables, schemas and columns without expanding the catalog | Planned |
| 3.10 | Secrets on headless Linux: kernel keyring fallback + `password_command` | Planned |
| 3.11 | Memory: measure it and cap result memory (avoid another terminal SQL IDE-style OOM) | Planned |

## 3.1 Terminal-safe keys

Over SSH and in shells, `Ctrl+W` (delete word), `Ctrl+U` (delete to line
start), `Ctrl+A`/`Ctrl+E` (line start/end), `Ctrl+K`, `Ctrl+B`/`Ctrl+F`,
`Ctrl+T` (transpose), `Ctrl+R`, `Ctrl+J` are editing muscle memory.

- Remove app-level `Ctrl+W` (close tab), `Ctrl+T` (new tab), `Ctrl+B`
  (catalog), `Ctrl+J`/`Ctrl+R` (run). ⌘ versions stay (⌘ is Super, never a
  terminal editing key); NORMAL-mode letters stay.
- Text inputs (editor, form fields, filters, rename) implement readline
  editing: `Ctrl+W`, `Ctrl+U`, `Ctrl+K`, `Ctrl+A`/`Ctrl+E`, `Ctrl+B`/`Ctrl+F`,
  `Ctrl+D`, `Ctrl+H`.
- Running stays on `⌘↵`, `Ctrl+↵` (kitty-protocol terminals), `Alt+↵`, and
  `r` in NORMAL mode.

## 3.2 Tree navigation

`h`/`l` are the vim equivalents of `←`/`→` (collapse/expand, like a file
tree) — not separate shortcuts. Hints and help say "←→ / hl"; `Space` toggle
is dropped.

## 3.3 Contrast

Mode badge and tabs use high-contrast pairs (dark text on bright
backgrounds, light text on dark) that stay readable on light and dark
terminal themes.

## 3.4 One Connections button

Remove the top bar's `+ New`; the Connections modal has the "New connection"
action (and `n` still opens the form directly).

## 3.5 Mouse in results

Click a cell to select it; double-click opens the cell viewer; wheel scrolls
rows, Shift+wheel scrolls columns; clicking a header selects the column.

## 3.6 Scrollbars

Thin scrollbars (ratatui `Scrollbar`) on the results (vertical and
horizontal), catalog and editor, only when content overflows. Clicking the
track jumps there. (another terminal SQL IDE/Textual draws scrollbars on every scrollable
widget; we follow that, kept minimal.)

## 3.7 Resizable panes

Drag the catalog/editor border and the editor/results border with the mouse;
keyboard: `<` `>` catalog width, `+` `-` editor height (NORMAL mode). Sizes are
stored in `state.db` (a `settings` table) and restored at startup.

## 3.8 Connection form dropdowns and mouse

`Enter`/`Space` or a click on the database type (and any choice field) opens
a dropdown list; arrows/click choose. Clicking a field focuses it; Save,
Test and Cancel are clickable buttons.

## 3.9 Autocomplete without expanding

After connecting, schemas and relations are prefetched in the background
(not expanded in the tree). Columns of tables named in the current statement
are loaded on demand and suggested unqualified, ranked first.

## 3.10 Headless Linux secrets

The Secret Service needs a D-Bus session and a keyring daemon, which a VPS
over SSH usually lacks. Fallback chain on Linux: Secret Service → kernel
keyring (keyutils: always available, no daemon, cleared on reboot) → memory.
Plus a `password_command` option for any connection (e.g. `pass show db/prod`,
`op read …`, `vault kv get …`): the password comes from that command's
output, nothing is stored.

## 3.11 Memory

- Show the process' resident memory (RSS) in the status bar.
- Cap the memory a result can use (default 256 MiB, `--max-result-mb`),
  estimated per value; past it the query stops and the result is marked
  truncated, instead of the process being killed by the OOM killer
  (cf. another terminal SQL IDE#875).
- A test that streams a large result and checks the cap holds.
