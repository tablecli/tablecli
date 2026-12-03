//! Rows the application puts first under a connection in the catalog, for
//! what it offers there rather than an object of the database: the
//! connection's **Dashboard** (milestone 28) and its **Diagram**
//! (milestone 30). Each is an [`ObjectKind::Other`] leaf named by a core
//! constant, opened like a table (`Enter`, a double-click) and left out
//! of autocomplete; an adapter's own first-level entries don't use those
//! names with that kind.

use tablecli_core::{AdapterInfo, CatalogEntry, ObjectKind, ObjectPath};

use crate::app::App;

/// One of the application's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppRow {
    Dashboard,
    Diagram,
}

impl AppRow {
    fn name(self) -> &'static str {
        match self {
            Self::Dashboard => tablecli_core::DASHBOARD,
            Self::Diagram => tablecli_core::DIAGRAM,
        }
    }
}

/// Which of the application's rows `path` is, if one.
pub(crate) fn app_row(path: &ObjectPath) -> Option<AppRow> {
    let [s] = path.segments() else {
        return None;
    };
    if s.kind != ObjectKind::Other {
        return None;
    }
    [AppRow::Dashboard, AppRow::Diagram]
        .into_iter()
        .find(|r| r.name() == s.name)
}

/// `entries` (a connection's level at `path`) with the application's rows
/// first, at the connection's own level: the Dashboard row for an adapter
/// with a dashboard, then the Diagram row for one that draws diagrams
/// ([`crate::erd::draws`]).
pub(crate) fn with_app_rows(
    info: Option<&AdapterInfo>,
    path: &ObjectPath,
    mut entries: Vec<CatalogEntry>,
) -> Vec<CatalogEntry> {
    let Some(info) = info.filter(|_| path.is_root()) else {
        return entries;
    };
    let rows = [
        (AppRow::Dashboard, info.capabilities.dashboard.exists()),
        (AppRow::Diagram, crate::erd::draws(info)),
    ];
    let first: Vec<CatalogEntry> = rows
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(row, _)| CatalogEntry::leaf(ObjectKind::Other, row.name()))
        .collect();
    entries.splice(0..0, first);
    entries
}

impl App {
    /// When the catalog's selection is one of the application's rows,
    /// opens what it stands for. Returns whether it was one.
    pub(crate) fn open_app_row(&mut self) -> bool {
        let Some(sel) = self.catalog.selection() else {
            return false;
        };
        match app_row(&sel.path) {
            Some(AppRow::Dashboard) => self.open_dashboard_for(sel.session),
            Some(AppRow::Diagram) => self.open_connection_diagram(sel.session),
            None => return false,
        }
        true
    }

    /// `with_app_rows` for `session`'s adapter.
    pub(crate) fn with_app_rows(
        &self,
        session: crate::ui::catalog::SessionId,
        path: &ObjectPath,
        entries: Vec<CatalogEntry>,
    ) -> Vec<CatalogEntry> {
        let info = self.sessions.get(session).map(|s| s.adapter.info());
        with_app_rows(info, path, entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_known_by_kind_and_name_at_the_top_only() {
        let row = |name: &str| ObjectPath::root().child(ObjectKind::Other, name);
        assert_eq!(app_row(&row("Dashboard")), Some(AppRow::Dashboard));
        assert_eq!(app_row(&row("Diagram")), Some(AppRow::Diagram));
        assert_eq!(app_row(&row("Other")), None);
        // A table named Diagram, or the row's name deeper down: not ours.
        let table = ObjectPath::root().child(ObjectKind::Table, "Diagram");
        assert_eq!(app_row(&table), None);
        let deeper = ObjectPath::root()
            .child(ObjectKind::Schema, "s")
            .child(ObjectKind::Other, "Diagram");
        assert_eq!(app_row(&deeper), None);
    }

    #[test]
    fn the_diagram_row_follows_the_dashboard_where_the_adapter_draws() {
        use tablecli_core::{Capabilities, DashboardSupport, Dialect};
        let info = |dashboard: bool, diagram: bool| AdapterInfo {
            id: "x",
            name: "X",
            dialect: Dialect::Ansi,
            capabilities: Capabilities {
                dashboard: if dashboard {
                    DashboardSupport::SameConnection
                } else {
                    DashboardSupport::None
                },
                diagram,
                ..Capabilities::default()
            },
            url_schemes: &[],
            file_extensions: &[],
        };
        let names = |info: &AdapterInfo, path: &ObjectPath| -> Vec<String> {
            let entries = vec![CatalogEntry::leaf(ObjectKind::Schema, "main")];
            with_app_rows(Some(info), path, entries)
                .into_iter()
                .map(|e| e.name)
                .collect()
        };
        let root = ObjectPath::root();
        assert_eq!(
            names(&info(true, true), &root),
            ["Dashboard", "Diagram", "main"]
        );
        assert_eq!(names(&info(false, true), &root), ["Diagram", "main"]);
        assert_eq!(names(&info(true, false), &root), ["Dashboard", "main"]);
        assert_eq!(names(&info(false, false), &root), ["main"]);
        // Only at the connection's own level.
        let below = root.child(ObjectKind::Schema, "main");
        assert_eq!(names(&info(true, true), &below), ["main"]);
        // Sources without keys to read have none.
        #[cfg(feature = "dynamodb")]
        assert!(!crate::erd::draws(
            crate::registry::by_id("dynamodb").expect("built in").info()
        ));
        #[cfg(feature = "sqlite")]
        assert!(crate::erd::draws(
            crate::registry::by_id("sqlite").expect("built in").info()
        ));
    }
}
