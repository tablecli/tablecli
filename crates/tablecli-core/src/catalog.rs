//! Lazily-loaded data catalog.
//!
//! The catalog is a tree whose nodes are addressed by an [`ObjectPath`]: a list
//! of `(kind, name)` segments from the root. The UI asks a connection for the
//! children of a path when a node expands. Paths are stable, so expanded state
//! survives refreshes, and adapters can pattern-match on them.

use std::fmt;

/// Folder holding a server's other databases (Postgres): opening one
/// connects to it with the same settings.
pub const OTHER_DATABASES: &str = "Other databases";

/// The row the application puts first under a connection whose adapter
/// has a dashboard ([`crate::Capabilities::dashboard`]), as an
/// [`ObjectKind::Other`] entry: opening it opens the dashboard. An
/// adapter's own first-level entries don't use this name with that kind.
pub const DASHBOARD: &str = "Dashboard";

/// The row the application puts under a connection whose adapter can draw
/// an entity-relationship diagram ([`crate::Capabilities::diagram`]),
/// after the Dashboard row, as an [`ObjectKind::Other`] entry: opening it
/// draws the connection's tables and their foreign keys. An adapter's own
/// first-level entries don't use this name with that kind.
pub const DIAGRAM: &str = "Diagram";

/// What a catalog node represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKind {
    /// A database / catalog (SQLite attached database, DuckDB catalog, MySQL schema).
    Database,
    /// A schema / namespace.
    Schema,
    /// A grouping node created by the adapter (e.g. "Tables", "Indexes").
    Folder,
    /// A base table.
    Table,
    /// A view.
    View,
    /// A materialized view.
    MaterializedView,
    /// A foreign / external table.
    ForeignTable,
    /// A column of a table or view.
    Column,
    /// An index.
    Index,
    /// A function.
    Function,
    /// A stored procedure.
    Procedure,
    /// A sequence.
    Sequence,
    /// A trigger.
    Trigger,
    /// A collection in a non-relational store (DynamoDB table, Mongo collection).
    Collection,
    /// A dictionary (ClickHouse): keys and values loaded from a source and
    /// kept in memory, read with `SELECT` like a table.
    Dictionary,
    /// A data file read in place (CSV, Parquet, JSON…): its entry's name is
    /// its full location, which becomes a string literal in SQL
    /// (`FROM 's3://bucket/sales.parquet'`), and its label the file name.
    File,
    /// Anything else.
    Other,
}

impl ObjectKind {
    /// Every kind, with its name in text (saved state, the plugin protocol).
    const NAMES: [(ObjectKind, &'static str); 17] = [
        (Self::Database, "database"),
        (Self::Schema, "schema"),
        (Self::Folder, "folder"),
        (Self::Table, "table"),
        (Self::View, "view"),
        (Self::MaterializedView, "materialized_view"),
        (Self::ForeignTable, "foreign_table"),
        (Self::Column, "column"),
        (Self::Index, "index"),
        (Self::Function, "function"),
        (Self::Procedure, "procedure"),
        (Self::Sequence, "sequence"),
        (Self::Trigger, "trigger"),
        (Self::Collection, "collection"),
        (Self::Dictionary, "dictionary"),
        (Self::File, "file"),
        (Self::Other, "other"),
    ];

    /// The kind's name in text, stable across versions: `table`,
    /// `materialized_view`, ….
    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(k, _)| *k == self)
            .map_or("other", |(_, n)| n)
    }

    /// The kind named `name` (see [`ObjectKind::name`]).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(k, _)| *k)
    }

    /// Short label shown next to the node name (e.g. a column's type).
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Database => "db",
            Self::Schema => "sch",
            Self::Folder => "",
            Self::Table => "t",
            Self::View => "v",
            Self::MaterializedView => "mv",
            Self::ForeignTable => "ft",
            Self::Column => "col",
            Self::Index => "idx",
            Self::Function => "fn",
            Self::Procedure => "proc",
            Self::Sequence => "seq",
            Self::Trigger => "trg",
            Self::Collection => "coll",
            Self::Dictionary => "dict",
            Self::File => "file",
            Self::Other => "",
        }
    }

    /// `true` for objects whose rows can be previewed with a `SELECT`.
    pub fn is_relation(self) -> bool {
        matches!(
            self,
            Self::Table
                | Self::View
                | Self::MaterializedView
                | Self::ForeignTable
                | Self::Collection
                | Self::Dictionary
                | Self::File
        )
    }
}

