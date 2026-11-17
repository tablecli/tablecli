# Security

tablecli connects to databases with your credentials, so security reports
matter. Thank you for taking the time.

## Reporting a vulnerability

Please **don't open a public issue.** Report it privately through GitHub:
on the repository's **Security** tab, choose **Report a vulnerability**
([direct link](https://github.com/tgdn/tablecli/security/advisories/new)).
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
