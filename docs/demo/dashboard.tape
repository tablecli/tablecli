# Dashboard demo for the README. See docs/demo/README.md.
#
#   docker pull postgres:17-alpine              # once, so the start below is quick
#   vhs docs/demo/dashboard.tape                # run from the repository root
#
# Starts a throwaway Postgres in a container (docs/demo/make-demo-pg.sh),
# with a small load and a blocked session on it, and removes it at the end.
# Uses `tablecli` from PATH with throwaway config and state directories, so
# your own connections and history are never shown or touched.

Output docs/demo/dashboard.gif

Require tablecli
Require docker

Set Shell "bash"
Set Theme "Catppuccin Mocha"
Set FontSize 16
Set Width 1440
Set Height 864
Set Padding 20
Set TypingSpeed 45ms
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

# --- The dashboard: the button in the top bar, the first row under the
# connection, F10, or the command, as here (the recorder has no mouse). ------
Escape
Sleep 400ms
Type ":"
Sleep 600ms
Type@120ms "dashboard"
Sleep 800ms
Enter
Sleep 3.5s
# `R` repeats the page every 5 seconds; the figures get a line over time.
Type "R"
Sleep 13s

# --- Sessions, then Locks: who waits for whom. `K` is the next page. --------
Type "K"
Sleep 3.5s
Type "K"
Sleep 3s
# The row's actions: end the session that holds the lock. It asks first.
Type "m"
Sleep 3s
Enter
Sleep 3.5s
Type "y"
Sleep 3s

# --- Tables, Indexes, Queries. -----------------------------------------------
Type "K"
Sleep 3s
Type "K"
Sleep 2s
Type "K"
Sleep 3.5s

# --- Roles, then Maintenance: what each action does and locks. ---------------
Type "K"
Sleep 1.2s
Type "K"
Sleep 5s

# --- Teardown (hidden). --------------------------------------------------------
Hide
Type "q"
Sleep 500ms
Type "y"
Sleep 1s
Type 'sh docs/demo/make-demo-pg.sh stop'
Enter
Sleep 2s
