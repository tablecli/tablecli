# 12. SQL Server over TDS with tiberius and rustls

## Context

SQL Server speaks TDS. Talking to it from Rust means either a pure-Rust
TDS implementation or an ODBC driver (Microsoft's own, a native library
with unixODBC, already possible through the ODBC plugin). The project
wants one portable binary, MIT/Apache-2.0 dependencies, rustls rather than
OpenSSL or the platform TLS, and the same behaviour as the other server
adapters: streaming, cancel, read-only mode, catalog and DDL.

## Decision

The `tablecli-sqlserver` adapter uses **tiberius 0.13** (MIT/Apache-2.0,
pure Rust) on Tokio, with its `rustls` feature and no default features (no
native-tls, no Windows/Kerberos authentication). SQL logins only.

- **TLS:** encryption is required by default and the certificate is
  verified against the platform roots. *Trust server certificate* accepts
  any certificate (self-signed servers, the official container images);
  *Strict* selects TDS 8.0 (TLS before the first TDS packet); *Disable*
  sends nothing encrypted, for local servers only. URL parameters use the
  connection-string names (`encrypt`, `trustServerCertificate`).
- **The rustls provider:** tiberius builds its TLS configuration with the
  process-wide default provider when one is installed, else aws-lc-rs. The
  adapter installs `ring` (like every other adapter's TLS) before
  connecting, so ring does the cryptography.
- **Read-only:** SQL Server has no read-only session or transaction mode.
  The adapter sets `ApplicationIntent=ReadOnly` (an availability group
  listener then routes the session to a readable secondary, where writes
  fail; one routing redirect is followed) and relies on the app's
  read-only guard, which checks every statement before it is sent, as it
  does for DynamoDB and ODBC.
- **Rows past the limit** are read and dropped rather than stopped on the
  server, as the MySQL adapter does.
- **Cancel** sends an attention signal, which stops the batch on the
  server, then closes the session; the next statement opens a new one. The
  error message says that temporary tables, settings and any open
  transaction (rolled back by the server) are gone.

## Why cancel closes the session

The server answers an attention that arrives while a batch runs with two
messages: the end of the batch's reply, then a separate acknowledgement.
tiberius 0.13 reads until the end of the first message and reports that it
never saw the acknowledgement; the acknowledgement then stays unread, and
every later reply on that session is read as the answer to the statement
before it. No public API reads a message without sending one, so the
session can't be brought back in step. Measured against SQL Server 2022:
this happens both while a statement is still working (`WAITFOR`) and while
rows stream. An idle attention is answered with one message and works,
which is why cancelling with nothing running is harmless.

For the same reason a result is not stopped at the row limit with an
attention: that would cost the session on every truncated query.

## Alternatives

- **Microsoft's ODBC driver**, through the existing ODBC plugin: complete
  and supported by the vendor, but a native library to install, not
  shippable in one binary. It stays available for those who need Windows
  authentication or features tiberius lacks.
- **tiberius with native-tls** (its default): OpenSSL on Linux, the
  platform TLS elsewhere; ruled out by the project's TLS choice.
- **tiberius 0.12**: its rustls feature uses ring, but on rustls 0.21: a
  second, older TLS stack in the binary, on a release line that no longer
  gets fixes.
- **Cancelling with `KILL <session>`** from a second connection: ends the
  session as well, and needs `ALTER ANY CONNECTION`.
- **Stopping truncated results with `SET ROWCOUNT`:** also limits
  `UPDATE`/`DELETE`, so it can't be applied to arbitrary statements.

## Consequences

- One self-contained binary speaks SQL Server, Azure SQL and Azure SQL
  Edge with encrypted, verified connections by default.
- tiberius 0.13's `rustls` feature compiles aws-lc-rs (through
  tokio-rustls' default features) even though ring is used at run time:
  the build needs a C compiler (it already does) and the binary grows.
  The adapter as a whole takes the macOS arm64 release binary from 11.8 MB
  to 14.3 MB. Revisit when tiberius exposes the provider choice; until
  then `--no-default-features` builds without it.

  *Checked again in milestone 14 (tiberius 0.13.0, still the latest):* it
  can't be turned off from this repository. tiberius declares
  `tokio-rustls` with its default features, which include `aws_lc_rs`
  (and through it rustls' and webpki's), and Cargo features only add up,
  so no feature choice on our side removes them. Nor would a feature
  change upstream alone do: tiberius' own code names
  `rustls::crypto::aws_lc_rs` as the fallback provider, so it doesn't
  compile without aws-lc-rs. A `[patch]` or a fork is ruled out for the
  project. Measured with a throwaway local copy of tiberius using ring
  (both changes, not committed): the macOS arm64 release binary goes from
  14.35 MB to 12.51 MB, so aws-lc-rs costs about 1.8 MB, and the build
  stops compiling aws-lc's C code. The fix belongs upstream: turn off
  `tokio-rustls`' default features and pick the fallback provider by
  feature (`ring` or `aws-lc-rs`).
- A hand-written query far past the row limit transfers its whole result
  before the next statement runs (browsing adds `TOP`, so it isn't
  affected).
- Cancel stops runaway statements but loses session state; manual-commit
  users get the rollback spelled out in the error.
- No Windows (NTLM/Kerberos) or Entra ID authentication yet.

## Amended (2026-11-22): the transaction state, and a session lost in one

The adapter now asks `@@TRANCOUNT` after each statement (milestone 26),
so the application's "transaction open" mark follows the server: a T-SQL
batch can open, keep or end a transaction whatever its words say (`BEGIN
TRY`, nested `BEGIN TRANSACTION`, `ROLLBACK TRANSACTION name`, an error
with `XACT_ABORT ON`). After a statement without a result set it comes
with the `@@ROWCOUNT` query the adapter already sent; after a statement
with a result set, and after a failed one, it is one more round trip
(about 0.4 ms on a local server; one network round trip over a network).

Rejected: reading the transaction descriptor the server sends in its
`ENVCHANGE` tokens (free, but tiberius keeps it private); appending
`SELECT @@TRANCOUNT` to the user's batch (an extra result set, skipped by
a batch-aborting error, and it changes `@@ROWCOUNT`); skipping the query
after a plain `SELECT` (a `SELECT` opens a transaction with
`IMPLICIT_TRANSACTIONS ON`, which can come from the server's `user
options`).

Knowing the state also decides what a dropped session reports. A session
dropped with a transaction open (an I/O or protocol error, a cancel whose
acknowledgement wasn't read) fails the statement with
`Error::TransactionLost`, so the application clears its mark; before, the
cancel said so only in the text of an ordinary error, and after an I/O
error the next statements ran on a new session, each committing on its
own, with nothing said. A session dropped where no statement could say so
(a plan) is reported by the next statement, which isn't run. Outside a
transaction the new session is opened without a word, as before.

## Amended (2026-11-23): what is asked when

The question that follows a statement is now `SELECT @@TRANCOUNT,
@@OPTIONS & 2` (with `@@ROWCOUNT` after a statement without a result
set), so the adapter also knows whether `IMPLICIT_TRANSACTIONS` is on.

- A successful plain read is not followed by the question: one round
  trip, and the next statement sees its `@@ROWCOUNT`, as before milestone
  26. A plain read starts with `SELECT` or `WITH` and has none of the
  bare words `BEGIN`, `COMMIT`, `ROLLBACK`, `SAVE`, `EXEC`, `EXECUTE`,
  `SET`, `INSERT`, `UPDATE`, `DELETE`, `MERGE`, `INTO`, `OPENQUERY`,
  `OPENROWSET`, `OPENDATASOURCE` (a batch can hold more statements
  without semicolons; a procedure is called without `EXEC` only as a
  batch's first statement). It is skipped only while implicit
  transactions are known to be off (with them on, a read opens a
  transaction) and the transaction state is known.
- Everything else is asked: a statement without a result set (as
  before, with `@@ROWCOUNT`), one with a result set that isn't a plain
  read, and a failed or cancelled one. A session is asked once as it is
  opened or reopened (the server's `user options` can turn implicit
  transactions on for every login), so its first statement is treated
  like any other; if that answer doesn't come, the first statement is
  asked whatever it is. `SET IMPLICIT_TRANSACTIONS` is a `SET`,
  so the question after it learns the new value; a procedure's `SET` is
  undone when it returns (checked on SQL Server 2022: `@@OPTIONS & 2` is
  0 in the caller after a procedure that turns it on).
- `:explain analyze` runs the statement: the question is part of the
  batch that switches `STATISTICS XML` off, at no extra round trip. An
  estimated plan runs nothing and asks nothing.

As before milestone 26, `@@ROWCOUNT` and `@@ERROR` of a write or of a
failed statement are not visible to a later statement: the question (or,
before, the `@@ROWCOUNT` query) runs in between.
