//! Catalog search: `/` in the catalog finds a table, view, schema or other
//! object by name (fuzzy, see `fuzzy.rs`) across every connected session;
//! Enter jumps to it, expanding its parents. Opening the search also loads
//! the schemas not loaded yet, and the list grows as they arrive.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Focus, Overlay};
use crate::ui::catalog::Found;

/// Hits listed at most.
const MAX_HITS: usize = 200;

/// The objects matching `query`, best first; relations before other kinds
/// that score the same.
fn hits(query: &str, all: Vec<Found>) -> Vec<Found> {
    let mut scored: Vec<(i64, usize, Found)> = all
        .into_iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let s = crate::fuzzy::score(query, &f.name)?;
            Some((s + i64::from(f.kind.is_relation()), i, f))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(MAX_HITS)
        .map(|(_, _, f)| f)
        .collect()
}

impl App {
    /// `/` in the catalog.
    pub(crate) fn open_catalog_search(&mut self) {
        // Know every schema's tables, not just the expanded ones.
        let connected: Vec<_> = self
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, s)| s.conn.is_some())
            .map(|(id, _)| id)
            .collect();
        for id in connected {
            for request in self.catalog.prefetch(id, usize::MAX) {
                self.spawn_load(request);
            }
        }
        self.push_overlay(Overlay::CatalogSearch {
            query: String::new(),
            hits: Vec::new(),
            selected: 0,
        });
        self.refresh_catalog_search();
    }

    /// Recomputes the hits (after typing, or when more of the catalog loads).
    pub(crate) fn refresh_catalog_search(&mut self) {
        let all = self.catalog.searchable();
        if let Some(Overlay::CatalogSearch {
            query,
            hits: shown,
            selected,
        }) = &mut self.overlay
        {
            let keep = shown.get(*selected).cloned();
            *shown = hits(query, all);
            // Keep the selection on the same object while results grow.
            *selected = keep
                .and_then(|k| shown.iter().position(|h| *h == k))
                .unwrap_or(0);
        }
    }

    pub(crate) fn on_catalog_search_key(&mut self, key: KeyEvent) {
        let Some(Overlay::CatalogSearch {
            query,
            hits,
            selected,
        }) = &mut self.overlay
        else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.close_overlay(),
            KeyCode::Down => *selected = (*selected + 1).min(hits.len().saturating_sub(1)),
            KeyCode::Char('n') if ctrl => {
                *selected = (*selected + 1).min(hits.len().saturating_sub(1));
            }
            KeyCode::Up => *selected = selected.saturating_sub(1),
            KeyCode::Char('p') if ctrl => *selected = selected.saturating_sub(1),
            KeyCode::Enter => {
                let Some(hit) = hits.get(*selected).cloned() else {
                    return;
                };
                self.dismiss_overlays();
                self.show_catalog = true;
                self.catalog.reveal(hit.session, &hit.path);
                self.set_focus(Focus::Catalog);
            }
            _ => {
                *selected = 0;
                if crate::keys::edit_line(query, &key) {
                    self.refresh_catalog_search();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tablecli_core::{ConnectConfig, RowSink};

    use crate::app::{App, Focus, Overlay};

    /// Real SQLite with an attached database: `/` finds a table in the
    /// database that was never expanded, Enter selects it in the tree.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn finds_a_table_in_an_unexpanded_database() {
        let dir = std::env::temp_dir().join(format!(
            "tablecli-search-{}-{}",
            std::process::id(),
            tablecli_store::new_profile_id()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let main = dir.join("main.db");
        let other = dir.join("other.db");
        let adapter = crate::registry::by_id("sqlite").expect("sqlite");
        for (path, sql) in [
            (&main, "create table customers(id integer)"),
            (&other, "create table order_items(id integer)"),
        ] {
            let parsed = adapter
                .parse_target(&path.display().to_string())
                .expect("target");
            let mut values = parsed.values;
            values.insert("create".into(), "true".into());
            let config =
                ConnectConfig::new(adapter.options(), values, Default::default()).expect("config");
            let conn = adapter.connect(config).await.expect("connect");
            let (sink, _rx) = RowSink::channel(None);
            conn.execute(sql, sink).await.expect(sql);
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        let pump = async |app: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<_>| {
            while let Ok(Some(msg)) =
                tokio::time::timeout(std::time::Duration::from_millis(300), rx.recv()).await
            {
                app.on_msg(msg);
            }
        };
        let parsed = adapter
            .parse_target(&main.display().to_string())
            .expect("target");
        app.init_connections(Some(crate::connections::StartTarget::Adhoc(
            adapter, parsed,
        )));
        pump(&mut app, &mut rx).await;
        app.dismiss_overlays();
        app.attach(&other.display().to_string(), "other");
        pump(&mut app, &mut rx).await;
        app.set_focus(Focus::Catalog);
        let key = |app: &mut App, code: KeyCode| {
            app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        };
        key(&mut app, KeyCode::Char('/'));
        assert!(
            matches!(app.overlay, Some(Overlay::CatalogSearch { .. })),
            "{:?}",
            app.overlay
        );
        pump(&mut app, &mut rx).await;
        for c in "oitems".chars() {
            key(&mut app, KeyCode::Char(c));
        }
        let Some(Overlay::CatalogSearch { hits, .. }) = &app.overlay else {
            panic!("search open");
        };
        assert_eq!(hits.first().map(|h| h.name.as_str()), Some("order_items"));
        assert!(hits[0].place.ends_with("other"), "{}", hits[0].place);
        key(&mut app, KeyCode::Enter);
        assert!(app.overlay.is_none());
        let sel = app.catalog.selection().expect("selected");
        assert_eq!(sel.name, "order_items");
        assert_eq!(app.focus, Focus::Catalog);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
