# Modeless key preset

Reference for the planned opt-in modeless key preset (see the roadmap in
[plans/README.md](../plans/README.md)): the keys GUI-style editors and
modeless terminal SQL tools commonly use, for users who don't want vim-like
modes.

## Keys

**App:** `ctrl+q` quit · `F1` help · `ctrl+p` command palette · `F2` focus
editor · `F5` focus results · `F6` focus catalog · `F7` keys panel · `F8`
history · `ctrl+b` / `F9` toggle sidebar · `F10` full screen · `F12` debug info ·
`ctrl+e` export · `ctrl+r` refresh catalog · `tab` / `shift+tab` next/previous
focus.

**Editor:** `ctrl+n` new buffer · `ctrl+w` close buffer · `ctrl+k` next buffer ·
`ctrl+enter` / `ctrl+j` run · `F4` format · `ctrl+s` save · `ctrl+o` open ·
`alt+e` external editor · `ctrl+f` find · `F3` find next · `ctrl+g` go to line ·
`ctrl+left/right` word · `home/end` line · `ctrl+home/end` document ·
`shift+`movement selects · `ctrl+a` select all · `ctrl+up/down` scroll ·
`ctrl+/` (`ctrl+_`) toggle comment · `ctrl+x` / `ctrl+c` cut/copy · `ctrl+u` /
`ctrl+v` / `shift+insert` paste · `ctrl+z` undo · `ctrl+y` redo ·
`shift+delete` delete line · `tab` / `shift+tab` indent/dedent.
Autocomplete: `up/down/pgup/pgdn` choose · `tab` / `enter` accept · `esc`
dismiss.

**Catalog:** `j` / `k` previous/next catalog tab · `ctrl+enter` / `ctrl+j`
insert name · `ctrl+c` copy name · `enter` select · `space` expand/collapse ·
`.` actions menu.

**Results:** `j` / `k` previous/next result tab · `ctrl+c` copy selection ·
`space` view cell · `ctrl+g` jump to column · `ctrl+left/right` row start/end ·
`ctrl+up/down` (`home/end`) column start/end · `tab` / `shift+tab` next/previous
cell · `ctrl+home/end` table start/end · `shift+`movement extends the
selection · `ctrl+a` select all.

**History:** `enter` use query (new buffer) · `esc` cancel · `ctrl+f` filters.

**No default key:** cancel query, change theme, transaction mode, commit,
rollback, show files, show S3, close all buffers.

## Conflicts with tablecli's model

- **Modes.** A modeless editor has none: printable keys always type in the editor. The
  preset needs the editor always in INSERT and single-letter commands only in
  the catalog and results, where this preset uses `j`/`k` to switch tabs
  (tablecli: move).
- **Terminal editing keys.** tablecli leaves them alone; the preset rebinds
  `ctrl+w`, `ctrl+u`, `ctrl+a`, `ctrl+k`, `ctrl+e`, `ctrl+n`, `ctrl+y`, and uses
  `ctrl+c` for copy (tablecli: cancel). The preset should say so when enabled.
- **F-keys.** tablecli: `F2`–`F4` focus panes, `F5`/`F6` run. Preset: `F2`
  editor, `F5` results, `F6` catalog, `F3` find next, `F4` format. `F1` and `F8`
  agree.
- **Tab** cycles panes in tablecli; in the preset it moves cells or indents.
- **Esc** leaves INSERT and cancels a query in tablecli; the preset only
  dismisses popups.
- `ctrl+j` (run) is free in tablecli and could be added to the default keys.
