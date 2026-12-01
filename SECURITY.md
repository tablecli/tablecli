# Security

tablecli connects to databases with your credentials, so security reports
matter. Thank you for taking the time.

## Reporting a vulnerability

Please **don't open a public issue.** Report it privately through GitHub:
on the repository's **Security** tab, choose **Report a vulnerability**
([direct link](https://github.com/tablecli/tablecli/security/advisories/new)).
Include what you found, how to reproduce it, and the version
(`tablecli --version`).

You'll get an answer within a week. Once a fix is released, the advisory is
published with credit to you, unless you'd rather stay anonymous.

## Supported versions

Fixes go into the latest release.

## What tablecli does with secrets

- Passwords and tokens are kept in the OS keychain (macOS Keychain, Windows
  Credential Manager, Linux Secret Service or kernel keyring), or come from a
  `password_command` you configure. They are never written to
  `connections.toml`, logs or crash reports.
- Cloud credentials for S3 come from the AWS credential chain, or an access
  key whose secret is in the keychain; they are passed to DuckDB in memory
  and never appear in SQL history.
- The debug log (only with `--log debug`) records timings and errors, never
  connection settings or cell values.
- `state.db` (query history and tab contents), the log and crash reports are
  readable by your user only on Unix.

## What tablecli does with connections

- Encryption follows each database's own default: Postgres and MySQL
  `prefer` (TLS when the server offers it, without checking the
  certificate), plain HTTP for ClickHouse, encrypted and verified for SQL
  Server. After connecting to another machine, tablecli warns once when the
  connection isn't encrypted, or the certificate wasn't checked, and names
  the setting that fixes it (`sslmode=verify-full`, `tls=verify-full`, …).
  MySQL falls back to plain text only when the server has no TLS or the
  handshake fails, never after a refused password.
- Read-only mode refuses statements that write before they are sent, and
  the database enforces it too where it can (see the usage guide for which
  connections rely on tablecli's check alone). Connections marked
  production ask before writes, staging before destructive statements.
- A project's `.tablecli/connections.toml` from a repository is used only
  after you trust it, and again after it changes: its connections can run
  commands (`password_command`, a command run before connecting).
