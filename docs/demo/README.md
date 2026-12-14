# README demo

The demo GIF is recorded with [VHS](https://github.com/charmbracelet/vhs) from
`demo.tape`, against a small, entirely fictional shop database built by
`make-demo-db.sh`.

To regenerate it, from the repository root, with a `tablecli` binary on `PATH`:

```sh
sh docs/demo/make-demo-db.sh /tmp/demo.db   # optional: check the database script on its own
vhs docs/demo/demo.tape                     # writes docs/demo/demo.gif
```

The tape builds its own copy of the database and uses throwaway
`TABLECLI_CONFIG_DIR`/`TABLECLI_STATE_DIR` directories, so your saved
connections and history are never shown or changed.

Tools: `vhs` (which needs `ttyd` and `ffmpeg`), the `sqlite3` CLI, and a
`tablecli` build (`cargo build --release`, then put `target/release` on `PATH`).

`chart.tape` records `chart.gif` the same way (`vhs docs/demo/chart.tape`):
a query by week drawn as a line, then one by category drawn as bars. It is
shown under the README's feature list.

`dashboard.tape` records `dashboard.gif`: the dashboard of a throwaway
Postgres that `make-demo-pg.sh start` runs in a container (Docker; pull
`postgres:17-alpine` first), with a small load and a blocked session on it.
The tape starts the server and removes it at the end.

`explain.tape` records `explain.gif` on the same throwaway Postgres: the
plan of a three-table join as a tree (`X`), then the analysed plan
(`:explain analyze`) with time, rows and loops per step.

`erd.tape` records `erd.gif` on the shop database: `:erd` draws its tables
and foreign keys, `/` finds a table, `a` redraws the diagram around it, `d`
shows only the keys, and Enter opens a table's rows. Its GIF is not
committed: the tape is the source of the website's diagram recording.

`demo.gif` is committed and shown at the top of the README. Re-record it
when the UI changes visibly, rather than on every change: each version
stays in git history (about 3 MB).
