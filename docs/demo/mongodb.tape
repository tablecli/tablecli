# MongoDB: collections, documents, statements and plans. See docs/demo/README.md.
#
#   docker pull mongo:8                         # once, so the start below is quick
#   vhs docs/demo/mongodb.tape                  # run from the repository root
#
# Starts a throwaway MongoDB in a container (docs/demo/make-demo-mongo.sh)
# and removes it at the end.
#
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/mongodb.gif

Require tablecli
Require docker

Set Shell "bash"
Set Theme "Catppuccin Mocha"
Set FontSize 16
Set Width 1440
Set Height 864
Set Padding 20
Set TypingSpeed 60ms
Set CursorBlink false

# --- Setup (hidden): isolated config/state, the server and its data. -------
Hide
Type 'export TABLECLI_CONFIG_DIR=$(mktemp -d) TABLECLI_STATE_DIR=$(mktemp -d)'
Enter
Type 'sh docs/demo/make-demo-mongo.sh start >/dev/null && clear'
Enter
Sleep 12s
Show

Type "tablecli mongodb://127.0.0.1:27029/shop"
Sleep 300ms
Enter
Sleep 3s

# --- The catalog: databases, then collections. Enter opens a collection: its
# documents in the grid, the statement in the editor. The app starts in INSERT
# mode: Esc first. ---------------------------------------------------------------
Escape
Sleep 400ms
Type "1"
Sleep 600ms
Type@200ms "jjjj"
Type "l"
Sleep 1.5s
Type@250ms "jj"
Sleep 400ms
Enter
Sleep 3s

# --- A nested document as a tree. ----------------------------------------------
Type "3"
Sleep 600ms
Type@300ms "ll"
Sleep 600ms
Enter
Sleep 4s
Escape
Sleep 800ms

# --- The shell's syntax in the editor: a find with a filter and a sort.
# Escape twice leaves INSERT mode: the first closes the completion list when
# one is open. ---------------------------------------------------------------------
Type "2"
Sleep 600ms
Enter
Enter
Type `db.orders.find({status: "returned", total: {$gt: 100}}).sort({total: -1})`
Sleep 800ms
Escape
Sleep 150ms
Escape
Sleep 500ms
Type "r"
Sleep 3.5s

# --- `X` explains it: the plan as a tree, with the index it uses. --------------
Type "X"
Sleep 5s
Escape
Sleep 800ms

# --- An aggregate, and its result as a chart. ----------------------------------
# A statement may run over several lines while its brackets are open.
Type "o"
Type `db.orders.aggregate([`
Enter
Type `{$group: {_id: "$customer.country", revenue: {$sum: "$total"}}},`
Enter
Type `{$sort: {revenue: -1}}])`
Sleep 800ms
Escape
Sleep 150ms
Escape
Sleep 500ms
Type "r"
Sleep 3s
Type "3"
Sleep 600ms
Type "p"
Sleep 4s

# --- Teardown (hidden). --------------------------------------------------------
Hide
Type "q"
Sleep 500ms
Type "y"
Sleep 1s
Type 'sh docs/demo/make-demo-mongo.sh stop'
Enter
Sleep 2s
