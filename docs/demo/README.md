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

The GIF is not committed (`docs/demo/*.gif` is gitignored). It is published
with `vhs publish docs/demo/demo.gif`, and the README links to the hosted URL.
