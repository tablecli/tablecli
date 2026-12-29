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

/// Runs a `password_command` through the user's shell and returns its first
/// line of output as the secret. Errors never include the output.
fn run_password_command(cmd: &str) -> Result<SecretString, String> {
    let output = crate::shell::command(cmd)
        .output()
        .map_err(|e| format!("password command could not run: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "password command failed ({}): {}",
            output.status,
            stderr.lines().next().unwrap_or("").trim()
        ));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|_| "password command printed invalid UTF-8".to_owned())?;
    let line = stdout.lines().next().unwrap_or("").to_owned();
    if line.is_empty() {
        return Err("password command printed nothing".into());
    }
    Ok(SecretString::from(line))
}

/// Closes a connection in the background (a plugin then exits cleanly and
/// releases its files, instead of being killed). Returns whether there was one.
fn close_connection(conn: Option<Arc<dyn Connection>>) -> bool {
    let Some(conn) = conn else {
        return false;
    };
    tokio::spawn(async move {
        let _ = conn.close().await;
    });
    true
}

/// How long quitting waits, at most, for every connection to close (they
/// close at once, side by side). A file database's thread bounds its own
/// close at [`tablecli_core::CLOSE_TIMEOUT`]; a plugin is given about as
/// long. A server connection has nothing to do.
pub(crate) const QUIT_CLOSE_TIMEOUT: std::time::Duration =
    tablecli_core::CLOSE_TIMEOUT.saturating_add(std::time::Duration::from_secs(1));

