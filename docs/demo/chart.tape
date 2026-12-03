# Charts demo for the README. See docs/demo/README.md.
#
#   vhs docs/demo/chart.tape                    # run from the repository root
#
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/chart.gif

Require tablecli
Require sqlite3

Set Shell "bash"
Set Theme "Catppuccin Mocha"
Set FontSize 16
Set Width 1440
Set Height 864
Set Padding 20
Set TypingSpeed 45ms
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

# --- A query by week. The app starts in the editor, in INSERT mode. ---------
Type "select date(ordered_at, 'weekday 0', '-6 days') as week, round(sum(total)) as revenue"
Sleep 300ms
Escape
Sleep 200ms
Type "o"
Type "from order_totals group by 1;"
Sleep 800ms
Escape
Sleep 500ms
# NORMAL mode: `r` runs the statement under the cursor.
Type "r"
Sleep 2.5s

# --- The result as a chart: `p`, or a click on Chart in the pane's title. ---
Type "3"
Sleep 800ms
Type "p"
Sleep 3s
# A marker reads exact values, point by point.
Type@220ms "llllllllllll"
Sleep 2s
# `z` zooms the pane to the whole window, and back.
Type "z"
Sleep 3s
Type "z"
Sleep 1s

# --- Another query in the same tab: names across give bars. ----------------
Type "2"
Sleep 400ms
Escape
Type "ggdG"
Type "i"
Type "select category, round(sum(quantity * unit_price)) as revenue"
Sleep 300ms
Escape
Sleep 200ms
Type "o"
Type "from order_items join products on id = product_id group by 1 order by 2 desc;"
Sleep 800ms
Escape
Sleep 500ms
Type "r"
Sleep 2s
Type "3"
Sleep 500ms
Type@300ms "jjj"
Sleep 3s
