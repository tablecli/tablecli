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
shows only the keys, and Enter opens a table's rows.

`edit.tape` records `edit.gif` on the shop database: `o` follows a foreign
key to the row it points to, `e` edits two cells, `w` reviews the statements
and `y` applies them, then `O` opens the rows that reference the row.

`files.tape` records `files.gif`: a folder of CSV, Parquet and JSON Lines
files that `make-demo-files.sh` writes from the shop database (it needs the
DuckDB plugin beside `tablecli`), a file opened like a table, a join across
a Parquet and a JSON Lines file, and its result as a chart. The folder is made at
`/tmp/tablecli-demo`, a short path because the statements show it, and
removed at the end.

`mongodb.tape` records `mongodb.gif` on a throwaway MongoDB that
`make-demo-mongo.sh start` runs in a container (Docker; pull `mongo:8`
first; it needs the MongoDB plugin beside `tablecli`): a collection's
documents, a nested document as a tree, a `find` with its plan, and an
aggregate as a chart. The tape starts the server and removes it at the end.

The GIFs of these four tapes are not committed: the tapes are the source of
the website's recordings (its repository's `tools/record.py` turns a tape
into the site's version).

`demo.gif` is committed and shown at the top of the README. Re-record it
when the UI changes visibly, rather than on every change: each version
stays in git history (about 3 MB).
