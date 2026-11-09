//! Connection management on [`App`]: saved profiles, ad-hoc targets,
//! connecting, and the connection form's save / test / delete actions.
//!
//! Secret-store calls may block (the OS can prompt), so they always run on
//! `spawn_blocking`, never on the UI task.

use std::collections::BTreeMap;
use std::sync::Arc;

use tablecli_core::secrecy::{ExposeSecret, SecretString};
use tablecli_core::{Adapter, ConnectConfig, Connection, ObjectPath, OptionValues, ParsedTarget};
use tablecli_store::{Profile, SecretStore, new_profile_id};

use crate::app::{App, ConfirmAction, Msg, Outcome, Overlay, Session};
use crate::registry;
use crate::ui::catalog::SessionId;
use crate::ui::form::ConnectionForm;

/// What to open at startup.
#[derive(Debug)]
pub(crate) enum StartTarget {
    /// A saved profile, by id.
    Profile(String),
    /// A URL or path from the command line.
    Adhoc(&'static dyn Adapter, ParsedTarget),
}

fn clone_secrets(s: &BTreeMap<String, SecretString>) -> BTreeMap<String, SecretString> {
    s.iter()
        .map(|(k, v)| (k.clone(), SecretString::from(v.expose_secret().to_owned())))
        .collect()
}

/// Keys of the adapter's secret options.
fn secret_keys(adapter: &dyn Adapter) -> Vec<&'static str> {
    adapter
        .options()
        .iter()
        .filter(|o| o.is_secret())
        .map(|o| o.key)
        .collect()
}

impl App {
    /// Adds a catalog root for every saved profile, then opens `target`.
    pub(crate) fn init_connections(&mut self, target: Option<StartTarget>) {
        let profiles: Vec<Profile> = self
            .profiles
            .as_ref()
            .map(|p| p.list().to_vec())
            .unwrap_or_default();
        let mut open_profile = None;
        for profile in profiles {
            let Some(adapter) = registry::by_id(&profile.adapter) else {
                self.status = Some(Outcome::Error(format!(
                    "Connection \"{}\" needs the `{}` adapter, which this build does not include",
                    profile.name, profile.adapter
                )));
                continue;
            };
            let wanted = matches!(&target, Some(StartTarget::Profile(id)) if *id == profile.id);
            let id = self.add_session(
                Session {
                    adapter,
                    label: profile.name.clone(),
                    profile_id: Some(profile.id.clone()),
                    values: profile.options.clone(),
                    adhoc_secrets: BTreeMap::new(),
                    conn: None,
                    connecting: false,
                    removed: false,
                },
                wanted,
            );
            if wanted {
                open_profile = Some(id);
            }
        }
        match target {
            Some(StartTarget::Adhoc(adapter, parsed)) => {
                let label = adapter.describe(&parsed.values);
                let id = self.add_session(
                    Session {
                        adapter,
                        label,
                        profile_id: None,
                        values: parsed.values,
                        adhoc_secrets: parsed.secrets,
                        conn: None,
                        connecting: false,
                        removed: false,
                    },
                    true,
                );
                self.catalog.select_session(id);
            }
            Some(StartTarget::Profile(_)) => {
                if let Some(id) = open_profile {
                    self.catalog.select_session(id);
                }
            }
            None => {}
        }
        if self.sessions.is_empty() {
            self.set_focus(crate::app::Focus::Catalog);
        }
    }

    /// Registers a session and its catalog root; connects right away when
    /// `expand` is set.
    fn add_session(&mut self, session: Session, expand: bool) -> SessionId {
        let id = self.sessions.len();
        let detail = session.adapter.info().id.to_owned();
        let label = session.label.clone();
        self.sessions.push(session);
        if let Some(request) = self.catalog.add_session(id, label, detail, expand) {
            self.spawn_load(request);
        }
        id
    }

