# 0005 — Secrets only in the OS keychain, keyed by profile id

- **Status:** Accepted (2026-11-09)

## Context
Saved connections must survive restarts, and passwords must not sit in plain text
in a dotfile. other tools uses the Python `keyring` library with account
`<connection name>:db`, which forces keychain migrations on rename.

## Decision
- Options declared as `OptionKind::Secret` are never written to `connections.toml`.
- They are stored through a `SecretStore` trait. On macOS the implementation uses
  the login Keychain via `keyring-core` + `apple-native-keyring-store` (feature
  `keychain`), service `tablecli`, account `<profile id>/<option key>`.
- Profiles get a random, stable id at creation, so renaming a profile does not
  touch the keychain.
- When no OS store is available, secrets live in memory for the session only; the
  user is told. A plaintext fallback is not offered.
- Secret values are wrapped in `secrecy::SecretString` in memory so they are not
  logged or `Debug`-printed by accident.

## Alternatives
- **`keyring` 4 umbrella crate:** pulls in every platform store via features;
  depending on `keyring-core` plus one store per target keeps the build lean and
  makes adding Windows (`windows-native-keyring-store`) and Linux (Secret Service)
  an explicit, per-target dependency.
- **Encrypted file with a master password:** extra UX burden; re-implements what
  the OS already does well.
- **macOS "protected data" store:** requires a sandboxed, provisioned app; the
  legacy keychain works for a CLI.

## Consequences
- macOS may prompt the user to allow keychain access the first time.
- Windows (Credential Manager) and Linux (Secret Service via zbus) were added
  later behind the same `OsKeyringStore`, each target-gated. On Linux without a
  working Secret Service (headless servers) the kernel keyring is used, which
  is cleared on reboot; `password_command` covers durable headless setups by
  delegating to an existing password manager.