/// Closes `conns` side by side and waits for them, up to
/// [`QUIT_CLOSE_TIMEOUT`]: at exit, so that a file database writes back
/// what it holds (DuckDB's write-ahead log, SQLite's `-wal` file) before
/// the process ends. A connection that doesn't close in time is left.
pub(crate) async fn close_all(conns: Vec<Arc<dyn Connection>>) {
    if conns.is_empty() {
        return;
    }
    let mut closing = tokio::task::JoinSet::new();
    for conn in conns {
        closing.spawn(async move {
            let _ = conn.close().await;
        });
    }
    let all = async { while closing.join_next().await.is_some() {} };
    if tokio::time::timeout(QUIT_CLOSE_TIMEOUT, all).await.is_err() {
        tracing::warn!("connections still closing at exit were left");
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub(crate) fn clone_secrets(s: &BTreeMap<String, SecretString>) -> BTreeMap<String, SecretString> {
    s.iter()
        .map(|(k, v)| (k.clone(), SecretString::from(v.expose_secret().to_owned())))
        .collect()
}

/// Whether a connection error means the server wants a (different)
/// password: Postgres says "password missing" or "password authentication
/// failed", MySQL "Access denied". Only connect errors count (`Error::Connect`
/// displays as "connection failed: …"): a config error that mentions the
/// Password field, such as ODBC refusing `PWD=`, isn't fixed by a prompt.
pub(crate) fn wants_password(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    e.starts_with("connection failed:")
        && (e.contains("password")
            || e.contains("access denied")
            || e.contains("authentication failed"))
}

/// Keys of the adapter's secret options.
/// Replaces `${env:NAME}` (or `${NAME}`) with the environment variable's
/// value, so saved connections can take hosts, users or passwords from the
/// environment. `$${` keeps a literal `${`. A variable that isn't set is an
/// error rather than an empty string.
pub(crate) fn interpolate(
    text: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("${") {
        if rest[..i].ends_with('$') {
            out.push_str(&rest[..i - 1]);
            out.push_str("${");
            rest = &rest[i + 2..];
            continue;
        }
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(end) = after.find('}') else {
            return Err(format!("unclosed ${{ in “{text}”"));
        };
        let name = after[..end].trim();
        let name = name.strip_prefix("env:").unwrap_or(name).trim();
        match env(name) {
            Some(v) => out.push_str(&v),
            None => return Err(format!("environment variable {name} is not set")),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The environment variables `${env:NAME}` in `text` would read.
pub(crate) fn env_names(text: &str) -> Vec<String> {
    let names = std::cell::RefCell::new(Vec::new());
    let _ = interpolate(text, |n| {
        names.borrow_mut().push(n.to_owned());
        Some(String::new())
    });
    names.into_inner()
}

/// [`interpolate`] over every value and secret, with the process
/// environment.
pub(crate) fn interpolate_all(
    values: &mut tablecli_core::OptionValues,
    secrets: &mut BTreeMap<String, SecretString>,
) -> Result<(), String> {
    let env = |n: &str| std::env::var(n).ok();
    for v in values.values_mut() {
        if v.contains("${") {
            *v = interpolate(v, env)?;
        }
    }
    for s in secrets.values_mut() {
        if s.expose_secret().contains("${") {
            *s = SecretString::from(interpolate(s.expose_secret(), env)?);
        }
    }
    Ok(())
}

/// The folder project connections are listed under.
pub(crate) const PROJECT_FOLDER: &str = "this project";

pub(crate) fn secret_keys(adapter: &dyn Adapter) -> Vec<&'static str> {
    adapter
        .options()
        .iter()
        .filter(|o| o.is_secret())
        .map(|o| o.key)
        .collect()
}

/// Connects with `values`: the secret comes from `password_command` if set,
/// else from the secret store for a saved profile, else from `secrets` (a
/// URL's password); through an SSH tunnel when `values` asks for one.
/// Also returns how to open another connection like it (the dashboard's).
pub(crate) async fn open_connection(
    adapter: &'static dyn Adapter,
    values: tablecli_core::OptionValues,
    mut secrets: BTreeMap<String, SecretString>,
    profile_id: Option<String>,
    password_command: Option<String>,
    store: Arc<dyn tablecli_store::SecretStore>,
) -> Result<(Arc<dyn Connection>, crate::tunnel::Again), String> {
    if let Some(cmd) = password_command {
        // The command's output is the password; nothing is stored.
        let secret = tokio::task::spawn_blocking(move || run_password_command(&cmd))
            .await
            .map_err(|e| e.to_string())??;
        if let Some(key) = secret_keys(adapter).first() {
            secrets.insert((*key).to_owned(), secret);
        }
    } else if let Some(pid) = profile_id {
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
    crate::tunnel::connect_again(adapter, values, secrets).await
}

impl App {
    /// Every connection the app holds, sessions' and dashboards' own,
    /// taken to be closed at exit ([`close_all`]).
    pub(crate) fn take_connections(&mut self) -> Vec<Arc<dyn Connection>> {
        let sessions = self.sessions.iter_mut().filter_map(|s| s.conn.take());
        let dashboards = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.dashboard.as_deref_mut())
            .filter_map(crate::dashboard::Dashboard::take_own_connection);
        sessions.chain(dashboards).collect()
    }

    /// Adds a catalog root for every saved profile, then opens `target`.
    pub(crate) fn init_connections(&mut self, target: Option<StartTarget>) {
        // The project's connections first, filed under "this project".
        let project: Vec<Profile> = self
            .project
            .as_ref()
            .map(crate::project::Project::connections)
            .unwrap_or_default();
        let profiles: Vec<Profile> = project
            .into_iter()
            .map(|mut p| {
                p.options
                    .insert(crate::ui::form::FOLDER.into(), PROJECT_FOLDER.into());
                p
            })
            .chain(
                self.profiles
                    .as_ref()
                    .map(|p| p.list().to_vec())
                    .unwrap_or_default(),
            )
            .collect();
        let mut open_profile = None;
        for profile in profiles {
            let Some(adapter) = registry::by_id(&profile.adapter) else {
                self.status = Some(Outcome::Error(format!(
                    // A plugin not beside tablecli, more often than a
                    // build without it (DuckDB and MongoDB are plugins).
                    "Connection \"{}\" needs the `{}` adapter, which isn't available: \
                     install the `tablecli-{}` plugin next to tablecli (it ships with \
                     releases); `tablecli --adapters` shows what was found",
                    profile.name, profile.adapter, profile.adapter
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
                    tabs_restored: false,
                    prefetched: 0,
                    prefetched_all: false,
                    password_command: profile.password_command.clone(),
                    secrets_of: None,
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
                        tabs_restored: false,
                        prefetched: 0,
                        prefetched_all: false,
                        password_command: None,
                        secrets_of: None,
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
        if open_profile.is_none() && !self.sessions.iter().any(|s| s.profile_id.is_none()) {
            // Nothing to open from the command line: start in the connections
            // modal.
            self.open_connections();
        }
    }

    /// When the catalog's selection is one of a server's other databases
    /// (Postgres' "Other databases" folder), connects to it as its own
    /// session with the same settings and credentials, or selects that
    /// session if already open. Returns whether it was one.
    pub(crate) fn open_other_database(&mut self) -> bool {
        let Some(sel) = self.catalog.selection() else {
            return false;
        };
        let other = matches!(
            sel.path.segments(),
            [f, d] if f.kind == tablecli_core::ObjectKind::Folder
                && f.name == tablecli_core::OTHER_DATABASES
                && d.kind == tablecli_core::ObjectKind::Database
        );
        let Some(s) = self.sessions.get(sel.session).filter(|_| other) else {
            return false;
        };
        let mut values = s.values.clone();
        values.insert("database".into(), sel.name.clone());
        let secrets_of = s.profile_id.clone().or_else(|| s.secrets_of.clone());
        let existing = self.sessions.iter().position(|o| {
            !o.removed
                && o.adapter.info().id == s.adapter.info().id
                && o.values == values
                && o.profile_id.is_none()
        });
        if let Some(id) = existing {
            self.catalog.select_session(id);
            self.active = Some(id);
            return true;
        }
        // "prod › analytics" from "prod" (or from an earlier "prod › app").
        let base = s.label.split(" › ").next().unwrap_or(&s.label).to_owned();
        let session = Session {
            adapter: s.adapter,
            label: format!("{base} › {}", sel.name),
            profile_id: None,
            values,
            adhoc_secrets: clone_secrets(&s.adhoc_secrets),
            conn: None,
            connecting: false,
            removed: false,
            tabs_restored: false,
            prefetched: 0,
            prefetched_all: false,
            password_command: s.password_command.clone(),
            secrets_of,
        };
        let id = self.add_session(session, true);
        self.catalog.select_session(id);
        self.active = Some(id);
        true
    }

    /// Registers a session and its catalog root; connects right away when
    /// `expand` is set.
    pub(crate) fn add_session(&mut self, session: Session, expand: bool) -> SessionId {
        let id = self.sessions.len();
        let detail = session.adapter.info().id.to_owned();
        let label = session.label.clone();
        self.sessions.push(session);
        if let Some(request) = self.catalog.add_session(id, label, detail, expand) {
            self.spawn_load(request);
        }
        id
    }

    /// Whether session `id` is a connection of a project the user hasn't
    /// trusted: it can't connect (or be edited) until they do.
    pub(crate) fn untrusted(&self, id: SessionId) -> bool {
        let Some(pid) = self.sessions.get(id).and_then(|s| s.profile_id.as_deref()) else {
            return false;
        };
        self.project.as_ref().is_some_and(|p| p.blocks(pid))
    }

    /// Asks whether to trust the project (listing what its file would run),
    /// then does `then` with session `id`.
    pub(crate) fn ask_trust(&mut self, id: SessionId, then: TrustThen) {
        let Some(project) = &self.project else {
            return;
        };
        let message = project.review();
        if matches!(
            self.overlay,
            Some(Overlay::Confirm {
                action: ConfirmAction::TrustProject { .. },
                ..
            })
        ) {
            return;
        }
        self.push_overlay(Overlay::Confirm {
            message,
            action: ConfirmAction::TrustProject {
                session: id,
                then,
                scroll: 0,
            },
        });
    }

    /// The arrows, page keys, Home/End (and the wheel, which sends arrows)
    /// scroll the trust dialog instead of answering it: its review can be
    /// longer than the screen, and all of it should be readable before
    /// `y`. The drawing keeps the scroll within the text. Returns whether
    /// the key was used.
    pub(crate) fn scroll_trust_review(&mut self, key: &crossterm::event::KeyEvent) -> bool {
        let Some(Overlay::Confirm {
            action: ConfirmAction::TrustProject { scroll, .. },
            ..
        }) = &mut self.overlay
        else {
            return false;
        };
        use crossterm::event::KeyCode;
        const PAGE: u16 = 10;
        *scroll = match key.code {
            KeyCode::Up => scroll.saturating_sub(1),
            KeyCode::Down => scroll.saturating_add(1),
            KeyCode::PageUp => scroll.saturating_sub(PAGE),
            KeyCode::PageDown => scroll.saturating_add(PAGE),
            KeyCode::Home => 0,
            KeyCode::End => u16::MAX,
            _ => return false,
        };
        true
    }

    /// The user trusts the project: recorded, then `then` goes ahead.
    pub(crate) fn trust_project(&mut self, id: SessionId, then: TrustThen) {
        let Some(project) = self.project.as_mut() else {
            return;
        };
        if let Err(e) = project.trust(self.state.as_ref()) {
            self.status = Some(Outcome::Error(format!(
                "Trusted for this run only: couldn't record it ({e})"
            )));
        }
        match then {
            TrustThen::Open => self.open_session(id),
            TrustThen::Edit => self.open_edit_form_for(id),
            TrustThen::Duplicate => self.duplicate_session(id),
        }
    }

    /// Applies one change (add, replace, remove) to a connections file as
    /// it is on disk now: the project's (`project`), refused if it changed
    /// since it was read, or the user's own, merged with what was written
    /// to it meanwhile.
    fn change_file<T>(
        &mut self,
        project: bool,
        change: impl FnOnce(&mut tablecli_store::Profiles) -> tablecli_store::Result<T>,
    ) -> Result<T, String> {
        if project {
            let Some(p) = self.project.as_mut() else {
                return Err("No project is open".into());
            };
            let out = p.update(change)?;
            self.project_wrote();
            Ok(out)
        } else {
            let Some(p) = self.profiles.as_mut() else {
                return Err(
                    "Saving is disabled: connections.toml could not be loaded (see status)".into(),
                );
            };
            p.update(change).map_err(|e| e.to_string())
        }
    }

    /// tablecli wrote the project's file itself: a trusted project stays
    /// trusted with what was written.
    fn project_wrote(&mut self) {
        let Some(project) = self.project.as_mut() else {
            return;
        };
        if let Err(e) = project.wrote(self.state.as_ref()) {
            self.status = Some(Outcome::Error(format!(
                "Saved, but couldn't record the project as trusted: {e}"
            )));
        }
    }

    /// Starts connecting a session (no-op if connected or connecting). A
    /// connection of an untrusted project asks for trust instead: nothing
    /// of its file runs before.
    pub(crate) fn ensure_connected(&mut self, id: SessionId) {
        if self.untrusted(id) {
            self.ask_trust(id, TrustThen::Open);
            return;
        }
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
        let mut values = s.values.clone();
        if self.read_only {
            values.insert(tablecli_core::READ_ONLY_OPTION.into(), "true".into());
        }
        let secrets = clone_secrets(&s.adhoc_secrets);
        let profile_id = s.profile_id.clone().or_else(|| s.secrets_of.clone());
        let password_command = s.password_command.clone();
        tokio::spawn(async move {
            let result = open_connection(
                adapter,
                values,
                secrets,
                profile_id,
                password_command,
                store,
            )
            .await;
            let (result, again) = match result {
                Ok((conn, again)) => (Ok(conn), Some(Arc::new(again))),
                Err(e) => (Err(e), None),
            };
            let _ = tx.send(Msg::Connected {
                session: id,
                result,
                again,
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
                tracing::info!(adapter = s.adapter.info().id, label = %s.label, "connected");
                s.conn = Some(conn);
                // A new session has no transaction (the mode is kept).
                if let Some(tx) = self.transactions.get_mut(&id) {
                    tx.open = false;
                }
                // Nor a database a `use` switched to.
                self.used_databases.remove(&id);
                if let Some(state) = &self.state {
                    let recent = tablecli_store::RecentConnection {
                        profile_id: s.profile_id.clone(),
                        adapter: s.adapter.info().id.to_owned(),
                        label: s.label.clone(),
                        // Session values never contain secrets.
                        options: s.values.clone(),
                        opened_at: now(),
                    };
                    let _ = state.record_opened(&recent);
                }
                let via = s
                    .values
                    .get(crate::tunnel::SSH_OPTION)
                    .filter(|d| !d.trim().is_empty())
                    .map(|d| format!(" through ssh {d}"))
                    .unwrap_or_default();
                self.status = Some(Outcome::Info(format!(
                    "Connected to {} ({}){via}",
                    s.label,
                    s.adapter.info().name
                )));
                // A remote connection that isn't encrypted or verified, once.
                let default_host = s
                    .adapter
                    .options()
                    .iter()
                    .find(|o| o.key == "host")
                    .and_then(|o| o.default)
                    .unwrap_or("localhost");
                let transport = s.conn.as_ref().and_then(|c| c.transport());
                if let Some(warning) =
                    crate::transport::warning(&s.label, &s.values, default_host, transport)
                    && self.transport_warned.insert(id)
                {
                    self.status = Some(Outcome::Error(format!("Connected. {warning}")));
                }
                self.active = Some(id);
                let startup = (s.profile_id.is_none())
                    .then(|| self.startup.take())
                    .flatten();
                if let Some((sql, name)) = startup {
                    // A data file: its own tab, not tabs of earlier
                    // in-memory sessions.
                    if let Some(s) = self.sessions.get_mut(id) {
                        s.tabs_restored = true;
                    }
                    let blank = self.tabs[self.tab].editor.text().trim().is_empty()
                        && !self.tabs[self.tab].results().has_result_set();
                    if blank {
                        self.tabs[self.tab].name = name;
                    } else {
                        self.new_tab(Some(name));
                    }
                    self.tabs[self.tab].session = Some(id);
                    self.tabs[self.tab].editor.set_text(&sql);
                    let statements = self.tabs[self.tab]
                        .editor
                        .all_statements(tablecli_core::Dialect::DuckDb);
                    // The first creates the file's view: tablecli's own
                    // statement, run at once, past the write confirmation
                    // and the read-only check, which are for the user's.
                    self.startup_setup = statements.first().cloned();
                    self.run_now(statements);
                    self.set_focus(crate::app::Focus::Results);
                }
                self.restore_tabs(id);
                self.spawn_load(crate::ui::catalog::LoadRequest {
                    session: id,
                    path: ObjectPath::root(),
                });
            }
            Err(e) => {
                tracing::warn!(adapter = s.adapter.info().id, label = %s.label, "connection failed: {e}");
                let ask = s.password_command.is_none()
                    && !secret_keys(s.adapter).is_empty()
                    && wants_password(&e);
                let retry = !s.adhoc_secrets.is_empty();
                self.status = Some(Outcome::Error(format!("{}: {e}", s.label)));
                self.catalog.loaded(id, &ObjectPath::root(), Err(e));
                if ask {
                    self.push_overlay(Overlay::Password {
                        session: id,
                        text: crate::app::PasswordText::default(),
                        retry,
                    });
                }
            }
        }
    }

    /// Connects session `id` again with `password` for its first secret
    /// option. The password lives only in memory for this session; saving
    /// the connection is what stores it in the keychain.
    pub(crate) fn retry_with_password(&mut self, id: SessionId, password: String) {
        let Some(s) = self.sessions.get_mut(id).filter(|s| !s.removed) else {
            return;
        };
        let Some(key) = secret_keys(s.adapter).first().copied() else {
            return;
        };
        s.adhoc_secrets
            .insert(key.to_owned(), SecretString::from(password));
        self.status = Some(Outcome::Info(format!("Connecting to {}…", s.label)));
        self.ensure_connected(id);
    }

    fn selected_session(&self) -> Option<SessionId> {
        self.catalog.selection().map(|s| s.session)
    }

    pub(crate) fn disconnect_selected(&mut self) {
        if let Some(id) = self.selected_session() {
            self.disconnect(id);
        }
    }

    /// Closes session `id`'s connection. A saved connection stays in the
    /// catalog (collapsed, ready to reconnect); an unsaved one is removed
    /// from it — closing it is the only way to make it go away.
    pub(crate) fn disconnect(&mut self, id: SessionId) {
        // Its dashboards close their own connections and stop.
        self.dashboard_disconnected(id);
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        let was_connected = close_connection(s.conn.take());
        let label = s.label.clone();
        if let Some(tx) = self.transactions.get_mut(&id) {
            tx.open = false;
        }
        tracing::info!(adapter = s.adapter.info().id, %label, was_connected, "disconnected");
        if s.profile_id.is_none() {
            s.removed = true;
            self.catalog.remove_session(id);
            if self.active == Some(id) {
                self.active = None;
            }
            self.status = Some(Outcome::Info(format!("Closed {label}")));
        } else {
            self.catalog.reset_session(id);
            self.catalog.select_session(id);
            if was_connected {
                self.status = Some(Outcome::Info(format!("Disconnected from {label}")));
            }
        }
    }

    // ----- form ---------------------------------------------------------------

    /// Session `id`'s settings as its file has them, for the form: a
    /// project connection's relative `path` as written (the session holds
    /// it resolved against the project's root, for connecting), so saving
    /// the form doesn't put this machine's path in the shared file.
    fn values_as_written(&self, id: SessionId) -> tablecli_core::OptionValues {
        let Some(s) = self.sessions.get(id) else {
            return Default::default();
        };
        let written = s.profile_id.as_deref().and_then(|pid| {
            self.project.as_ref()?.profiles.get(pid).map(|p| {
                let mut values = p.options.clone();
                values.insert(crate::ui::form::FOLDER.into(), PROJECT_FOLDER.into());
                values
            })
        });
        written.unwrap_or_else(|| s.values.clone())
    }

    /// Whether the form's settings are anchored in the project: filed under
    /// "this project", or a project connection being moved out of it. Its
    /// relative `path` is then the project's.
    fn form_in_project(&self, values: &tablecli_core::OptionValues) -> bool {
        let Some(project) = &self.project else {
            return false;
        };
        values.get(crate::ui::form::FOLDER).map(|f| f.trim()) == Some(PROJECT_FOLDER)
            || self
                .form
                .as_ref()
                .and_then(|f| f.profile_id.as_deref())
                .is_some_and(|pid| project.profiles.get(pid).is_some())
    }

    pub(crate) fn open_new_form(&mut self) {
        self.show_form(ConnectionForm::new(registry::adapters()));
    }

    /// Edits the selected saved connection.
    pub(crate) fn open_edit_form(&mut self) {
        if let Some(id) = self.selected_session() {
            self.open_edit_form_for(id);
        }
    }

    pub(crate) fn open_edit_form_for(&mut self, id: SessionId) {
        if self.untrusted(id) {
            return self.ask_trust(id, TrustThen::Edit);
        }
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
        let mut values = self.values_as_written(id);
        if let Some(cmd) = &s.password_command {
            values.insert(crate::ui::form::PASSWORD_COMMAND.to_owned(), cmd.clone());
        }
        let mut form = ConnectionForm::prefilled(
            registry::adapters(),
            s.adapter.info().id,
            &s.label,
            &values,
            &saved,
            &BTreeMap::new(),
        );
        form.editing = Some(id);
        form.profile_id = Some(profile_id);
        self.show_form(form);
    }

    /// `y` in the list: a new connection with the selected one's settings
    /// (its password isn't copied: type it, or keep its password command).
    pub(crate) fn duplicate_connection_row(&mut self) {
        let Some(ConnItem::Saved(id)) = self.selected_conn_row().map(|r| r.item) else {
            self.status = Some(Outcome::Info("Duplicate a saved connection".into()));
            return;
        };
        self.duplicate_session(id);
    }

    /// A new connection form with session `id`'s settings.
    fn duplicate_session(&mut self, id: SessionId) {
        if self.untrusted(id) {
            return self.ask_trust(id, TrustThen::Duplicate);
        }
        let Some(s) = self.sessions.get(id) else {
            return;
        };
        let mut values = self.values_as_written(id);
        if let Some(cmd) = &s.password_command {
            values.insert(crate::ui::form::PASSWORD_COMMAND.to_owned(), cmd.clone());
        }
        let form = ConnectionForm::prefilled(
            registry::adapters(),
            s.adapter.info().id,
            &format!("{} copy", s.label),
            &values,
            &[],
            &BTreeMap::new(),
        );
        self.show_form(form);
    }

    /// Saves the selected ad-hoc connection as a profile.
    pub(crate) fn open_save_form(&mut self) {
        if let Some(id) = self.selected_session() {
            self.open_save_form_for(id);
        }
    }

    /// Saves ad-hoc session `id` as a profile (the form starts prefilled).
    pub(crate) fn open_save_form_for(&mut self, id: SessionId) {
        let Some(s) = self.sessions.get(id) else {
            return;
        };
        if s.profile_id.is_some() {
            self.status = Some(Outcome::Info("Already saved — press e to edit".into()));
            return;
        }
        let mut form = ConnectionForm::prefilled(
            registry::adapters(),
            s.adapter.info().id,
            &s.label,
            &s.values,
            &[],
            &s.adhoc_secrets,
        );
        form.editing = Some(id);
        // Once saved, its unsaved entry leaves the recent list.
        form.replaces_recent = Some(Box::new(tablecli_store::RecentConnection {
            profile_id: None,
            adapter: s.adapter.info().id.to_owned(),
            label: s.label.clone(),
            options: s.values.clone(),
            opened_at: 0,
        }));
        self.show_form(form);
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
        let Some((adapter, mut values, mut secrets, kept)) = self.form_config() else {
            return;
        };
        // A project's relative path is opened from the project's root.
        if self.form_in_project(&values)
            && let Some(project) = &self.project
        {
            project.resolve(&mut values);
        }
        let password_command = values
            .remove(crate::ui::form::PASSWORD_COMMAND)
            .filter(|c| !c.trim().is_empty());
        let profile_id = self.form.as_ref().and_then(|f| f.profile_id.clone());
        if let Some(form) = &mut self.form {
            form.message = Some((true, "Testing…".into()));
        }
        let store = self.secrets.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = async {
                if let Some(cmd) = password_command {
                    let secret = tokio::task::spawn_blocking(move || run_password_command(&cmd))
                        .await
                        .map_err(|e| e.to_string())??;
                    if let Some(key) = secret_keys(adapter).first() {
                        secrets.insert((*key).to_owned(), secret);
                    }
                } else if let (Some(pid), false) = (profile_id, kept.is_empty()) {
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
                let conn = crate::tunnel::connect(adapter, values, secrets).await?;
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
        let profile_id = form.profile_id.clone().unwrap_or_else(new_profile_id);
        let editing = form.editing;
        let mut values = values;
        // The folder "this project" means the project's shared file.
        let to_project = self.project.is_some()
            && values.get(crate::ui::form::FOLDER).map(|f| f.trim()) == Some(PROJECT_FOLDER);
        if to_project {
            values.remove(crate::ui::form::FOLDER);
        }
        let mut file_values = values.clone();
        if to_project {
            values.insert(crate::ui::form::FOLDER.into(), PROJECT_FOLDER.into());
        }
        // The project's file gets the path as typed (relative to the
        // project, the same on every machine); the session opens it from the
        // project's root. Moved out to the user's own file, it is written
        // resolved: there a relative path would lose its anchor.
        if let Some(project) = &self.project {
            let from_project = !to_project && project.profiles.get(&profile_id).is_some();
            if to_project || from_project {
                project.resolve(&mut values);
            }
            if from_project {
                project.resolve(&mut file_values);
            }
        }
        // Moving between the two files: in the other one now.
        let in_other = if to_project {
            self.profiles
                .as_ref()
                .is_some_and(|p| p.get(&profile_id).is_some())
        } else {
            self.project
                .as_ref()
                .is_some_and(|p| p.profiles.get(&profile_id).is_some())
        };
        let password_command = values
            .remove(crate::ui::form::PASSWORD_COMMAND)
            .filter(|c| !c.trim().is_empty());
        file_values.remove(crate::ui::form::PASSWORD_COMMAND);
        let profile = Profile {
            id: profile_id.clone(),
            name: name.clone(),
            adapter: adapter.info().id.to_owned(),
            options: file_values,
            password_command: password_command.clone(),
        };
        // Into its file first, then off the other one: a failure in between
        // leaves it in both files rather than in neither.
        let saved = self
            .change_file(to_project, |f| f.upsert(profile))
            .and_then(|()| {
                if in_other {
                    self.change_file(!to_project, |f| Ok(f.remove(&profile_id)))
                        .map(drop)
                } else {
                    Ok(())
                }
            });
        if let Err(e) = saved {
            if let Some(form) = self.form.as_mut() {
                form.message = Some((false, e));
            }
            return;
        }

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
                    s.password_command = password_command;
                    s.profile_id = Some(profile_id);
                    s.adhoc_secrets.clear();
                    self.catalog
                        .rename_session(id, name, adapter.info().id.to_owned());
                    if settings_changed && close_connection(s.conn.take()) {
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
                        tabs_restored: false,
                        prefetched: 0,
                        prefetched_all: false,
                        password_command,
                        secrets_of: None,
                    },
                    false,
                );
                self.catalog.select_session(id);
                self.set_focus(crate::app::Focus::Catalog);
            }
        }
        let saved = editing.unwrap_or(self.sessions.len().saturating_sub(1));
        if let (Some(r), Some(state)) = (
            self.form.as_mut().and_then(|f| f.replaces_recent.take()),
            &self.state,
        ) {
            let _ = state.forget_recent(&r);
        }
        self.close_form();
        self.select_in_connections(saved);
    }

    /// Moves the connections list's selection to session `id`, if the list
    /// is open (e.g. after saving it from the list).
    fn select_in_connections(&mut self, id: SessionId) {
        let Some(Overlay::Connections { filter, .. }) = &self.overlay else {
            return;
        };
        let rows = self.connection_rows(filter.as_deref());
        if let Some(i) = rows
            .iter()
            .position(|r| matches!(r.item, ConnItem::Saved(s) if s == id))
            && let Some(Overlay::Connections { selected, .. }) = &mut self.overlay
        {
            *selected = i;
        }
    }

    // ----- delete -------------------------------------------------------------

    pub(crate) fn confirm_delete(&mut self) {
        if let Some(id) = self.selected_session() {
            self.confirm_delete_for(id);
        }
    }

    pub(crate) fn confirm_delete_for(&mut self, id: SessionId) {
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
        self.push_overlay(Overlay::Confirm {
            message,
            action: ConfirmAction::DeleteSession(id),
        });
    }

    pub(crate) fn delete_session(&mut self, id: SessionId) {
        let cache_key = self.session_key(id);
        let Some(pid) = self.sessions.get(id).map(|s| s.profile_id.clone()) else {
            return;
        };
        if let Some(pid) = &pid {
            // From whichever file holds it: the project's or the user's.
            let in_project = self
                .project
                .as_ref()
                .is_some_and(|p| p.profiles.get(pid).is_some());
            if let Err(e) = self.change_file(in_project, |f| Ok(f.remove(pid))) {
                self.status = Some(Outcome::Error(e));
                return;
            }
        }
        let Some(s) = self.sessions.get_mut(id) else {
            return;
        };
        if let Some(pid) = pid {
            let keys = secret_keys(s.adapter);
            let store = self.secrets.clone();
            tokio::task::spawn_blocking(move || {
                for k in keys {
                    let _ = store.delete(&pid, k);
                }
            });
        }
        if let (Some(state), Some(pid)) = (&self.state, &s.profile_id) {
            let _ = state.forget_profile(pid);
            if let Some(key) = &cache_key {
                let _ = state.clear_catalog_cache(key);
            }
        }
        s.removed = true;
        close_connection(s.conn.take());
        let label = s.label.clone();
        self.catalog.remove_session(id);
        if self.active == Some(id) {
            self.active = None;
        }
        self.status = Some(Outcome::Info(format!("Removed \"{label}\"")));
    }
}

// ----- connections modal --------------------------------------------------------

/// One row of the connections modal.
#[derive(Debug, Clone)]
pub(crate) enum ConnItem {
    /// A saved connection (its session).
    Saved(SessionId),
    /// A recently opened file/URL that is not saved.
    Recent(tablecli_store::RecentConnection),
    /// A database in a running Docker container.
    Docker(Box<crate::docker::Found>),
}

/// What a row shows.
#[derive(Debug, Clone)]
pub(crate) struct ConnRow {
    pub(crate) item: ConnItem,
    pub(crate) label: String,
    pub(crate) adapter: &'static str,
    pub(crate) detail: String,
    pub(crate) opened_at: Option<u64>,
    pub(crate) connected: bool,
    /// Saved connections: the folder they're filed under.
    pub(crate) folder: Option<String>,
    /// A connection of a project that isn't trusted.
    pub(crate) untrusted: bool,
}

impl App {
    /// Opens the connections modal.
    pub(crate) fn open_connections(&mut self) {
        self.overlay = Some(Overlay::Connections {
            filter: None,
            selected: 0,
        });
        // Look for databases in Docker containers meanwhile (not in tests:
        // they must not depend on what runs on the machine).
        if !cfg!(test) {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Msg::DockerFound(crate::docker::discover()));
            });
        }
    }

    /// The session for a container's database (opened before, or new).
    fn session_for_docker(&mut self, found: &crate::docker::Found) -> Option<SessionId> {
        let adapter = registry::by_id(found.adapter)?;
        let parsed = adapter.parse_target(&found.url)?;
        if let Some(id) = self.sessions.iter().position(|s| {
            !s.removed
                && s.profile_id.is_none()
                && s.adapter.info().id == found.adapter
                && s.values == parsed.values
        }) {
            return Some(id);
        }
        let mut secrets = parsed.secrets;
        if let (Some(pw), Some(key)) = (&found.password, secret_keys(adapter).first()) {
            secrets.insert((*key).to_owned(), SecretString::from(pw.clone()));
        }
        Some(self.add_session(
            Session {
                adapter,
                label: found.name.clone(),
                profile_id: None,
                values: parsed.values,
                adhoc_secrets: secrets,
                conn: None,
                connecting: false,
                removed: false,
                tabs_restored: false,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            },
            false,
        ))
    }

    /// Rows of the connections modal: saved connections (most recently
    /// opened first), then recent unsaved files/URLs.
    pub(crate) fn connection_rows(&self, filter: Option<&str>) -> Vec<ConnRow> {
        let recent = self
            .state
            .as_ref()
            .and_then(|s| s.recent_connections(50).ok())
            .unwrap_or_default();
        let opened = |pid: &str| {
            recent
                .iter()
                .find(|r| r.profile_id.as_deref() == Some(pid))
                .map(|r| r.opened_at)
        };
        let mut saved: Vec<ConnRow> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.removed && s.profile_id.is_some())
            .map(|(id, s)| ConnRow {
                item: ConnItem::Saved(id),
                folder: s
                    .values
                    .get(crate::ui::form::FOLDER)
                    .filter(|f| !f.trim().is_empty())
                    .cloned(),
                label: s.label.clone(),
                adapter: s.adapter.info().id,
                detail: s.adapter.describe(&s.values),
                opened_at: s.profile_id.as_deref().and_then(opened),
                connected: s.conn.is_some(),
                untrusted: self.untrusted(id),
            })
            .collect();
        // By folder (none first), then most recently opened.
        saved.sort_by(|a, b| {
            a.folder
                .cmp(&b.folder)
                .then(b.opened_at.cmp(&a.opened_at))
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        let adhoc = recent
            .into_iter()
            .filter(|r| r.profile_id.is_none())
            .filter_map(|r| {
                let adapter = registry::by_id(&r.adapter)?;
                let connected = self
                    .find_recent_session(&r)
                    .is_some_and(|id| self.sessions[id].conn.is_some());
                Some(ConnRow {
                    label: r.label.clone(),
                    adapter: adapter.info().id,
                    detail: adapter.describe(&r.options),
                    opened_at: Some(r.opened_at),
                    connected,
                    folder: None,
                    untrusted: false,
                    item: ConnItem::Recent(r),
                })
            });
        let docker = self.docker.iter().filter_map(|f| {
            let adapter = registry::by_id(f.adapter)?;
            let values = adapter.parse_target(&f.url)?.values;
            let connected = self.sessions.iter().any(|s| {
                !s.removed
                    && s.conn.is_some()
                    && s.adapter.info().id == f.adapter
                    && s.values == values
            });
            Some(ConnRow {
                label: f.name.clone(),
                adapter: adapter.info().id,
                detail: format!("{} · {}", f.image, adapter.describe(&values)),
                opened_at: None,
                connected,
                folder: None,
                untrusted: false,
                item: ConnItem::Docker(Box::new(f.clone())),
            })
        });
        let needle = filter.unwrap_or("").to_lowercase();
        saved
            .into_iter()
            .chain(adhoc)
            .chain(docker)
            .filter(|r| {
                needle.is_empty()
                    || r.label.to_lowercase().contains(&needle)
                    || r.detail.to_lowercase().contains(&needle)
                    || r.adapter.contains(&needle)
            })
            .collect()
    }

    pub(crate) fn on_connections_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        let Some(Overlay::Connections { filter, .. }) = &self.overlay else {
            return;
        };
        let filtering = filter.is_some();
        let last = self
            .connection_rows(filter.clone().as_deref())
            .len()
            .saturating_sub(1);
        let Some(Overlay::Connections { filter, selected }) = &mut self.overlay else {
            return;
        };
        // Moving never goes past the last row.
        match key.code {
            KeyCode::Up => *selected = selected.saturating_sub(1).min(last),
            KeyCode::Down => *selected = (*selected + 1).min(last),
            KeyCode::Char('k') if !filtering => {
                *selected = selected.saturating_sub(1).min(last);
            }
            KeyCode::Char('j') if !filtering => {
                *selected = (*selected + 1).min(last);
            }
            KeyCode::Home | KeyCode::Char('g') if !filtering => *selected = 0,
            KeyCode::End | KeyCode::Char('G') if !filtering => *selected = last,
            // While filtering, other keys are text.
            KeyCode::Esc if filtering => *filter = None,
            KeyCode::Enter if filtering => self.open_connection_row(None),
            _ if filtering => {
                if let Some(f) = filter
                    && crate::keys::edit_line(f, &key)
                {
                    *selected = 0;
                }
            }
            KeyCode::Esc | KeyCode::Char('q' | 'c') => self.close_overlay(),
            KeyCode::Char('/') => *filter = Some(String::new()),
            KeyCode::Enter | KeyCode::Char('o') => self.open_connection_row(None),
            KeyCode::Char('n') => self.open_new_form(),
            KeyCode::Char('e') => self.edit_connection_row(),
            KeyCode::Char('d' | 'D') | KeyCode::Delete => self.delete_connection_row(),
            KeyCode::Char('x') => self.disconnect_connection_row(),
            KeyCode::Char('y') => self.duplicate_connection_row(),
            _ => {}
        }
    }

    /// `e` in the list: edit a saved connection, or save a recent one.
    pub(crate) fn edit_connection_row(&mut self) {
        match self.selected_conn_row().map(|r| r.item) {
            Some(ConnItem::Saved(id)) => self.open_edit_form_for(id),
            Some(ConnItem::Recent(r)) => {
                // An open session for it is converted; otherwise the form
                // starts from the entry without opening anything.
                if let Some(id) = self.find_recent_session(&r) {
                    self.open_save_form_for(id);
                } else if let Some(adapter) = registry::by_id(&r.adapter) {
                    let mut form = ConnectionForm::prefilled(
                        registry::adapters(),
                        adapter.info().id,
                        &r.label,
                        &r.options,
                        &[],
                        &BTreeMap::new(),
                    );
                    form.replaces_recent = Some(Box::new(r));
                    self.show_form(form);
                }
            }
            // Containers come and go with Docker; nothing to edit or delete.
            Some(ConnItem::Docker(_)) => {}
            None => {}
        }
    }

    /// An open ad-hoc session for a recent entry's target.
    fn find_recent_session(&self, r: &tablecli_store::RecentConnection) -> Option<SessionId> {
        self.sessions.iter().position(|s| {
            !s.removed
                && s.profile_id.is_none()
                && s.adapter.info().id == r.adapter
                && s.values == r.options
        })
    }

    /// `d` in the list: delete a saved connection or forget a recent entry,
    /// after a confirmation shown above the list.
    pub(crate) fn delete_connection_row(&mut self) {
        match self.selected_conn_row().map(|r| r.item) {
            Some(ConnItem::Saved(id)) => self.confirm_delete_for(id),
            Some(ConnItem::Recent(r)) => {
                let message = format!(
                    "Remove \"{}\" from recent connections?\nIt is closed if open; the file or database itself is not touched.",
                    r.label
                );
                self.push_overlay(Overlay::Confirm {
                    message,
                    action: ConfirmAction::ForgetRecent(Box::new(r)),
                });
            }
            // Containers come and go with Docker; nothing to edit or delete.
            Some(ConnItem::Docker(_)) => {}
            None => {}
        }
    }

    /// `x` in the list: close the selected row's connection.
    pub(crate) fn disconnect_connection_row(&mut self) {
        let id = match self.selected_conn_row().map(|r| r.item) {
            Some(ConnItem::Saved(id)) => Some(id),
            Some(ConnItem::Recent(r)) => self.find_recent_session(&r),
            Some(ConnItem::Docker(_)) | None => None,
        };
        if let Some(id) = id {
            self.disconnect(id);
        }
    }

    /// Removes a recent entry (confirmed), closing it if it is open.
    pub(crate) fn forget_recent(&mut self, r: &tablecli_store::RecentConnection) {
        let Some(state) = &self.state else {
            return;
        };
        let result = state.forget_recent(r);
        if let Some(id) = self.find_recent_session(r) {
            self.disconnect(id);
        }
        match result {
            Ok(()) => {
                self.status = Some(Outcome::Info(format!(
                    "Removed \"{}\" from recent",
                    r.label
                )))
            }
            Err(e) => self.status = Some(Outcome::Error(e.to_string())),
        }
        self.clamp_connections_selection();
    }

    /// Keeps the list's selection on a row after rows disappear.
    pub(crate) fn clamp_connections_selection(&mut self) {
        let Some(Overlay::Connections { filter, .. }) = &self.overlay else {
            return;
        };
        let last = self
            .connection_rows(filter.clone().as_deref())
            .len()
            .saturating_sub(1);
        if let Some(Overlay::Connections { selected, .. }) = &mut self.overlay {
            *selected = (*selected).min(last);
        }
    }

    /// The session for a recent (unsaved) entry: an open one for the same
    /// target, or a new, not yet connected one.
    fn session_for_recent(&mut self, r: tablecli_store::RecentConnection) -> SessionId {
        if let Some(id) = self.find_recent_session(&r) {
            return id;
        }
        let Some(adapter) = registry::by_id(&r.adapter) else {
            // Rows are only built for compiled adapters.
            return self.sessions.len();
        };
        self.add_session(
            Session {
                adapter,
                label: r.label,
                profile_id: None,
                values: r.options,
                adhoc_secrets: BTreeMap::new(),
                conn: None,
                connecting: false,
                removed: false,
                tabs_restored: false,
                prefetched: 0,
                prefetched_all: false,
                password_command: None,
                secrets_of: None,
            },
            false,
        )
    }

    fn selected_conn_row(&self) -> Option<ConnRow> {
        let Some(Overlay::Connections { filter, selected }) = &self.overlay else {
            return None;
        };
        let rows = self.connection_rows(filter.as_deref());
        let i = (*selected).min(rows.len().checked_sub(1)?);
        rows.into_iter().nth(i)
    }

    /// Opens the selected row (or row `index`, from a click).
    pub(crate) fn open_connection_row(&mut self, index: Option<usize>) {
        let row = match index {
            Some(i) => {
                let filter = match &self.overlay {
                    Some(Overlay::Connections { filter, .. }) => filter.clone(),
                    _ => None,
                };
                self.connection_rows(filter.as_deref()).into_iter().nth(i)
            }
            None => self.selected_conn_row(),
        };
        let Some(row) = row else {
            return;
        };
        if let ConnItem::Saved(id) = row.item
            && self.untrusted(id)
        {
            // Over the list: cancelling goes back to it.
            return self.ask_trust(id, TrustThen::Open);
        }
        self.dismiss_overlays();
        let id = match row.item {
            ConnItem::Saved(id) => id,
            ConnItem::Recent(r) => {
                if registry::by_id(&r.adapter).is_none() {
                    return;
                }
                self.session_for_recent(r)
            }
            ConnItem::Docker(found) => match self.session_for_docker(&found) {
                Some(id) => id,
                None => return,
            },
        };
        self.open_session(id);
    }

    /// Selects session `id` in the catalog, expands it (connecting) and
    /// makes it the editor's connection.
    fn open_session(&mut self, id: SessionId) {
        self.dismiss_overlays();
        self.catalog.select_session(id);
        if let Some(request) = self.catalog.expand() {
            self.spawn_load(request);
        }
        self.active = Some(id);
        self.set_focus(crate::app::Focus::Editor);
    }
}

/// What to do once the user trusts a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrustThen {
    /// Open (connect) the connection.
    Open,
    /// Open its edit form.
    Edit,
    /// Open a new form with its settings.
    Duplicate,
}

#[cfg(all(test, unix))]
mod tests {
    use super::{run_password_command, wants_password};

    #[test]
    fn password_prompt_only_for_auth_failures() {
        assert!(wants_password(
            "connection failed: invalid configuration: password missing"
        ));
        assert!(wants_password(
            "connection failed: password authentication failed for user \"app\""
        ));
        assert!(wants_password(
            "connection failed: Access denied for user 'root'@'localhost' (using password: NO)"
        ));
        assert!(!wants_password(
            "connection failed: failed to lookup address information"
        ));
        assert!(!wants_password(
            "invalid configuration: remove PWD= from the connection string and use the Password field"
        ));
    }
    /// The commands are shell commands (`printf`, `>&2`, `true`); Windows
    /// runs them with `cmd`, where they mean something else.
    #[cfg(unix)]
    #[test]
    fn password_command_output_and_errors() {
        use tablecli_core::secrecy::ExposeSecret;
        let ok = run_password_command("printf 's3cret\\nignored'").expect("runs");
        assert_eq!(ok.expose_secret(), "s3cret", "first line only");
        let err = run_password_command("echo leaked >&2; exit 3").expect_err("fails");
        assert!(err.contains("failed") && err.contains("leaked"), "{err}");
        assert!(
            run_password_command("true")
                .expect_err("empty")
                .contains("nothing")
        );
    }

    #[test]
    fn interpolates_environment_variables() {
        let env = |n: &str| match n {
            "DB_HOST" => Some("db.internal".to_owned()),
            "USER" => Some("me".to_owned()),
            _ => None,
        };
        assert_eq!(
            super::interpolate("${env:DB_HOST}:5432", env).as_deref(),
            Ok("db.internal:5432")
        );
        assert_eq!(super::interpolate("${USER}@x", env).as_deref(), Ok("me@x"));
        assert_eq!(
            super::interpolate("cost $${x}", env).as_deref(),
            Ok("cost ${x}")
        );
        assert_eq!(super::interpolate("plain", env).as_deref(), Ok("plain"));
        assert!(
            super::interpolate("${MISSING}", env)
                .expect_err("unset")
                .contains("MISSING")
        );
        assert!(super::interpolate("${OPEN", env).is_err());
    }

    /// A data file's startup SQL runs once connected, in a tab named after
    /// the view (SQLite stands in for DuckDB here).
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn startup_sql_runs_in_its_own_tab() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.startup = Some((
            "CREATE VIEW sales AS SELECT 1 AS n;\nSELECT * FROM sales;".into(),
            "sales".into(),
        ));
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target("sqlite::memory:").expect("target");
        app.init_connections(Some(super::StartTarget::Adhoc(adapter, parsed)));
        crate::test_support::settle(&mut app, &mut rx).await;
        assert_eq!(app.tabs.len(), 1, "the blank tab is reused");
        assert_eq!(app.tabs[app.tab].name, "sales");
        assert_eq!(
            app.tabs[app.tab].results().row_count(),
            1,
            "{:?}",
            app.status
        );
        assert!(app.startup.is_none());
    }

    /// Started read-only on a data file, the view tablecli creates to open
    /// it isn't refused by the read-only check: the file's rows show. The
    /// user's own statements, that view's text included, still are.
    #[cfg(feature = "duckdb-plugin")]
    #[tokio::test]
    async fn read_only_opens_a_data_file() {
        static DUCKDB: tablecli_duckdb::DuckDbAdapter = tablecli_duckdb::DuckDbAdapter;
        let dir = std::env::temp_dir().join(format!("tablecli-ro-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let csv = dir.join("s.csv");
        std::fs::write(&csv, "a,b\n1,x\n2,y\n").expect("csv");
        let (startup, name) = crate::registry::data_file_view(csv.to_str().expect("UTF-8 path"))
            .expect("a data file");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.read_only = true;
        app.startup = Some((startup.clone(), name));
        let parsed = tablecli_core::Adapter::parse_target(&DUCKDB, "duckdb:").expect("target");
        app.init_connections(Some(super::StartTarget::Adhoc(&DUCKDB, parsed)));
        crate::test_support::pump_until(&mut app, &mut rx, "the startup run", |a| {
            a.startup.is_none() && a.active.is_some() && a.tabs[a.tab].running.is_none()
        })
        .await;
        assert_eq!(
            app.tabs[app.tab].results().row_count(),
            2,
            "{:?}",
            app.status
        );
        // The user's writes are refused, the view's own text too.
        let create_view = startup
            .lines()
            .next()
            .expect("a first line")
            .trim_end_matches(';');
        for sql in ["create table c as select 1", create_view] {
            app.run(vec![sql.to_owned()]);
            assert!(
                matches!(&app.status, Some(crate::app::Outcome::Error(e)) if e.starts_with("Not run: read-only")),
                "{sql}: {:?}",
                app.status
            );
            assert!(app.tabs[app.tab].running.is_none());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A test Postgres (`crate::testdb`): another database on the server
    /// opens from the "Other databases" folder as its own connection.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn opens_another_database_of_the_server() {
        use crate::test_support::settle;
        let Some((db, conn)) = crate::testdb::postgres().await else {
            return;
        };
        let name = format!("tablecli_other_{}", std::process::id());
        for sql in [
            format!("DROP DATABASE IF EXISTS {name}"),
            format!("CREATE DATABASE {name}"),
        ] {
            let (sink, _rx) = tablecli_core::RowSink::channel(None);
            conn.execute(&sql, sink).await.expect(&sql);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let adapter = crate::registry::by_id("postgres").expect("pg");
        let parsed = adapter.parse_target(&db.url).expect("url");
        app.init_connections(Some(super::StartTarget::Adhoc(adapter, parsed)));
        settle(&mut app, &mut rx).await;
        app.dismiss_overlays();
        // Find the folder, expand it, select the new database.
        app.catalog.first();
        let mut found = false;
        for _ in 0..200 {
            let Some(sel) = app.catalog.selection() else {
                break;
            };
            if sel.name == tablecli_core::OTHER_DATABASES
                && let Some(r) = app.catalog.expand()
            {
                app.spawn_load(r);
                settle(&mut app, &mut rx).await;
            }
            if sel.name == name {
                found = true;
                break;
            }
            app.catalog.move_by(1);
        }
        assert!(found, "the database is listed");
        assert!(app.open_other_database());
        settle(&mut app, &mut rx).await;
        let id = app.active.expect("selected");
        let s = &app.sessions[id];
        assert!(s.label.ends_with(&format!(" › {name}")), "{}", s.label);
        assert!(s.conn.is_some(), "connected: {:?}", app.status);
        // Opening it again selects the same session.
        let before = app.sessions.len();
        app.catalog.select_session(id);
        drop(conn);
        assert_eq!(app.sessions.len(), before);
    }
}