    /// Starts connecting a session (no-op if connected or connecting).
    pub(crate) fn ensure_connected(&mut self, id: SessionId) {
        let store = self.secrets.clone();
        let tx = self.tx.clone();
        let Some(s) = self.sessions.get_mut(id).filter(|s| !s.removed) else {
            return;
        };
        if s.conn.is_some() || s.connecting {
            return;
        }
        s.connecting = true;
        let adapter = s.adapter;
        let values = s.values.clone();
        let mut secrets = clone_secrets(&s.adhoc_secrets);
        let profile_id = s.profile_id.clone();
        tokio::spawn(async move {
            let result = async {
                if let Some(pid) = profile_id {
                    let keys = secret_keys(adapter);
                    let fetched = tokio::task::spawn_blocking(move || {
                        keys.into_iter()
                            .map(|k| store.get(&pid, k).map(|v| (k, v)))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                    for (k, v) in fetched {
                        if let Some(v) = v {
                            secrets.insert(k.to_owned(), v);
                        }
                    }
                }
                let config = ConnectConfig::new(adapter.options(), values, secrets)
                    .map_err(|e| e.to_string())?;
                adapter.connect(config).await.map_err(|e| e.to_string())
            }
            .await;
            let _ = tx.send(Msg::Connected {
                session: id,
                result,
            });
        });
    }

    pub(crate) fn on_connected(
        &mut self,
        id: SessionId,
        result: Result<Arc<dyn Connection>, String>,
    ) {
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        s.connecting = false;
        if s.removed {
            return;
        }
        match result {
            Ok(conn) => {
                s.conn = Some(conn);
                self.status = Some(Outcome::Info(format!(
                    "Connected to {} ({})",
                    s.label,
                    s.adapter.info().name
                )));
                self.active = Some(id);
                self.spawn_load(crate::ui::catalog::LoadRequest {
                    session: id,
                    path: ObjectPath::root(),
                });
            }
            Err(e) => {
                self.status = Some(Outcome::Error(format!("{}: {e}", s.label)));
                self.catalog.loaded(id, &ObjectPath::root(), Err(e));
            }
        }
    }

    fn selected_session(&self) -> Option<SessionId> {
        self.catalog.selection().map(|s| s.session)
    }

    pub(crate) fn disconnect_selected(&mut self) {
        let Some(id) = self.selected_session() else {
            return;
        };
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        if s.conn.take().is_some() {
            self.status = Some(Outcome::Info(format!("Disconnected from {}", s.label)));
        }
        self.catalog.reset_session(id);
        self.catalog.select_session(id);
    }

    // ----- form ---------------------------------------------------------------

    pub(crate) fn open_new_form(&mut self) {
        self.form = Some(ConnectionForm::new(registry::ADAPTERS));
    }

    /// Edits the selected saved connection.
    pub(crate) fn open_edit_form(&mut self) {
        let Some(id) = self.selected_session() else {
            return;
        };
        let Some(s) = self.sessions.get(id) else {
            return;
        };
        let Some(profile_id) = s.profile_id.clone() else {
            self.status = Some(Outcome::Error(
                "Not a saved connection — press S to save it first".into(),
            ));
            return;
        };
        // Which secrets exist is not known without a (possibly prompting)
        // keychain read; assume they are saved — empty means "keep".
        let saved = secret_keys(s.adapter);
        let mut form = ConnectionForm::prefilled(
            registry::ADAPTERS,
            s.adapter.info().id,
            &s.label,
            &s.values,
            &saved,
            &BTreeMap::new(),
        );
        form.editing = Some(id);
        form.profile_id = Some(profile_id);
        self.form = Some(form);
    }

    /// Saves the selected ad-hoc connection as a profile.
    pub(crate) fn open_save_form(&mut self) {
        let Some(id) = self.selected_session() else {
            return;
        };
        let Some(s) = self.sessions.get(id) else {
            return;
        };
        if s.profile_id.is_some() {
            self.status = Some(Outcome::Info("Already saved — press e to edit".into()));
            return;
        }
        let mut form = ConnectionForm::prefilled(
            registry::ADAPTERS,
            s.adapter.info().id,
            &s.label,
            &s.values,
            &[],
            &s.adhoc_secrets,
        );
        form.editing = Some(id);
        self.form = Some(form);
    }

    /// Validates the form; returns the adapter, values and secrets to use for
    /// a connection test or save. Saved-but-not-retyped secrets are listed
    /// in `kept`.
    #[allow(clippy::type_complexity)]
    fn form_config(
        &mut self,
    ) -> Option<(
        &'static dyn Adapter,
        OptionValues,
        BTreeMap<String, SecretString>,
        Vec<&'static str>,
    )> {
        let form = self.form.as_mut()?;
        let adapter = form.adapter();
        let values = form.values();
        let secrets = form.new_secrets();
        let kept = form.kept_secret_keys();
        // Validate with placeholders for kept secrets.
        let mut check = clone_secrets(&secrets);
        for k in &kept {
            check.insert((*k).to_owned(), SecretString::from(String::new()));
        }
        if let Err(e) = ConnectConfig::new(adapter.options(), values.clone(), check) {
            form.message = Some((false, e.to_string()));
            return None;
        }
        Some((adapter, values, secrets, kept))
    }

    pub(crate) fn test_form(&mut self) {
        let Some((adapter, values, mut secrets, kept)) = self.form_config() else {
            return;
        };
        let profile_id = self.form.as_ref().and_then(|f| f.profile_id.clone());
        if let Some(form) = &mut self.form {
            form.message = Some((true, "Testing…".into()));
        }
        let store = self.secrets.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = async {
                if let (Some(pid), false) = (profile_id, kept.is_empty()) {
                    let fetched = tokio::task::spawn_blocking(move || {
                        kept.into_iter()
                            .map(|k| store.get(&pid, k).map(|v| (k, v)))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                    for (k, v) in fetched {
                        if let Some(v) = v {
                            secrets.insert(k.to_owned(), v);
                        }
                    }
                }
                let config = ConnectConfig::new(adapter.options(), values, secrets)
                    .map_err(|e| e.to_string())?;
                let conn = adapter.connect(config).await.map_err(|e| e.to_string())?;
                let _ = conn.close().await;
                Ok("Connection OK".to_owned())
            }
            .await;
            let _ = tx.send(Msg::FormTested(result));
        });
    }

    pub(crate) fn save_form(&mut self) {
        let Some((adapter, values, secrets, _kept)) = self.form_config() else {
            return;
        };
        let Some(form) = self.form.as_mut() else {
            return;
        };
        let name = form.name().to_owned();
        if name.is_empty() {
            form.message = Some((false, "Name is required".into()));
            return;
        }
        let Some(profiles) = self.profiles.as_mut() else {
            form.message = Some((
                false,
                "Saving is disabled: connections.toml could not be loaded (see status)".into(),
            ));
            return;
        };
        let profile_id = form.profile_id.clone().unwrap_or_else(new_profile_id);
        let editing = form.editing;
        let profile = Profile {
            id: profile_id.clone(),
            name: name.clone(),
            adapter: adapter.info().id.to_owned(),
            options: values.clone(),
        };
        let mut updated = profiles.clone();
        if let Err(e) = updated.upsert(profile).and_then(|()| updated.save()) {
            form.message = Some((false, e.to_string()));
            return;
        }
        *profiles = updated;

        if !secrets.is_empty() {
            let store: Arc<dyn SecretStore> = self.secrets.clone();
            let tx = self.tx.clone();
            let pid = profile_id.clone();
            tokio::task::spawn_blocking(move || {
                let failed: Vec<String> = secrets
                    .iter()
                    .filter_map(|(k, v)| store.set(&pid, k, v).err().map(|e| e.to_string()))
                    .collect();
                let outcome = if let Some(e) = failed.first() {
                    Outcome::Error(format!("Saved, but storing the password failed: {e}"))
                } else if store.is_persistent() {
                    Outcome::Info(format!("Saved; password stored in {}", store.name()))
                } else {
                    Outcome::Info(format!(
                        "Saved; no OS keychain available — password kept in {}",
                        store.name()
                    ))
                };
                let _ = tx.send(Msg::Status(outcome));
            });
        } else {
            self.status = Some(Outcome::Info(format!("Saved \"{name}\"")));
        }

        match editing {
            Some(id) => {
                if let Some(s) = self.sessions.get_mut(id) {
                    let settings_changed =
                        s.values != values || s.adapter.info().id != adapter.info().id;
                    s.label = name.clone();
                    s.values = values;
                    s.profile_id = Some(profile_id);
                    s.adhoc_secrets.clear();
                    self.catalog
                        .rename_session(id, name, adapter.info().id.to_owned());
                    if settings_changed && s.conn.take().is_some() {
                        self.catalog.reset_session(id);
                    }
                }
            }
            None => {
                let id = self.add_session(
                    Session {
                        adapter,
                        label: name,
                        profile_id: Some(profile_id),
                        values,
                        adhoc_secrets: BTreeMap::new(),
                        conn: None,
                        connecting: false,
                        removed: false,
                    },
                    false,
                );
                self.catalog.select_session(id);
                self.set_focus(crate::app::Focus::Catalog);
            }
        }
        self.form = None;
    }

    // ----- delete -------------------------------------------------------------

    pub(crate) fn confirm_delete(&mut self) {
        let Some(id) = self.selected_session() else {
            return;
        };
        let Some(s) = self.sessions.get(id) else {
            return;
        };
        let message = if s.profile_id.is_some() {
            format!(
                "Delete the saved connection \"{}\"?\nIts stored password is removed from the keychain. This cannot be undone.",
                s.label
            )
        } else {
            format!("Close \"{}\"? (it is not saved)", s.label)
        };
        self.overlay = Some(Overlay::Confirm {
            message,
            action: ConfirmAction::DeleteSession(id),
        });
    }

    pub(crate) fn delete_session(&mut self, id: SessionId) {
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        if let Some(pid) = s.profile_id.clone() {
            let Some(profiles) = self.profiles.as_mut() else {
                self.status = Some(Outcome::Error("Saving is disabled".into()));
                return;
            };
            let mut updated = profiles.clone();
            updated.remove(&pid);
            if let Err(e) = updated.save() {
                self.status = Some(Outcome::Error(e.to_string()));
                return;
            }
            *profiles = updated;
            let keys = secret_keys(s.adapter);
            let store = self.secrets.clone();
            tokio::task::spawn_blocking(move || {
                for k in keys {
                    let _ = store.delete(&pid, k);
                }
            });
        }
        s.removed = true;
        s.conn = None;
        let label = s.label.clone();
        self.catalog.remove_session(id);
        if self.active == Some(id) {
            self.active = None;
        }
        self.status = Some(Outcome::Info(format!("Removed \"{label}\"")));
    }
}
