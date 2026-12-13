# 28. Movement keys of `[keys]` are translated into `h j k l` where keys arrive

- **Status:** Accepted (2026-12-13)

## Context

`[keys]` in `settings.toml` binds action names to extra keys
(`keymap.rs`). Moving is not an action: the catalog, the results grid,
the editor's NORMAL mode (and its vim grammar: counts, `d`/`y` with a
motion, `V`), the result views (diagram, chart, messages, dashboard) and
about ten lists that pop up each match `h j k l` (and the arrows) in
their own code, in some seventeen places. Someone on another keyboard
layout (Colemak-DH, whose home row puts `m n e i` where QWERTY has
`h j k l`) could bind actions but not move with the keys under their
fingers.

What a solution has to keep:

- Letters typed as text stay text: the editor in INSERT mode (and the
  modeless preset's editor, which always types), every one-line box, the
  connection form's fields, and yes/no questions (`n` must still answer
  no).
- The editor's grammar: `4n` and `dn` must do what `4j` and `dj` do.
- The user's action keys keep their precedence over built-in keys, and a
  new place that moves with `j` should not need to know about any of it.

## Decision

**Four names in `[keys]`, `move_left`, `move_down`, `move_up` and
`move_right`, each translated where key events enter the app
(`App::on_key`) into the built-in key it stands for**, before any handler
sees it.

- What a key means where it arrives is one decision,
  `App::key_context`: the open form (its fields are text, an open
  dropdown is a list), else the open overlay (`Overlay::key_context`, a
  `match` with no catch-all arm, so a new overlay has to decide), else
  the typing editor, else a pane in NORMAL mode. Three answers:
  `Commands` (the key becomes `h j k l`), `Typing` (a plain character is
  text; a chord or a key like `F7` becomes its arrow) and `Literal`
  (nothing is translated: text boxes, questions, and letter choices with
  nothing to move such as Copy as and About).
- A translated key skips the user's action lookup: with `move_down = "n"`
  and `start_typing = "j"`, `n` moves and `j` starts typing.
- A key bound both to a movement and to one of the user's actions is
  reported at startup; the action keeps the key in its pane (where the
  lookup would find it), the movement has it everywhere else.
- Arrows can't be given to a movement (they always move), nor `Ctrl+C`
  (it cancels a running statement whatever it is bound to). In text
  boxes nothing is translated, chords included, as `[keys]` actions
  don't act there either: their editing keys (`Ctrl+N`, `Ctrl+E`…) stay
  theirs.
- The four movements are listed in the action registry (Global), so the
  `?` menu shows them with the user's keys first; run from the menu or
  the palette they send the arrow.

## Alternatives

- **Make every movement an action and dispatch it through the keymap.**
  Each of the seventeen places would call the keymap instead of matching
  `j`, the vim code would take motions from actions inside its grammar,
  and the lists would each need a scope. It is the bigger change and it
  spreads the "where is text typed" question over every handler, where
  the translation answers it once. It stays possible later: the names
  in `[keys]` would not change.
- **Translate inside each handler** (a helper each match calls). The same
  number of edits as the first, and a new handler that forgets it is
  silently wrong.
- **A layout preset (`key_preset = "colemak-dh"`).** Fixed choices for
  one layout, where the four names serve any layout; a preset can be
  added on top of them if users ask.

## Consequences

- Code that moves with `j` needs nothing to work with a remapped key;
  code that adds an overlay has to say what its keys mean.
- A key bound to a movement hides what it did before, in every pane and
  list where letters are commands (`i` no longer starts typing in the
  editor). The action can be bound to the freed key (`start_typing =
  "l"`); a few commands have no action name: vim's `e`, a chart's `m`,
  the connections list's `n` and `e`, and the catalog menu's letters.
- The `?` menu and the palette list four more entries.
