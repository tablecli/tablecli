# A folder of data files, queried with SQL. See docs/demo/README.md.
#
#   vhs docs/demo/files.tape                    # run from the repository root
#
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/files.gif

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

# --- Setup (hidden): isolated config/state, and the shop as CSV, Parquet and
# JSON Lines files (make-demo-files.sh, which needs the DuckDB plugin). The
# folder has a short, fixed path because the statements show it. ----------------
Hide
Type 'export TABLECLI_CONFIG_DIR=$(mktemp -d) TABLECLI_STATE_DIR=$(mktemp -d)'
Enter
Type 'rm -rf /tmp/tablecli-demo && sh docs/demo/make-demo-files.sh /tmp/tablecli-demo/shop-data >/dev/null 2>&1 && cd /tmp/tablecli-demo && clear'
Enter
Sleep 6s
Show

# --- A folder as the target: its data files are the catalog. ----------------
Type "tablecli shop-data"
Sleep 300ms
Enter
Sleep 3s

# --- A file's columns, then its rows: Enter opens it like a table. The app
# starts in INSERT mode: Esc first. ---------------------------------------------
Escape
Sleep 400ms
Type "1"
Sleep 600ms
Type@250ms "jjjjj"
Sleep 400ms
Type "l"
Sleep 2s
Enter
Sleep 3s

# --- SQL across files of different formats: a Parquet file joined to a JSON
# Lines file. --------------------------------------------------------------------
Type "2"
Sleep 600ms
Enter
Enter
Type "select p.category, round(sum(i.quantity * i.unit_price)) as revenue"
Sleep 200ms
Escape
Sleep 150ms
Escape
Sleep 200ms
Type "o"
Type "from 'shop-data/order_items.parquet' i join 'shop-data/products.jsonl' p on p.id = i.product_id"
Sleep 200ms
Escape
Sleep 150ms
Escape
Sleep 200ms
Type "o"
Type "group by 1 order by 2 desc;"
Sleep 800ms
Escape
Sleep 150ms
Escape
Sleep 500ms
Type "r"
Sleep 3s

# --- The result as a chart. ----------------------------------------------------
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
Type 'cd / && rm -rf /tmp/tablecli-demo'
Enter
Sleep 1s
