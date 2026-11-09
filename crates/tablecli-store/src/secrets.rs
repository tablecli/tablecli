//! Secret storage (ADR 0005): the OS credential store on macOS, Windows and
//! Linux, or memory.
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

/// The OS credential store: the macOS login Keychain, Windows Credential
/// Manager, or the Linux Secret Service (GNOME Keyring, KWallet, …), all via
/// `keyring-core`. Items are named service `tablecli`, account
/// `<profile id>/<option key>`.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub struct OsKeyringStore {
    store: std::sync::Arc<keyring_core::CredentialStore>,
    name: &'static str,
    persistent: bool,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl std::fmt::Debug for OsKeyringStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl OsKeyringStore {
    /// Opens this platform's store.
    pub fn new() -> Result<Self> {
        let err = |e: keyring_core::Error| StoreError::Secret(e.to_string());
        #[cfg(target_os = "macos")]
        let (store, name): (std::sync::Arc<keyring_core::CredentialStore>, _) = (
            apple_native_keyring_store::keychain::Store::new().map_err(err)?,
            "macOS Keychain",
        );
        #[cfg(target_os = "windows")]
        let (store, name): (std::sync::Arc<keyring_core::CredentialStore>, _) = (
            windows_native_keyring_store::Store::new().map_err(err)?,
            "Windows Credential Manager",
        );
        #[cfg(target_os = "linux")]
        {
            // Desktop Linux: the Secret Service (GNOME Keyring, KWallet). A
            // VPS over SSH usually has no session D-Bus or keyring daemon, so
            // probe it and fall back to the kernel keyring (keyutils), which
            // needs no daemon but is cleared on reboot.
            if let Ok(store) = zbus_secret_service_keyring_store::Store::new() {
                let candidate = Self {
                    store,
                    name: "Secret Service",
                    persistent: true,
                };
                if candidate.probe() {
                    return Ok(candidate);
                }
            }
            let candidate = Self {
                store: linux_keyutils_keyring_store::Store::new().map_err(err)?,
                name: "Linux kernel keyring (until reboot)",
                persistent: false,
            };
            if candidate.probe() {
                return Ok(candidate);
            }
            Err(StoreError::Secret("no usable Linux keyring".into()))
        }
        #[cfg(not(target_os = "linux"))]
        Ok(Self {
            store,
            name,
            persistent: true,
        })
    }

    /// A store "works" if reading a missing item says "not found" rather
    /// than failing (no daemon, locked keyring, no session bus…).
    #[cfg(target_os = "linux")]
    fn probe(&self) -> bool {
        match self.entry("tablecli-probe", "probe") {
            Ok(e) => matches!(e.get_password(), Ok(_) | Err(keyring_core::Error::NoEntry)),
            Err(_) => false,
        }
    }

    fn entry(&self, profile_id: &str, key: &str) -> Result<keyring_core::Entry> {
        self.store
            .build(SERVICE, &account(profile_id, key), None)
            .map_err(|e| StoreError::Secret(e.to_string()))
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl SecretStore for OsKeyringStore {
    fn name(&self) -> &'static str {
        self.name
    }

    fn is_persistent(&self) -> bool {
        self.persistent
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

/// The best store for this platform: the OS store on macOS, Windows and
/// Linux, falling back to memory when it is unavailable (e.g. a headless
/// Linux box without a Secret Service).
pub fn default_secret_store() -> Box<dyn SecretStore> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if let Ok(store) = OsKeyringStore::new() {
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

    /// Touches the real OS store (may prompt). Run locally with
    /// `cargo test -p tablecli-store -- --ignored`.
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    #[test]
    #[ignore = "uses the real OS credential store"]
    fn os_store_round_trip() {
        exercise(&OsKeyringStore::new().expect("OS store"));
    }
}
