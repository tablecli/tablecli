# Milestone 2 — keyboard-first UX, tabs, more platforms

Goal: make tablecli feel keyboard-first — discoverable, mouse-friendly, no
function keys required — and add tabs that survive restarts. References:
keyboard-first terminal tools (numbered panels, `?`
keybinding menu, context hint bar, `q` to quit),
[Herdr](https://github.com/herdrdev/herdr) (keyboard *and* mouse first-class),
and an internal search TUI (vim-style INSERT/NORMAL modes, clickable toolbar
chips with underlined shortcut letters, mode badge in the hint line).

Tasks are done in order; each one ends with tests, a CHANGELOG entry and its
own commit(s). Status is updated here as tasks land.

| # | Task | Status |
|---|---|---|
| 2.1 | Modal keys: NORMAL / INSERT, no F-keys required | Done |
| 2.2 | ⌘ (Cmd/Super) works like Ctrl on macOS | Done |
| 2.3 | Top bar with clickable buttons + context hint bar | Done |
| 2.4 | `?` opens an actionable, searchable keybindings menu | Done |
| 2.5 | Connections modal (TablePlus-style), shown at startup without a target | Done |
| 2.6 | Recent connections in `state.db` | Done |
| 2.7 | Tabs: each tab owns an editor + results | Done |
| 2.8 | Double-click / Enter on a table opens it in a new tab | Done |
| 2.9 | Rename tabs | Done |
| 2.10 | Persist tabs per connection in `state.db` and restore them | Done |
| 2.11 | Editor autocomplete (keywords + catalog) | Done |
| 2.12 | Windows Credential Manager secret store | Done (verified in CI) |
| 2.13 | Linux Secret Service secret store | Done (verified in CI) |
| 2.14 | DynamoDB adapter | Done |
| 2.15 | Verify the MySQL adapter against a live server | Done (CI: MySQL 8.4, MariaDB 11) |

## 2.1 Modal keys: NORMAL / INSERT

- The editor has two modes. **INSERT**: keys are text. **NORMAL**: keys are
  commands everywhere. `Esc` leaves INSERT; `i`/`Enter` on the editor (or a
  click in it) enters INSERT.
- In NORMAL mode, single keys: `1` `2` `3` focus catalog /
  editor / results, `Tab`/`Shift+Tab` cycle panes, `?` help, `q` quit (asks
  for confirmation), `r` run in the editor, `c` connections, `H`
  history (`h` stays "left/collapse" in panes), `n` new connection.
- F-keys keep working as aliases but are no longer needed or advertised first.
- A mode badge (`NORMAL` / `INSERT`) leads the hint bar.

## 2.2 ⌘ works like Ctrl

- Enable the kitty keyboard protocol flags that report the Super modifier so
  terminals that support it (kitty, WezTerm, Ghostty, iTerm2 with CSI u) send
  ⌘ combinations to the app.
- Every Ctrl shortcut also accepts ⌘: `⌘↵` run, `⌘S` save (form), `⌘T`
  new tab, `⌘W` close tab, etc.
- Document that some terminals reserve certain ⌘ shortcuts for themselves.

## 2.3 Top bar and hint bar

- A one-line **top bar** with clickable buttons, each showing its shortcut
  with an underlined letter: `Connections (c)`, `+ New (n)`, `History (h)`,
  `▶ Run (r)`, `Help (?)`, plus the active connection.
- The bottom **hint bar** shows the mode badge and the keys for the focused
  pane (an options bar); hints are clickable where they map to an
  action. Errors/notices replace the hints for a few seconds.
- Pane titles show their number (`[1] Catalog`, `[2] Editor`, `[3] Results`).

## 2.4 Keybindings menu

- `?` opens a popup listing the actions for the focused pane, then global
  ones, each with its keys. Typing filters; `Enter` runs the selected action;
  clicks work.
- Introduces a named-action registry (one place mapping actions ↔ keys ↔
  labels), which the top bar, hint bar and help all render from — groundwork
  for configurable keymaps.

## 2.5 Connections modal

- Starting `tablecli` without a target opens a **connections modal**, like
  TablePlus: saved and recent connections (filterable list), `Enter` opens,
  `n` new, `e` edit, `D` delete (confirm), `Esc` closes.
- Also opened from the top bar and with `c`.

## 2.6 Recent connections

- `state.db` records when each saved connection (by profile id) and each
  ad-hoc file/URL target (without secrets) was last opened; the modal sorts by
  recency and shows "opened 2h ago".

## 2.7 Tabs

- A tab = editor + results + its own running query, bound to a connection.
- Tab bar above the editor: click to switch; `t`/`⌘T` new tab, `W`/`⌘W` close
  (confirm when it holds unsaved text), `[` `]` previous/next, `⌘1`…`⌘9`.

## 2.8 Open a table in a new tab

- Double-click a table/view in the catalog (or `Enter`/`o` on it) opens a new
  tab named after it with its preview query, and runs it.

## 2.9 Rename tabs

- `T` (or double-click a tab) renames it (`R` is "run all" in the editor).

## 2.10 Persist tabs per connection

- `state.db` stores each tab (connection, order, name, SQL text, cursor) and
  the active tab; changes are saved (debounced) and on exit. Reopening the
  connection restores its tabs and queries. Closing a tab deletes it.
- Ad-hoc connections are keyed by their target (path/URL without secrets).

## 2.11 Editor autocomplete

- Popup suggestions from SQL keywords and catalog names (schemas, tables,
  columns — loaded lazily, cached per connection); context-aware after `.`
  (`users.` → columns of `users`). `Tab`/`Enter` accept, `Esc` dismisses.

## 2.12 / 2.13 Secret stores for Windows and Linux

- `SecretStore` implementations using `windows-native-keyring-store` and the
  Linux Secret Service (`dbus-secret-service-keyring-store` or zbus), each
  target-gated; memory fallback stays when unavailable.

## 2.14 DynamoDB adapter

- PartiQL statements (`SELECT * FROM "table" WHERE …`), catalog of tables →
  key schema, attributes and indexes, values mapped from DynamoDB types,
  options for region / profile / endpoint (local DynamoDB), credentials via
  the standard AWS chain. Heavy SDK dependency → optional feature.

## 2.15 MySQL verification

- Run the integration tests against MySQL and MariaDB and fix what breaks.
