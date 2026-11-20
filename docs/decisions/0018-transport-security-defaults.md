# 18. Transport security: each database's default, and a warning for remote connections

## Context

Postgres and MySQL connections default to `prefer`, as `psql` and the
`mysql` client do: TLS when the server offers it, without checking the
certificate, plain text otherwise. ClickHouse defaults to plain HTTP. SQL
Server already encrypts and verifies by default. Nothing told the user
which of these a connection ended up with, so a password could cross the
internet in plain text, or over TLS to whoever answered, without a word.
The README called this "secure by default", which wasn't true.

The MySQL adapter's `prefer` also retried in plain text after **any**
error of the TLS attempt, including a refused password: a wrong password
was sent twice, the second time unencrypted.

## Decision

- **The defaults stay.** Local and container databases rarely have TLS
  (the official Postgres image has none), and managed cloud databases often
  need their provider's CA file before `verify-full` works. Changing the
  default to `require` or `verify-full` would break the first connection
  most people make.
- **Connections report their transport.** `Connection::transport()`, a
  defaulted trait method, returns how the session is protected
  (`Encryption::None`, `Unverified` or `Verified`) and the setting that
  would encrypt and verify it. Plugins and file databases return `None`
  (no protocol change).
  - Postgres learns the outcome of `prefer` with one query after
    connecting, `SELECT ssl FROM pg_stat_ssl WHERE pid =
    pg_backend_pid()` (readable by every user since 9.5); if it fails, it
    reports nothing.
  - MySQL knows which branch of its own `prefer` succeeded.
  - ClickHouse and SQL Server report from their settings: `secure`
    (HTTPS, always verified), and `encrypt` / `trust_cert` (tiberius
    encrypts as asked or fails).
- **The application warns once per connection and run**, in the status
  line, after connecting to a host that isn't this machine (not empty,
  `localhost`, a loopback or unspecified address, a socket path, `.` or
  `(local)`), and not through an SSH tunnel or a command run before
  connecting: "is not encrypted" or "is encrypted, but the server's
  certificate wasn't checked", followed by the fixing setting
  (`sslmode=verify-full`, `tls=verify-full`, `secure=true`,
  `trustServerCertificate=false`, `encrypt=true`).
- **MySQL `prefer` falls back to plain text only when TLS itself failed**:
  the server announced no TLS (`NoClientSslFlagFromServer`), a TLS error,
  or the stream cut or garbled during the handshake. Authentication and
  other server errors, and network errors before TLS, are returned as they
  are.
- The README and SECURITY.md say what is true: passwords in the keychain,
  read-only mode, confirmation on production connections, encryption that
  follows each database's default, and the warning.

## Alternatives

- **`require` (or `verify-full`) by default.** Safer on paper; in practice
  the first connection to a local Postgres would fail, and people would
  learn to type `sslmode=disable`, which is worse than `prefer`.
- **Warning from the configured mode only**, without learning what
  `prefer` got. Simpler, but it would warn "may not be encrypted" on every
  Postgres connection that is in fact encrypted, and a warning that is
  usually wrong gets ignored. One query (Postgres) and one variable (MySQL)
  make it exact.
- **A modal dialog, or refusing to connect.** Too heavy for something the
  user may have chosen knowingly (a database on a private network); the
  status line says it once, with the fix.
- **Resolving host names to decide what is local.** A name could resolve
  to a loopback address (`/etc/hosts`), but resolving costs a lookup on
  every connect and can block; names other than `localhost` count as
  remote, so the warning errs on the side of speaking.

## Consequences

- Remote connections without TLS, or without certificate checks, are
  visible; local and tunnelled ones stay quiet.
- Postgres connections with `prefer` cost one extra round trip when
  connecting.
- A host name that points at this machine (other than `localhost`) gets a
  warning it doesn't need.
- A MySQL server that refuses a password over TLS is no longer asked again
  in plain text; a server whose TLS is broken in a way not recognised as a
  handshake failure now fails instead of silently falling back.
- `verify-full` through an SSH tunnel still fails on the host name (the
  database is reached as `127.0.0.1`); the tunnel protects that hop, so no
  warning is shown there.
