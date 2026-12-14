# The ER diagram of a schema. See docs/demo/README.md.
#
#   vhs docs/demo/erd.tape                      # run from the repository root
#
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/erd.gif

Require tablecli
Require sqlite3

Set Shell "bash"
Set Theme "Catppuccin Mocha"
Set FontSize 16
Set Width 1440
Set Height 864
Set Padding 20
Set TypingSpeed 60ms
Set CursorBlink false

# --- Setup (hidden): isolated config/state, fresh demo database. ----------
Hide
Type 'export TABLECLI_CONFIG_DIR=$(mktemp -d) TABLECLI_STATE_DIR=$(mktemp -d) DEMO_DIR=$(mktemp -d)'
Enter
Type 'sh docs/demo/make-demo-db.sh "$DEMO_DIR/shop.db" >/dev/null && cd "$DEMO_DIR" && clear'
Enter
Sleep 1s
Show

Type "tablecli shop.db"
Sleep 300ms
Enter
Sleep 2.5s

# --- `:erd` draws every table and its foreign keys; the editor holds the same
# diagram as Mermaid text. The app starts in INSERT mode: Esc first. ----------
Escape
Sleep 500ms
Type ":"
Sleep 600ms
Type@150ms "erd"
Sleep 800ms
Enter
Sleep 3s
# `z` zooms the pane to the whole window.
Type "z"
Sleep 3s

# --- `/` finds a table and outlines it; `a` redraws the diagram around it,
# one step away; `b` goes back. ------------------------------------------------
Type "/"
Sleep 600ms
Type@150ms "items"
Sleep 1s
Enter
Sleep 2s
Type "a"
Sleep 3.5s
Type "b"
Sleep 2.5s

# --- `d` chooses what a box shows: here, only the keys. ----------------------
Type "d"
Sleep 1.5s
Type "j"
Sleep 800ms
Enter
Sleep 3.5s

# --- Enter on the outlined table opens its rows in a new tab. ----------------
Type "/"
Sleep 600ms
Type@150ms "cust"
Sleep 1s
Enter
Sleep 1.5s
Enter
Sleep 4s

# --- Quit (hidden). -----------------------------------------------------------
Hide
Type "q"
Sleep 500ms
Type "y"
Sleep 1s
