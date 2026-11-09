# 08 — Saved connections and the macOS Keychain

## Scope
- `tablecli-store`: config dir resolution, `connections.toml` (versioned, atomic
  `0600` writes), `Profile { id, name, adapter, options }`.
- `SecretStore` trait; `KeychainStore` (macOS), `MemoryStore` fallback.
- Catalog roots list saved profiles; expanding one connects (secrets resolved
  from the store; missing required secret → prompt).
- Connection form generated from the adapter's `OptionSpec`s: `n` new, `e` edit,
  `D` delete (with confirmation), test-connection action.
- CLI: `tablecli <profile name>` opens a saved profile; ad-hoc targets can be
  saved from the UI.

## Done when
Profiles round-trip through the file; secrets round-trip through the Keychain
(ignored test on CI, run locally); form logic unit-tested.
