# Query plan demo for the README. See docs/demo/README.md.
#
#   docker pull postgres:17-alpine              # once, so the start below is quick
#   vhs docs/demo/explain.tape                  # run from the repository root
#
# Starts a throwaway Postgres in a container (docs/demo/make-demo-pg.sh)
# and removes it at the end. Uses `tablecli` from PATH with throwaway
# config and state directories, so your own connections and history are
# never shown or touched.

Output docs/demo/explain.gif

Require tablecli
Require docker

Set Shell "bash"
Set Theme "Catppuccin Mocha"
Set FontSize 16
Set Width 1440
Set Height 864
Set Padding 20
Set TypingSpeed 40ms
Set CursorBlink false

# --- Setup (hidden): isolated config/state, the demo server. ---------------
Hide
Type 'export TABLECLI_CONFIG_DIR=$(mktemp -d) TABLECLI_STATE_DIR=$(mktemp -d)'
Enter
Type 'sh docs/demo/make-demo-pg.sh start >/dev/null && clear'
Enter
Sleep 20s
Show

Type "tablecli 'postgres://app@127.0.0.1:54329/shop?sslmode=disable'"
Sleep 300ms
Enter
Sleep 3s

# --- A join of three tables. The app starts in the editor, in INSERT mode.
# Escape twice leaves it: the first closes the completion list when one is
# open. ------------------------------------------------------------------------
Type "select c.country, count(*) as orders, sum(o.total) as revenue"
Sleep 200ms
Escape
Sleep 150ms
Escape
Sleep 200ms
Type "o"
Type "from customers c join orders o on o.customer_id = c.id"
Sleep 200ms
Escape
Sleep 150ms
Escape
Sleep 200ms
Type "o"
Type "join order_items i on i.order_id = o.id"
Sleep 200ms
Escape
Sleep 150ms
Escape
Sleep 200ms
Type "o"
Type "where o.status = 'shipped' group by 1 order by 3 desc;"
Sleep 800ms
Escape
Sleep 150ms
Escape
Sleep 600ms

# --- `X` explains the statement under the cursor: the estimated plan as a
# tree, the step expected to do the most work marked. -------------------------
Type "X"
Sleep 6s
Escape
Sleep 800ms

# --- `:explain analyze` runs it (reads only) for what really happened: time,
# rows and loops per step. -----------------------------------------------------
Type ":"
Sleep 600ms
Type@90ms "explain analyze"
Sleep 600ms
Enter
Sleep 8s
Escape
Sleep 800ms

# --- Teardown (hidden). --------------------------------------------------------
Hide
Type "q"
Sleep 500ms
Type "y"
Sleep 1s
Type 'sh docs/demo/make-demo-pg.sh stop'
Enter
Sleep 2s
