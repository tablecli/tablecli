# README demo for tablecli. See docs/demo/README.md.
#
#   sh docs/demo/make-demo-db.sh /tmp/demo.db   # optional: check the script works
#   vhs docs/demo/demo.tape                     # run from the repository root
#
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/demo.gif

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

# --- Launch: catalog left, editor top, results bottom. ---------------------
Type "tablecli shop.db"
Sleep 300ms
Enter
Sleep 2.5s

# --- Catalog: expand the schema and a table, open it in a tab. -------------
# The app starts in the editor in INSERT mode; Esc for NORMAL mode first.
Escape
Sleep 500ms
Type "1"
Sleep 1s
# Cursor starts on the database: down past its Dashboard and Diagram rows to
# `main`, expand it, down to `orders`, expand its columns, then Enter opens
# the table in a new tab.
Type@250ms "jjj"
Sleep 400ms
Type "l"
Sleep 1.5s
Type@250ms "jjj"
Sleep 500ms
Type "l"
Sleep 2s
Enter
Sleep 2.5s

# --- Editor: write a query with autocomplete, run it. ----------------------
Type "2"
Sleep 800ms
Enter
Enter
Type "sel"
Sleep 800ms
Tab
Type " id, status, shi"
Sleep 1.2s
Tab
Type " from ord"
Sleep 1.2s
Tab
Type " where status = 'pending';"
Sleep 1s
Escape
Sleep 800ms
# NORMAL mode: `r` runs the statement under the cursor.
Type "r"
Sleep 2.5s

# --- Results: move around, view a JSON cell. -------------------------------
Type "3"
Sleep 600ms
Type@400ms "jjll"
Sleep 800ms
Enter
Sleep 2.5s
Escape
Sleep 1s

# --- Keys menu. -------------------------------------------------------------
Type "?"
Sleep 2.5s
Escape
Sleep 1s

# --- Command palette: every command and action, filtered as you type. -------
Type ":"
Sleep 1.5s
Type@150ms "comp"
Sleep 2s
Escape
Sleep 1s

# --- ER diagram: :erd draws the tables and their keys; / finds a table. -----
Type ":"
Sleep 600ms
Type@150ms "erd"
Sleep 800ms
Enter
Sleep 3s
Type "/"
Sleep 600ms
Type@150ms "items"
Sleep 1s
Enter
Sleep 2s
# `z` zooms the pane to the whole window, and back.
Type "z"
Sleep 3s
Type "z"
Sleep 1s

# --- Connections list. -------------------------------------------------------
Type "c"
Sleep 2.5s
Escape
Sleep 1s

# --- Quit (asks first). ------------------------------------------------------
Type "q"
Sleep 1.5s
Type "y"
Sleep 1.5s
