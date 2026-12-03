//! The catalog cached on disk per connection: a node's children are shown
//! from `state.db` the first time it opens in a run (a big schema appears
//! at once, even before the connection is up), then listed from the
//! database in the background; the tree changes only if the listing does.
//! Refreshing (`r`) always asks the database.

use tablecli_core::{CatalogEntry, ObjectPath};

use crate::app::App;
use crate::ui::catalog::{LoadRequest, SessionId};

impl App {
    /// Shows the cached children of `request`'s node, if it has any and
    /// this is its first load in this run. Returns the loads that follow
    /// (expanded children), to start too.
    pub(crate) fn serve_cached(&mut self, request: &LoadRequest) -> Vec<LoadRequest> {
        let key = (request.session, request.path.clone());
        if self.catalog_cached.contains_key(&key) {
            return Vec::new();
        }
        let cached = self.read_cache(request.session, &request.path);
        self.catalog_cached
            .insert(key, cached.as_ref().map(|(json, _)| json.clone()));
        let support = self
            .sessions
            .get(request.session)
            .map(|s| s.adapter.info().capabilities.dashboard)
            .unwrap_or_default();
        match cached {
            Some((_, entries)) => self.catalog.loaded(
                request.session,
                &request.path,
                Ok(crate::dashboard::with_catalog_row(
                    support,
                    &request.path,
                    entries,
                )),
            ),
            None => Vec::new(),
        }
    }

    /// Whether `entries` (fresh from the database) are what the tree shows
    /// from the cache already; caches them otherwise.
    pub(crate) fn unchanged_since_cache(
        &mut self,
        session: SessionId,
        path: &ObjectPath,
        entries: &[CatalogEntry],
    ) -> bool {
        let json = tablecli_plugin::entries_to_json(entries).to_string();
        let key = (session, path.clone());
        self.catalog_fresh.insert(key.clone());
        if self.catalog_cached.get(&key) == Some(&Some(json.clone())) {
            return true;
        }
        if let (Some(conn), Some(db)) = (self.session_key(session), &self.state) {
            let path_json = tablecli_plugin::path_to_json(path).to_string();
            if let Err(e) = db.set_catalog_cache(&conn, &path_json, &json) {
                tracing::debug!(%e, "catalog cache not written");
            }
        }
        self.catalog_cached.insert(key, Some(json));
        false
    }

    /// Nodes under `path` shown from the cache and not listed by the
    /// database yet: after an unchanged listing of `path` (which loads no
    /// children), they are listed next.
    pub(crate) fn cached_children(
        &self,
        session: SessionId,
        path: &ObjectPath,
    ) -> Vec<LoadRequest> {
        let depth = path.segments().len();
        self.catalog_cached
            .iter()
            .filter(|((s, p), cached)| {
                *s == session
                    && cached.is_some()
                    && p.segments().len() == depth + 1
                    && p.segments().starts_with(path.segments())
                    && !self.catalog_fresh.contains(&(*s, p.clone()))
            })
            .map(|((s, p), _)| LoadRequest {
                session: *s,
                path: p.clone(),
            })
            .collect()
    }

    fn read_cache(
        &self,
        session: SessionId,
        path: &ObjectPath,
    ) -> Option<(String, Vec<CatalogEntry>)> {
        let conn = self.session_key(session)?;
        let path_json = tablecli_plugin::path_to_json(path).to_string();
        let json = self
            .state
            .as_ref()?
            .catalog_cache(&conn, &path_json)
            .ok()??;
        let entries =
            tablecli_plugin::entries_from_json(&serde_json::from_str(&json).ok()?).ok()?;
        Some((json, entries))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use tablecli_core::{ConnectConfig, RowSink};

    use crate::app::{App, Msg};
    use crate::test_support::settle;

    fn app() -> (App, tokio::sync::mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        (app, rx)
    }

    fn names(app: &App) -> Vec<String> {
        app.catalog
            .names(0)
            .into_iter()
            .map(|(_, n, _)| n.to_owned())
            .collect()
    }

    /// The listing is cached; the next run shows it, then the fresh one.
    #[tokio::test]
    async fn catalog_is_cached_and_refreshed() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-catcache-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("c.db").display().to_string();
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        let parsed = adapter.parse_target(&file).expect("target");
        let mut values = parsed.values.clone();
        values.insert("create".into(), "true".into());
        let conn = adapter
            .connect(
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config"),
            )
            .await
            .expect("connect");
        let (sink, _rx) = RowSink::channel(None);
        conn.execute("create table first_table(a int)", sink)
            .await
            .expect("create");

        // First run: the database is listed and cached.
        let (mut one, mut rx1) = app();
        one.state = Some(tablecli_store::StateDb::in_memory().expect("db"));
        one.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter,
            adapter.parse_target(&file).expect("target"),
        )));
        settle(&mut one, &mut rx1).await;
        one.catalog.first();
        if let Some(r) = one.catalog.expand() {
            one.spawn_load(r);
        }
        settle(&mut one, &mut rx1).await;
        assert!(
            names(&one).contains(&"first_table".to_owned()),
            "{:?}",
            names(&one)
        );

        // Meanwhile the database changes.
        let (sink, _rx) = RowSink::channel(None);
        conn.execute("create table second_table(a int)", sink)
            .await
            .expect("create");

        // Second run, same state: the cached tree first, then the fresh one.
        let (mut two, mut rx2) = app();
        two.state = one.state.take();
        two.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        // Before the connection is even up.
        let root = tablecli_core::ObjectPath::root();
        for path in [
            root.clone(),
            root.child(tablecli_core::ObjectKind::Database, "main"),
        ] {
            two.spawn_load(crate::ui::catalog::LoadRequest { session: 0, path });
        }
        let before = names(&two);
        assert!(
            before.contains(&"first_table".to_owned()),
            "cached: {before:?}"
        );
        assert!(
            !before.contains(&"second_table".to_owned()),
            "not listed yet: {before:?}"
        );
        settle(&mut two, &mut rx2).await;
        assert!(
            names(&two).contains(&"second_table".to_owned()),
            "fresh listing: {:?}",
            names(&two)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
