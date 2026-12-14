# Following a foreign key and editing rows. See docs/demo/README.md.
#
#   vhs docs/demo/edit.tape                     # run from the repository root
#
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/edit.gif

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

# --- Open `orders` from the catalog. The app starts in INSERT mode: Esc. ----
Escape
Sleep 400ms
Type "1"
Sleep 600ms
Type@200ms "jjj"
Type "l"
Sleep 800ms
Type@200ms "jjj"
Sleep 400ms
Enter
Sleep 2.5s

# --- `customer_id` is a foreign key (`→ customers` in its header): `o` opens
# the row it points to, in a new tab. -------------------------------------------
Type "3"
Sleep 600ms
Type "l"
Sleep 1.5s
Type "o"
Sleep 3s

# --- `e` edits a cell. The change stays in the grid, coloured; nothing is
# sent yet. ----------------------------------------------------------------------
Type@300ms "ll"
Sleep 600ms
Type "e"
Sleep 1.2s
Ctrl+U
Sleep 300ms
Type "felix@lindqvist.example"
Sleep 800ms
Enter
Sleep 1.5s
Type "l"
Sleep 500ms
Type "e"
Sleep 800ms
Ctrl+U
Type "SE"
Sleep 600ms
Enter
Sleep 2s

# --- `w` reviews the statements; `y` applies them in one transaction. --------
Type "w"
Sleep 4.5s
Type "y"
Sleep 3s

# --- `O` opens the rows that reference this row: here, the customer's orders
# (with several referencing tables, it lists them first). ----------------------
Type "O"
Sleep 5s

# --- Quit (hidden). -----------------------------------------------------------
Hide
Type "q"
Sleep 500ms
Type "y"
Sleep 1s
