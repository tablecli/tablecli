# Contributing to tablecli

Thanks for helping. Bug reports, ideas, docs fixes and code are all
welcome. For questions and ideas, start a
[discussion](https://github.com/tablecli/tablecli/discussions); for bugs, open an
[issue](https://github.com/tablecli/tablecli/issues).

## Getting started

You need Rust 1.95 or newer. Docker is optional (it runs the server
integration tests).

`cargo test --workspace` also builds the ODBC adapter (`tablecli-odbc`),
which links unixODBC. Install it first:

```sh
brew install unixodbc                    # macOS
sudo apt-get install unixodbc-dev        # Debian, Ubuntu
```

(Windows has ODBC built in.) Or leave that crate out:
`cargo test --workspace --exclude tablecli-odbc`. Its tests that reach a
database run only when `TABLECLI_TEST_ODBC_CONNECTION` is set; see
[CLAUDE.md](CLAUDE.md#commands).

```sh
git clone https://github.com/tablecli/tablecli && cd tablecli
cargo run -- path/to/file.db          # run against a SQLite file
cargo run -- --demo                   # or a generated sample database
cargo test --workspace                # unit and integration tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

Postgres, MySQL, ClickHouse, SQL Server, DynamoDB and S3 tests start their
servers in containers when Docker is running, and are skipped otherwise.
Point them at your own servers with the `TABLECLI_TEST_*` variables listed
in [CLAUDE.md](CLAUDE.md#commands).

Read [the architecture](docs/architecture.md) first: it explains how the
core, the adapters, the plugins and the UI fit together.

## How the project works

These rules keep the project easy to follow. The full list is in
[CLAUDE.md](CLAUDE.md#rules-of-the-house).

- **Every decision goes in [CHANGELOG.md](CHANGELOG.md):** what changed and
  why, as a `### date — title` entry at the top of the decision log. A
  decision with real trade-offs also gets a record in
  [docs/decisions](docs/decisions/README.md).
- **One logical change per commit**, building and passing tests, with its
  CHANGELOG entry in the same commit.
- **Plans live in [docs/plans](docs/plans/README.md).** New ideas go to the
  backlog there; propose bigger features in a discussion first.
- **`tablecli-core` stays UI-free**, and adapters depend only on core and
  their driver. Adding an adapter should touch its own crate, a feature and
  one registry line: see [docs/adapters.md](docs/adapters.md). Adapters in
  other languages are [plugins](docs/plugins.md).
- **No panics on user input or database data;** errors are shown in the UI.
- **Secrets only through the keychain store,** never logged, never written to
  files.
- **Never block the UI thread on I/O,** draw only what's visible, stream
  results.
- **No secrets, real hostnames, connection strings or personal paths** in
  code, tests, fixtures, docs or commit messages. Tests generate their own
  data.

## Pull requests

- Keep them focused; several small ones beat one large one.
- Run `cargo fmt --all`, clippy with `-D warnings` and the tests.
- Add tests for what you change, including the UI (see `ui/tests.rs`).
- Update the docs (`docs/usage.md` lists every key and command) and add the
  CHANGELOG entry.

Dependencies must have licences compatible with MIT and Apache-2.0, and
earn their place: a few lines of code beat a new crate. `cargo deny check`
([cargo-deny](https://embarkstudios.github.io/cargo-deny/), configured in
`deny.toml`) checks the licences, known vulnerabilities and sources of
every dependency: run it when you add or update one.

## License

By contributing, you agree that your contributions are dual licensed under
the [MIT](LICENSE-MIT) and [Apache 2.0](LICENSE-APACHE) licences, like the
rest of the project.
