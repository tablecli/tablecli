//! Secret storage (ADR 0005).
//!
//! Secrets are addressed by `(profile id, option key)`. Calls may block (the
//! OS can show a permission prompt), so callers should run them off the UI
//! thread.

use std::collections::HashMap;
use std::sync::Mutex;

use secrecy::{ExposeSecret, SecretString};

use crate::{Result, StoreError};

/// Keychain service name for all tablecli secrets.
pub(crate) const SERVICE: &str = "tablecli";

/// Where secret option values are kept.
pub trait SecretStore: Send + Sync {
    /// Human name for messages ("macOS Keychain").
    fn name(&self) -> &'static str;

    /// Whether secrets survive a restart.
    fn is_persistent(&self) -> bool;

    /// Reads a secret; `None` when absent.
    fn get(&self, profile_id: &str, key: &str) -> Result<Option<SecretString>>;

    /// Stores or replaces a secret.
    fn set(&self, profile_id: &str, key: &str, value: &SecretString) -> Result<()>;

    /// Deletes a secret; absent secrets are not an error.
    fn delete(&self, profile_id: &str, key: &str) -> Result<()>;
}

impl std::fmt::Debug for dyn SecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Keychain account for a secret.
fn account(profile_id: &str, key: &str) -> String {
    format!("{profile_id}/{key}")
}

/// Session-only store, used when no OS keychain is available.
#[derive(Debug, Default)]
pub struct MemoryStore {
    secrets: Mutex<HashMap<String, SecretString>>,
}

impl SecretStore for MemoryStore {
    fn name(&self) -> &'static str {
        "memory (this session only)"
    }

    fn is_persistent(&self) -> bool {
        false
    }

    fn get(&self, profile_id: &str, key: &str) -> Result<Option<SecretString>> {
        let map = self
            .secrets
            .lock()
            .map_err(|_| StoreError::Secret("lock poisoned".into()))?;
        Ok(map
            .get(&account(profile_id, key))
            .map(|s| SecretString::from(s.expose_secret().to_owned())))
    }

    fn set(&self, profile_id: &str, key: &str, value: &SecretString) -> Result<()> {
        self.secrets
            .lock()
            .map_err(|_| StoreError::Secret("lock poisoned".into()))?
            .insert(
                account(profile_id, key),
                SecretString::from(value.expose_secret().to_owned()),
            );
        Ok(())
    }

    fn delete(&self, profile_id: &str, key: &str) -> Result<()> {
        self.secrets
            .lock()
            .map_err(|_| StoreError::Secret("lock poisoned".into()))?
            .remove(&account(profile_id, key));
        Ok(())
    }
}

/// The macOS login Keychain, via `keyring-core` + `apple-native-keyring-store`.
/// Items appear in Keychain Access as service `tablecli`, account
/// `<profile id>/<option key>`.
#[cfg(target_os = "macos")]
pub struct KeychainStore {
    store: std::sync::Arc<apple_native_keyring_store::keychain::Store>,
}

#[cfg(target_os = "macos")]
impl std::fmt::Debug for KeychainStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeychainStore")
    }
}

#[cfg(target_os = "macos")]
impl KeychainStore {
    /// Opens the user's login keychain.
    pub fn new() -> Result<Self> {
        let store = apple_native_keyring_store::keychain::Store::new()
            .map_err(|e| StoreError::Secret(e.to_string()))?;
        Ok(Self { store })
    }

    fn entry(&self, profile_id: &str, key: &str) -> Result<keyring_core::Entry> {
        use keyring_core::api::CredentialStoreApi;
        self.store
            .build(SERVICE, &account(profile_id, key), None)
            .map_err(|e| StoreError::Secret(e.to_string()))
    }
}

#[cfg(target_os = "macos")]
impl SecretStore for KeychainStore {
    fn name(&self) -> &'static str {
        "macOS Keychain"
    }

    fn is_persistent(&self) -> bool {
        true
    }

    fn get(&self, profile_id: &str, key: &str) -> Result<Option<SecretString>> {
        match self.entry(profile_id, key)?.get_password() {
            Ok(pw) => Ok(Some(SecretString::from(pw))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(StoreError::Secret(e.to_string())),
        }
    }

    fn set(&self, profile_id: &str, key: &str, value: &SecretString) -> Result<()> {
        self.entry(profile_id, key)?
            .set_password(value.expose_secret())
            .map_err(|e| StoreError::Secret(e.to_string()))
    }

    fn delete(&self, profile_id: &str, key: &str) -> Result<()> {
        match self.entry(profile_id, key)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(StoreError::Secret(e.to_string())),
        }
    }
}

/// The best store for this platform: the Keychain on macOS, memory elsewhere
/// (Windows Credential Manager and Linux Secret Service are planned).
pub fn default_secret_store() -> Box<dyn SecretStore> {
    #[cfg(target_os = "macos")]
    if let Ok(store) = KeychainStore::new() {
        return Box::new(store);
    }
    Box::new(MemoryStore::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exercise(store: &dyn SecretStore) {
        let id = crate::new_profile_id();
        assert!(store.get(&id, "password").expect("get").is_none());
        store
            .set(&id, "password", &SecretString::from("hunter2"))
            .expect("set");
        let got = store.get(&id, "password").expect("get").expect("present");
        assert_eq!(got.expose_secret(), "hunter2");
        store
            .set(&id, "password", &SecretString::from("changed"))
            .expect("replace");
        let got = store.get(&id, "password").expect("get").expect("present");
        assert_eq!(got.expose_secret(), "changed");
        store.delete(&id, "password").expect("delete");
        store
            .delete(&id, "password")
            .expect("delete absent is fine");
        assert!(store.get(&id, "password").expect("get").is_none());
    }

    #[test]
    fn memory_store_round_trip() {
        exercise(&MemoryStore::default());
    }

    /// Touches the real login keychain (may prompt). Run locally with
    /// `cargo test -p tablecli-store -- --ignored`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "uses the real macOS Keychain"]
    fn keychain_round_trip() {
        exercise(&KeychainStore::new().expect("keychain"));
    }
}
