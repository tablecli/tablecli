# 21. MongoDB ships as a plugin, by its size

## Context

Milestone 34 decided that the MongoDB adapter would be built into the
main binary or shipped beside it as a plugin (as DuckDB is, ADR 0009)
by measuring: a plugin if the driver adds more than about 1.5 MB to the
release binary, since the backlog already wants the main binary smaller
(DynamoDB's AWS SDK as a plugin, aws-lc-rs gone).

The adapter uses the official `mongodb` driver 3.10 without default
features: `bson` 3, rustls with `ring` (already in the binary for the
other adapters), and the hickory DNS resolver that `mongodb+srv://`
needs. Its own dependencies besides those: `bson`, hickory, `moka` (a
cache), `webpki-roots` (already in the tree), SCRAM's hashes, and the
driver's code for topology monitoring, connection pools and sessions.

Measured on 2026-12-08, `cargo build --release -p tablecli --bin
tablecli` (the release profile: fat LTO, one codegen unit, stripped),
aarch64-apple-darwin, one target directory, the second build differing
only by the feature:

| Build | Bytes |
|---|---|
| default features | 16,158,592 |
| default features + `mongodb` | 18,890,560 |
| difference | 2,731,968 (2.6 MiB, +17 %) |

## Decision

**MongoDB ships as a plugin**, `tablecli-mongodb`, beside `tablecli`,
as DuckDB does: the driver adds 2.7 MB, well past the 1.5 MB the plan
set. The `mongodb` feature stays (off by default) for a build with
MongoDB inside, as `duckdb` does for DuckDB.

The plugin binary, its place in the release archives and the release
workflow are a separate step, not part of this decision's commit.

## Alternatives

- **Built in by default.** One file, nothing to install beside it, and
  no process boundary; but every user pays 17 % more binary for one
  database, against the backlog's direction.
- **Built in, trimmed.** Without `dns-resolver` the binary would lose
  hickory, but `mongodb+srv://` (every Atlas connection string) would
  stop working; the rest of the driver isn't optional.
- **Not shipped in releases** (a feature to build from source only):
  hides the adapter from almost everyone it was written for.

## Consequences

- The main binary stays at its size; MongoDB costs those who use it a
  second executable in the archive, found next to `tablecli` as the
  DuckDB plugin is.
- A MongoDB connection runs in its own process and talks JSON lines
  (ADR 0009): values cross the boundary in the core `Value` form, which
  the adapter already produces, and cancel goes through the protocol's
  `cancel`. Whatever 34.2 to 34.6 add must pass through the plugin
  protocol too (the dialect's statements are text, so they do).
- `tablecli` built without the plugin present still recognises
  `mongodb://` and says which adapter it needs.
