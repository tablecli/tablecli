# 0009 — Plugins are separate processes speaking JSON lines

- **Status:** Accepted (2026-11-09). Extends [0002](0002-workspace-and-adapter-registry.md).

## Context

Built-in adapters are compiled in (0002). That keeps setup to zero, but:

- DuckDB is about 80% of the binary (59 MB → 10 MB without it) and most of
  the release build time.
- Some drivers need native libraries (ODBC, Oracle) or come from other
  ecosystems.
- Third parties can't add an adapter without rebuilding tablecli.

0002 named dynamic libraries as the thing to revisit if out-of-tree
adapters were ever needed.

## Decision

- An external adapter is an **executable** named `tablecli-<name>`, started
  per connection with `--tablecli-plugin`. It talks over stdin/stdout using
  **JSON, one object per line** (protocol v1, specified in
  [docs/plugins.md](../plugins.md)).
- The protocol mirrors the `Adapter`/`Connection` traits:
  - `hello` describes the adapter (options drive the connection form);
  - `connect`, `execute` (streamed events), `children`, `ddl`, `close`;
  - `stop` and `cancel` notifications.

  Values use plain JSON where unambiguous and `{"t", "v"}` tags otherwise.
- `tablecli-plugin` holds both sides:
  - `host::PluginAdapter` implements `Adapter`, so the app treats a plugin
    exactly like a built-in;
  - `server::main(&adapter)` turns any Rust adapter into a plugin.
- The registry becomes runtime: built-ins first, then plugins discovered at
  startup (`$TABLECLI_PLUGIN_PATH`, `<config>/plugins`, next to the
  executable). A built-in wins on an id clash.
- **DuckDB ships as the first-party plugin `tablecli-duckdb`**, a second
  binary in the release archive. The in-process `duckdb` feature remains for
  single-file builds.
- Built in: SQLite, PostgreSQL, MySQL and DynamoDB. They are small, pure
  Rust or tiny C, and are expected to work with zero setup.

## Alternatives

- **Dynamic libraries** (`dlopen`, `abi_stable`): no stable Rust ABI, needs
  `unsafe` (denied workspace-wide), and a crashing driver still kills the UI.
  Processes isolate crashes. The plugin tests found a `select null` panic in
  duckdb-rs that aborts an in-process build; it only kills the plugin.
- **WASM components:** sandboxed and portable, but drivers need sockets,
  files and native libraries (DuckDB, ODBC) that WASI can't offer yet.
- **Length-prefixed frames with Arrow IPC for rows:** faster for very large
  results, but Arrow is a heavy dependency, and JSON lines can be written
  and debugged by hand from any language. Default results are capped
  (10,000 rows, 256 MiB), so JSON is fast enough. A later protocol version
  can negotiate Arrow in `hello` if needed.
- **gRPC / JSON-RPC 2.0:** more machinery (schemas, codegen or framing
  libraries) for no gain at this size.

## Consequences

- The main binary drops from 59 MB to about 10 MB. Plugin discovery adds
  about 10 ms to startup (one short `hello` per plugin, in parallel).
- One process per connection; rows are serialised. Each row costs a JSON
  encode and decode, which is negligible next to rendering.
- Secrets cross the pipe to the plugin, never arguments or the environment.
  Plugins run with the user's rights, like any program they install: no
  sandbox. tablecli only runs executables from the directories above.
- `describe` (connection labels) can't call the plugin, because the UI asks
  every frame. It comes from an optional `label` template, else the first
  path option's file name.
- Packaging: dist puts every binary of the package in the archive, and
  Homebrew and Nix install all of them, so `tablecli-duckdb` lands next to
  `tablecli` with no extra steps.
