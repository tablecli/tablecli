# 10. Integration tests in containers, one CI job

## Context

CI ran the unit tests on Linux, macOS and Windows for every push, plus one
job per database server (Postgres, MySQL, MariaDB, DynamoDB Local), each with
a GitHub service container. The platform matrix was slow and used most of
the CI minutes (macOS and Windows runners cost several times more), while
almost all the code is platform independent. Locally, the integration tests
only ran when someone set a `TABLECLI_TEST_*_URL` by hand.

## Decision

- A test-only crate, `tablecli-testdb`, gives each integration test a real
  server: the one in `TABLECLI_TEST_*_URL` if set, otherwise a throwaway
  container started with [testcontainers](https://docs.rs/testcontainers)
  and removed when the test ends.
- `TABLECLI_TEST_CONTAINERS` chooses: unset starts containers when Docker is
  running and skips otherwise, `0` never starts them, `1` requires them (CI).
- CI is a single Linux job: fmt, clippy, `cargo test --workspace` with
  containers, MariaDB as a second run, ODBC, and the slim build. Release
  builds for every platform still run, but only on release tags.

## Alternatives

- Keep GitHub service containers: works only in CI, one job per database,
  and nothing for local runs.
- A docker-compose file plus a script: two places to keep in sync, and tests
  still need the URLs set by hand.

## Consequences

- `cargo test` with Docker running tests against real servers, on any
  machine, with no setup. Without Docker the tests skip, as before.
- Platform-specific breakage (paths, keychain, terminal) is caught by local
  macOS runs and by release builds, not on every push.
- Adapters gain a dev-dependency on `tablecli-testdb`; their normal
  dependencies are unchanged.