/// One step in an [`ObjectPath`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathSegment {
    /// Kind of the object at this step.
    pub kind: ObjectKind,
    /// Its name, unquoted.
    pub name: String,
}

/// Address of a catalog node. The empty path is the connection root.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectPath(Vec<PathSegment>);

impl ObjectPath {
    /// The root path.
    pub const fn root() -> Self {
        Self(Vec::new())
    }

    /// Returns a new path with one more segment.
    #[must_use]
    pub fn child(&self, kind: ObjectKind, name: impl Into<String>) -> Self {
        let mut segments = self.0.clone();
        segments.push(PathSegment {
            kind,
            name: name.into(),
        });
        Self(segments)
    }

    /// The segments, root first.
    pub fn segments(&self) -> &[PathSegment] {
        &self.0
    }

    /// The last segment, if any.
    pub fn last(&self) -> Option<&PathSegment> {
        self.0.last()
    }

    /// `true` for the root path.
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// Name of the nearest segment of `kind`, searching from the end.
    pub fn find(&self, kind: ObjectKind) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|s| s.kind == kind)
            .map(|s| s.name.as_str())
    }

    /// Name of the nearest relation (table, view, ...) segment.
    pub fn relation(&self) -> Option<&PathSegment> {
        self.0.iter().rev().find(|s| s.kind.is_relation())
    }
}

impl fmt::Display for ObjectPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, s) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            f.write_str(&s.name)?;
        }
        Ok(())
    }
}

/// A node returned by [`crate::Connection::children`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    /// Path segment name, unquoted; also the display name unless `label`
    /// says otherwise.
    pub name: String,
    /// What the catalog shows instead of `name` (a file's name when `name`
    /// is its full location).
    pub label: Option<String>,
    /// Object kind.
    pub kind: ObjectKind,
    /// Extra dimmed detail, e.g. a column's type (`integer not null`).
    pub detail: Option<String>,
    /// Whether the node can be expanded.
    pub has_children: bool,
    /// Whether the catalog opens the node when its parent first loads: the
    /// database a connection was made to, among the server's others.
    pub open: bool,
}

impl CatalogEntry {
    /// An expandable node.
    pub fn branch(kind: ObjectKind, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: None,
            kind,
            detail: None,
            has_children: true,
            open: false,
        }
    }

    /// A leaf node.
    pub fn leaf(kind: ObjectKind, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: None,
            kind,
            detail: None,
            has_children: false,
            open: false,
        }
    }

    /// Sets what the catalog shows instead of the name.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Marks the node to be opened when its parent first loads
    /// ([`CatalogEntry::open`]).
    #[must_use]
    pub fn opened(mut self) -> Self {
        self.open = true;
        self
    }

    /// What the catalog shows: the label, else the name.
    pub fn display(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    /// Adds a detail string.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        let d = detail.into();
        self.detail = (!d.is_empty()).then_some(d);
        self
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn kind_names_are_unique_and_read_back() {
        let mut seen = std::collections::BTreeSet::new();
        for (kind, name) in ObjectKind::NAMES {
            assert_eq!(kind.name(), name);
            assert_eq!(ObjectKind::from_name(name), Some(kind));
            assert!(seen.insert(name), "{name} twice");
        }
        assert_eq!(ObjectKind::from_name("galaxy"), None);
        assert_eq!(ObjectKind::MaterializedView.name(), "materialized_view");
    }

    use super::*;

    #[test]
    fn paths_compose() {
        let p = ObjectPath::root()
            .child(ObjectKind::Database, "main")
            .child(ObjectKind::Table, "users")
            .child(ObjectKind::Column, "id");
        assert_eq!(p.to_string(), "main.users.id");
        assert_eq!(p.find(ObjectKind::Database), Some("main"));
        assert_eq!(p.relation().map(|s| s.name.as_str()), Some("users"));
        assert!(!p.is_root());
    }
}
