//! Catalog pane: a lazily-loaded tree.
//!
//! The tree is a pure state machine. Operations that need data return
//! [`LoadRequest`]s; the app runs them in the background and feeds results back
//! through [`Catalog::loaded`]. Expanded paths are remembered so a refresh
//! re-opens what the user had open.

use std::collections::HashSet;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use tablecli_core::{CatalogEntry, ObjectKind, ObjectPath};
use unicode_width::UnicodeWidthStr;

use super::theme::Theme;

/// Identifies a session (open connection) in the app.
pub(crate) type SessionId = usize;

/// "Load the children of this node."
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadRequest {
    pub(crate) session: SessionId,
    pub(crate) path: ObjectPath,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Load {
    NotLoaded,
    Loading,
    Loaded,
    Failed(String),
}

#[derive(Debug)]
struct Node {
    session: SessionId,
    path: ObjectPath,
    /// `None` for a session root.
    entry: Option<CatalogEntry>,
    label: String,
    detail: Option<String>,
    depth: u16,
    expanded: bool,
    load: Load,
    children: Vec<usize>,
}

impl Node {
    fn expandable(&self) -> bool {
        self.entry.as_ref().is_none_or(|e| e.has_children)
    }
}

/// Where a click on a catalog row landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CatalogClick {
    /// The row's `▶`/`▼`: toggles it.
    Arrow,
    /// Anywhere else on the row: selects it.
    Row,
}

/// An object found by catalog search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) session: SessionId,
    pub(crate) path: ObjectPath,
    pub(crate) kind: ObjectKind,
    pub(crate) name: String,
    /// Where it is: connection › database › schema.
    pub(crate) place: String,
}

/// What the selected node is, for actions like preview and insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) session: SessionId,
    pub(crate) path: ObjectPath,
    pub(crate) kind: Option<ObjectKind>,
    pub(crate) name: String,
}

#[derive(Debug, Default)]
pub(crate) struct Catalog {
    nodes: Vec<Node>,
    roots: Vec<usize>,
    /// Flattened visible nodes, rebuilt after every structural change.
    visible: Vec<usize>,
    selected: usize,
    offset: usize,
    page: usize,
    expanded: HashSet<(SessionId, ObjectPath)>,
    /// Nodes whose children have loaded since the session connected: an
    /// entry marked open ([`tablecli_core::CatalogEntry::open`]) opens on
    /// the first load only, so a refresh keeps what the user closed.
    loaded_once: HashSet<(SessionId, ObjectPath)>,
    /// Where the tree was last drawn, for mouse hit-testing.
    area: Rect,
}

impl Catalog {
    /// Adds a session root, expanded, and returns the load for its children.
    /// Adds a session root. When `expand` is set it starts expanded and the
    /// load for its children is returned; otherwise it waits collapsed (a saved
    /// connection that connects on first expand).
    pub(crate) fn add_session(
        &mut self,
        session: SessionId,
        label: String,
        detail: String,
        expand: bool,
    ) -> Option<LoadRequest> {
        let idx = self.nodes.len();
        self.nodes.push(Node {
            session,
            path: ObjectPath::root(),
            entry: None,
            label,
            detail: Some(detail),
            depth: 0,
            expanded: expand,
            load: if expand {
                Load::Loading
            } else {
                Load::NotLoaded
            },
            children: Vec::new(),
        });
        self.roots.push(idx);
        self.rebuild();
        expand.then(|| {
            self.expanded.insert((session, ObjectPath::root()));
            LoadRequest {
                session,
                path: ObjectPath::root(),
            }
        })
    }

    /// Selects the root of `session`.
    pub(crate) fn select_session(&mut self, session: SessionId) {
        if let Some(pos) = self
            .visible
            .iter()
            .position(|&i| self.nodes[i].session == session && self.nodes[i].path.is_root())
        {
            self.selected = pos;
        }
    }

    /// Updates a session root's label and detail.
    pub(crate) fn rename_session(&mut self, session: SessionId, label: String, detail: String) {
        for &r in &self.roots {
            if self.nodes[r].session == session {
                self.nodes[r].label = label.clone();
                self.nodes[r].detail = Some(detail.clone());
            }
        }
    }

    /// Collapses a session root and forgets its children (after disconnect or
    /// when its settings changed).
    pub(crate) fn reset_session(&mut self, session: SessionId) {
        for &r in &self.roots {
            let node = &mut self.nodes[r];
            if node.session == session {
                node.children.clear();
                node.expanded = false;
                node.load = Load::NotLoaded;
            }
        }
        self.expanded.retain(|(s, _)| *s != session);
        self.loaded_once.retain(|(s, _)| *s != session);
        self.compact();
    }

    /// Removes a session root entirely.
    pub(crate) fn remove_session(&mut self, session: SessionId) {
        self.roots.retain(|&r| self.nodes[r].session != session);
        self.expanded.retain(|(s, _)| *s != session);
        self.loaded_once.retain(|(s, _)| *s != session);
        self.compact();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    fn find(&self, session: SessionId, path: &ObjectPath) -> Option<usize> {
        // Unreachable nodes are compacted away whenever children are replaced,
        // so the first match is the live node.
        self.nodes
            .iter()
            .position(|n| n.session == session && &n.path == path)
    }

    /// Applies loaded children. Returns follow-up loads for children the user
    /// had expanded before (e.g. after a refresh).
    pub(crate) fn loaded(
        &mut self,
        session: SessionId,
        path: &ObjectPath,
        result: Result<Vec<CatalogEntry>, String>,
    ) -> Vec<LoadRequest> {
        let Some(idx) = self.find(session, path) else {
            return Vec::new();
        };
        let mut follow_up = Vec::new();
        match result {
            Ok(entries) => {
                let depth = self.nodes[idx].depth + 1;
                // The first load (not a refresh): entries the adapter marks
                // open are opened, once; later the user's choice stands.
                let first = self.loaded_once.insert((session, path.clone()));
                let mut children = Vec::with_capacity(entries.len());
                for entry in entries {
                    let child_path = path.child(entry.kind, entry.name.clone());
                    if first && entry.open && entry.has_children {
                        self.expanded.insert((session, child_path.clone()));
                    }
                    let reopen = entry.has_children
                        && self.expanded.contains(&(session, child_path.clone()));
                    if reopen {
                        follow_up.push(LoadRequest {
                            session,
                            path: child_path.clone(),
                        });
                    }
                    children.push(self.nodes.len());
                    self.nodes.push(Node {
                        session,
                        path: child_path,
                        label: entry.display().to_owned(),
                        detail: entry.detail.clone(),
                        entry: Some(entry),
                        depth,
                        expanded: reopen,
                        load: if reopen {
                            Load::Loading
                        } else {
                            Load::NotLoaded
                        },
                        children: Vec::new(),
                    });
                }
                let node = &mut self.nodes[idx];
                let replaced = !node.children.is_empty();
                node.children = children;
                node.load = Load::Loaded;
                if replaced {
                    // A second load for the same node (e.g. double refresh).
                    self.compact();
                }
            }
            Err(e) => {
                let node = &mut self.nodes[idx];
                let replaced = !node.children.is_empty();
                node.children.clear();
                node.load = Load::Failed(e);
                if replaced {
                    self.compact();
                }
            }
        }
        self.rebuild();
        follow_up
    }

    /// Expands the selected node, or moves into it if already expanded.
    pub(crate) fn expand(&mut self) -> Option<LoadRequest> {
        let idx = *self.visible.get(self.selected)?;
        let node = &mut self.nodes[idx];
        if !node.expandable() {
            return None;
        }
        if node.expanded {
            if !node.children.is_empty() {
                self.selected += 1;
            }
            return None;
        }
        node.expanded = true;
        self.expanded.insert((node.session, node.path.clone()));
        let request = matches!(node.load, Load::NotLoaded | Load::Failed(_)).then(|| {
            node.load = Load::Loading;
            LoadRequest {
                session: node.session,
                path: node.path.clone(),
            }
        });
        self.rebuild();
        request
    }

    /// Collapses the selected node, or moves to its parent.
    pub(crate) fn collapse(&mut self) {
        let Some(&idx) = self.visible.get(self.selected) else {
            return;
        };
        let node = &mut self.nodes[idx];
        if node.expanded {
            node.expanded = false;
            self.expanded.remove(&(node.session, node.path.clone()));
            self.rebuild();
            return;
        }
        let depth = node.depth;
        if depth == 0 {
            return;
        }
        // Parent = nearest previous visible node with a smaller depth.
        if let Some(parent) = (0..self.selected)
            .rev()
            .find(|&i| self.nodes[self.visible[i]].depth < depth)
        {
            self.selected = parent;
        }
    }

    /// Toggles the selected node.
    pub(crate) fn toggle(&mut self) -> Option<LoadRequest> {
        let idx = *self.visible.get(self.selected)?;
        if self.nodes[idx].expanded {
            self.collapse();
            None
        } else {
            self.expand()
        }
    }

    /// Reloads the selected node's subtree (or its parent's, for a leaf),
    /// keeping expanded paths.
    pub(crate) fn refresh_selected(&mut self) -> Option<LoadRequest> {
        let idx = *self.visible.get(self.selected)?;
        let target = if self.nodes[idx].expandable() {
            idx
        } else {
            // Leaf: refresh its parent.
            let depth = self.nodes[idx].depth;
            let parent_pos = (0..self.selected)
                .rev()
                .find(|&i| self.nodes[self.visible[i]].depth < depth)?;
            self.visible[parent_pos]
        };
        Some(self.reload(target))
    }

    /// Reloads every expanded node of `session` (e.g. after DDL ran).
    pub(crate) fn refresh_session(&mut self, session: SessionId) -> Vec<LoadRequest> {
        let roots: Vec<usize> = self
            .roots
            .iter()
            .copied()
            .filter(|&r| self.nodes[r].session == session)
            .collect();
        roots.into_iter().map(|r| self.reload(r)).collect()
    }

    /// Whether the node at `path` shows loaded children (not loading).
    pub(crate) fn is_loaded(&self, session: SessionId, path: &ObjectPath) -> bool {
        self.find(session, path)
            .is_some_and(|i| self.nodes[i].load == Load::Loaded)
    }

    fn reload(&mut self, idx: usize) -> LoadRequest {
        // Old descendants become unreachable; they are dropped on the next
        // compaction. Catalogs are small, so we keep this simple.
        let node = &mut self.nodes[idx];
        node.children.clear();
        node.expanded = true;
        node.load = Load::Loading;
        self.expanded.insert((node.session, node.path.clone()));
        let request = LoadRequest {
            session: node.session,
            path: node.path.clone(),
        };
        self.compact();
        request
    }

    /// Drops unreachable nodes and fixes indices.
    fn compact(&mut self) {
        let selected_key = self
            .visible
            .get(self.selected)
            .map(|&i| (self.nodes[i].session, self.nodes[i].path.clone()));
        let mut keep = vec![false; self.nodes.len()];
        let mut stack = self.roots.clone();
        while let Some(i) = stack.pop() {
            keep[i] = true;
            stack.extend(self.nodes[i].children.iter().copied());
        }
        let mut remap = vec![usize::MAX; self.nodes.len()];
        let mut next = 0;
        for (old, &k) in keep.iter().enumerate() {
            if k {
                remap[old] = next;
                next += 1;
            }
        }
        let old_nodes = std::mem::take(&mut self.nodes);
        self.nodes = old_nodes
            .into_iter()
            .zip(keep)
            .filter_map(|(n, k)| k.then_some(n))
            .collect();
        for n in &mut self.nodes {
            for c in &mut n.children {
                *c = remap[*c];
            }
        }
        for r in &mut self.roots {
            *r = remap[*r];
        }
        self.rebuild();
        if let Some((session, path)) = selected_key
            && let Some(pos) = self
                .visible
                .iter()
                .position(|&i| self.nodes[i].session == session && self.nodes[i].path == path)
        {
            self.selected = pos;
        }
    }

    fn rebuild(&mut self) {
        self.visible.clear();
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(i) = stack.pop() {
            self.visible.push(i);
            let n = &self.nodes[i];
            if n.expanded {
                stack.extend(n.children.iter().rev().copied());
            }
        }
        self.selected = self.selected.min(self.visible.len().saturating_sub(1));
    }

    pub(crate) fn move_by(&mut self, delta: isize) {
        if self.visible.is_empty() {
            return;
        }
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.visible.len() - 1);
    }

    pub(crate) fn page_down(&mut self) {
        self.move_by(self.page.max(1) as isize);
    }

    pub(crate) fn page_up(&mut self) {
        self.move_by(-(self.page.max(1) as isize));
    }

    pub(crate) fn first(&mut self) {
        self.selected = 0;
    }

    pub(crate) fn last(&mut self) {
        self.selected = self.visible.len().saturating_sub(1);
    }

    /// Names loaded for `session`, for autocomplete: `(kind, name, parent
    /// name)`. Only what has been loaded — the tree stays lazy.
    pub(crate) fn names(&self, session: SessionId) -> Vec<(ObjectKind, &str, Option<&str>)> {
        self.nodes
            .iter()
            .filter(|n| n.session == session)
            .filter_map(|n| {
                let e = n.entry.as_ref()?;
                // Files are named by their location: not identifiers; the
                // application's rows (Dashboard, Diagram) are no objects.
                if crate::catalog_rows::app_row(&n.path).is_some()
                    || matches!(e.kind, ObjectKind::Folder | ObjectKind::File)
                {
                    return None;
                }
                let parent = n
                    .path
                    .segments()
                    .iter()
                    .rev()
                    .nth(1)
                    .filter(|p| p.kind != ObjectKind::Folder)
                    .map(|p| p.name.as_str());
                Some((e.kind, e.name.as_str(), parent))
            })
            .collect()
    }

    /// Every loaded object a search can jump to (not columns or folders),
    /// in tree order.
    pub(crate) fn searchable(&self) -> Vec<Found> {
        let mut out = Vec::new();
        let mut stack: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i];
            stack.extend(n.children.iter().rev().copied());
            let Some(e) = &n.entry else {
                continue;
            };
            if matches!(e.kind, ObjectKind::Column | ObjectKind::Folder) {
                continue;
            }
            let root = self
                .roots
                .iter()
                .map(|&r| &self.nodes[r])
                .find(|r| r.session == n.session)
                .map_or("", |r| r.label.as_str());
            let segments = n.path.segments();
            let mut place = vec![root];
            place.extend(
                segments[..segments.len().saturating_sub(1)]
                    .iter()
                    .filter(|p| p.kind != ObjectKind::Folder)
                    .map(|p| p.name.as_str()),
            );
            out.push(Found {
                session: n.session,
                path: n.path.clone(),
                kind: e.kind,
                name: e.display().to_owned(),
                place: place.join(" › "),
            });
        }
        out
    }

    /// Expands every parent of the node at `path` and selects it; returns
    /// whether it was found.
    pub(crate) fn reveal(&mut self, session: SessionId, path: &ObjectPath) -> bool {
        let Some(target) = self.find(session, path) else {
            return false;
        };
        // Walk down from the root, expanding each ancestor.
        let mut at = self
            .roots
            .iter()
            .copied()
            .find(|&r| self.nodes[r].session == session);
        let segments = path.segments();
        for depth in 0..segments.len() {
            let Some(i) = at else {
                return false;
            };
            self.nodes[i].expanded = true;
            self.expanded.insert((session, self.nodes[i].path.clone()));
            let prefix = &segments[..=depth];
            at = self.nodes[i]
                .children
                .iter()
                .copied()
                .find(|&c| self.nodes[c].path.segments() == prefix);
        }
        self.rebuild();
        if let Some(pos) = self.visible.iter().position(|&i| i == target) {
            self.selected = pos;
        }
        true
    }

    /// Loads (without expanding) databases and schemas of `session` that are
    /// not loaded yet, so their tables are known to autocomplete. System
    /// schemas are skipped; at most `budget` requests.
    pub(crate) fn prefetch(&mut self, session: SessionId, budget: usize) -> Vec<LoadRequest> {
        let mut out = Vec::new();
        for node in self.nodes.iter_mut().filter(|n| n.session == session) {
            if out.len() >= budget {
                break;
            }
            let Some(e) = &node.entry else {
                continue;
            };
            let container = matches!(e.kind, ObjectKind::Database | ObjectKind::Schema);
            let system = e.detail.as_deref() == Some("system");
            if container && !system && node.load == Load::NotLoaded {
                node.load = Load::Loading;
                out.push(LoadRequest {
                    session,
                    path: node.path.clone(),
                });
            }
        }
        out
    }

    /// Loads the children of the first relation or schema of `session`
    /// named `name` (case-insensitive) if not loaded yet — so `users.`
    /// can complete columns.
    pub(crate) fn ensure_children(
        &mut self,
        session: SessionId,
        name: &str,
    ) -> Option<LoadRequest> {
        let idx = self.nodes.iter().position(|n| {
            n.session == session
                && n.entry.as_ref().is_some_and(|e| {
                    (e.kind.is_relation() || e.kind == ObjectKind::Schema)
                        && e.name.eq_ignore_ascii_case(name)
                })
        })?;
        let node = &mut self.nodes[idx];
        if node.load != Load::NotLoaded {
            return None;
        }
        node.load = Load::Loading;
        Some(LoadRequest {
            session,
            path: node.path.clone(),
        })
    }

    /// The loaded children of the node at `path` of `session`, and a load
    /// for them when the node is in the tree and they aren't loaded yet:
    /// what a dialect's completion asks of the catalog (a database's
    /// collections).
    pub(crate) fn children_named(
        &mut self,
        session: SessionId,
        path: &ObjectPath,
    ) -> (Vec<(ObjectKind, String)>, Option<LoadRequest>) {
        let Some(i) = self.find(session, path) else {
            return (Vec::new(), None);
        };
        let names = self.nodes[i]
            .children
            .iter()
            .filter_map(|&c| self.nodes[c].entry.as_ref())
            .map(|e| (e.kind, e.name.clone()))
            .collect();
        let node = &mut self.nodes[i];
        let request = (node.load == Load::NotLoaded && node.expandable()).then(|| {
            node.load = Load::Loading;
            LoadRequest {
                session,
                path: node.path.clone(),
            }
        });
        (names, request)
    }

    /// The fields loaded under the relation at `path` of `session`, a
    /// nested one as its path (`customer.name`) after the fields beside the
    /// one holding it; and loads
    /// for the relation and for the fields holding more that aren't loaded
    /// yet, so a later call knows them.
    pub(crate) fn field_paths(
        &mut self,
        session: SessionId,
        path: &ObjectPath,
    ) -> (Vec<String>, Vec<LoadRequest>) {
        let mut names = Vec::new();
        let mut requests = Vec::new();
        let Some(root) = self.find(session, path) else {
            return (names, requests);
        };
        // (node, its path's names below the relation)
        let mut stack = vec![(root, String::new())];
        while let Some((i, prefix)) = stack.pop() {
            let node = &mut self.nodes[i];
            if node.load == Load::NotLoaded && node.expandable() {
                node.load = Load::Loading;
                requests.push(LoadRequest {
                    session,
                    path: node.path.clone(),
                });
            }
            let mut below = Vec::new();
            for &c in &self.nodes[i].children {
                let Some(e) = &self.nodes[c].entry else {
                    continue;
                };
                if e.kind != ObjectKind::Column {
                    continue;
                }
                let name = if prefix.is_empty() {
                    e.name.clone()
                } else {
                    format!("{prefix}.{}", e.name)
                };
                names.push(name.clone());
                if e.has_children {
                    below.push((c, name));
                }
            }
            stack.extend(below.into_iter().rev());
        }
        (names, requests)
    }

    /// Scroll state: (visible rows in the tree, first shown, shown).
    pub(crate) fn scroll(&self) -> (usize, usize, usize) {
        (self.visible.len(), self.offset, self.page)
    }

    /// Selects row `index` of the visible tree (scrollbar click).
    pub(crate) fn jump(&mut self, index: usize) {
        self.selected = index.min(self.visible.len().saturating_sub(1));
    }

    /// Selects the row under screen position `(x, y)`; says whether it was
    /// on the row's arrow (`▶`/`▼`, which a click toggles) or elsewhere on
    /// the row; `None` past the rows.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Option<CatalogClick> {
        let pos = ratatui::layout::Position::new(x, y);
        if !self.area.contains(pos) {
            return None;
        }
        let row = self.offset + (y - self.area.y) as usize;
        let node = &self.nodes[*self.visible.get(row)?];
        self.selected = row;
        // The arrow and the space after it, past the indent.
        let arrow = self.area.x + node.depth * 2;
        let on_arrow = node.expandable() && (arrow..arrow + 2).contains(&x);
        Some(if on_arrow {
            CatalogClick::Arrow
        } else {
            CatalogClick::Row
        })
    }

    /// The selected node.
    pub(crate) fn selection(&self) -> Option<Selection> {
        let node = &self.nodes[*self.visible.get(self.selected)?];
        Some(Selection {
            session: node.session,
            path: node.path.clone(),
            kind: node.entry.as_ref().map(|e| e.kind),
            name: node.label.clone(),
        })
    }

    pub(crate) fn render(&mut self, area: Rect, buf: &mut Buffer, theme: &Theme, focused: bool) {
        let height = area.height as usize;
        if height == 0 || area.width == 0 {
            return;
        }
        self.page = height;
        self.area = area;
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + height {
            self.offset = self.selected + 1 - height;
        }
        let width = area.width as usize;
        for (row, &idx) in self
            .visible
            .iter()
            .skip(self.offset)
            .take(height)
            .enumerate()
        {
            let y = area.y + row as u16;
            let node = &self.nodes[idx];
            let selected = self.offset + row == self.selected;
            if selected {
                let style = if focused {
                    theme.cursor_line
                } else {
                    Style::default()
                };
                buf.set_style(Rect::new(area.x, y, area.width, 1), style);
            }
            let marker = match (&node.load, node.expanded, node.expandable()) {
                (Load::Loading, true, _) => "⟳ ",
                (Load::Failed(_), _, _) => "✗ ",
                (_, true, true) => "▼ ",
                (_, false, true) => "▶ ",
                _ => "  ",
            };
            let indent = "  ".repeat(node.depth as usize);
            let right = match (&node.entry, &node.detail) {
                (Some(e), Some(d)) if matches!(e.kind, ObjectKind::Column | ObjectKind::File) => {
                    d.clone()
                }
                (Some(e), _) => e.kind.short_label().to_owned(),
                (None, Some(d)) => d.clone(),
                (None, None) => String::new(),
            };
            let name_style = match &node.entry {
                None => theme.header,
                Some(e) if e.kind == ObjectKind::Folder => theme.dim,
                Some(_) => Style::default(),
            };
            let prefix = format!("{indent}{marker}");
            let prefix_w = prefix.width();
            // In the text colour, not dimmed: they're what you click.
            buf.set_stringn(area.x, y, &prefix, width, Style::default());
            // The name has priority; the right-hand detail gets what is left
            // (with at least one space between) and is dropped if too cramped.
            let avail = width.saturating_sub(prefix_w);
            let name = elide(&node.label, avail);
            let name_w = name.width();
            buf.set_stringn(area.x + prefix_w as u16, y, &name, avail, name_style);
            let room = avail.saturating_sub(name_w + 1);
            if room >= 3 && !right.is_empty() {
                let right = elide(&right, room);
                let rw = right.width();
                let rx = area.x + (width - rw) as u16;
                buf.set_stringn(rx, y, &right, rw, theme.dim);
            }
        }
    }

    /// Error message of the selected node, if its load failed.
    pub(crate) fn selected_error(&self) -> Option<&str> {
        match &self.nodes[*self.visible.get(self.selected)?].load {
            Load::Failed(e) => Some(e),
            _ => None,
        }
    }
}

/// Shortens `s` to `max` display columns, ending with `…` when cut.
fn elide(s: &str, max: usize) -> String {
    if s.width() <= max {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if w + cw + 1 > max {
            break;
        }
        out.push(c);
        w += cw;
    }
    if max > 0 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(names: &[(&str, ObjectKind, bool)]) -> Vec<CatalogEntry> {
        names
            .iter()
            .map(|&(n, k, branch)| {
                if branch {
                    CatalogEntry::branch(k, n)
                } else {
                    CatalogEntry::leaf(k, n).with_detail("integer")
                }
            })
            .collect()
    }

    fn lines(c: &mut Catalog) -> Vec<String> {
        let area = Rect::new(0, 0, 30, 10);
        let mut buf = Buffer::empty(area);
        c.render(area, &mut buf, &Theme::default(), true);
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol().to_owned())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .filter(|l| !l.is_empty())
            .collect()
    }

    fn sample() -> Catalog {
        let mut c = Catalog::default();
        let req = c
            .add_session(0, "app.db".into(), "sqlite".into(), true)
            .expect("expanded root loads");
        assert!(req.path.is_root());
        let follow = c.loaded(
            0,
            &ObjectPath::root(),
            Ok(entries(&[("main", ObjectKind::Database, true)])),
        );
        assert!(follow.is_empty());
        c
    }

    #[test]
    fn expands_lazily_and_renders_tree() {
        let mut c = sample();
        c.move_by(1);
        let req = c.expand().expect("needs load");
        assert_eq!(req.path.to_string(), "main");
        assert_eq!(lines(&mut c)[1], "  ⟳ main                    db");
        c.loaded(
            0,
            &req.path,
            Ok(entries(&[("users", ObjectKind::Table, true)])),
        );
        let l = lines(&mut c);
        assert_eq!(l[0], "▼ app.db                sqlite");
        assert_eq!(l[1], "  ▼ main                    db");
        assert_eq!(l[2], "    ▶ users                  t");
    }

    #[test]
    fn files_are_found_by_name_and_kept_out_of_completion() {
        let mut c = sample();
        c.move_by(1);
        let req = c.expand().expect("load");
        c.loaded(
            0,
            &req.path,
            Ok(vec![
                CatalogEntry::branch(ObjectKind::File, "/data/sales/jan.csv")
                    .with_label("jan.csv")
                    .with_detail("csv · 1 KB"),
                CatalogEntry::branch(ObjectKind::Table, "users"),
            ]),
        );
        let found: Vec<(ObjectKind, String)> = c
            .searchable()
            .into_iter()
            .filter(|f| f.kind == ObjectKind::File)
            .map(|f| (f.kind, f.name))
            .collect();
        assert_eq!(found, vec![(ObjectKind::File, "jan.csv".to_owned())]);
        let names: Vec<&str> = c.names(0).into_iter().map(|(_, n, _)| n).collect();
        assert!(names.contains(&"users"));
        assert!(!names.iter().any(|n| n.contains("jan")), "{names:?}");
        let l = lines(&mut c);
        assert!(l[2].starts_with("    ▶ jan.csv"), "{l:?}");
        assert!(l[2].ends_with("csv · 1 KB"), "{l:?}");
    }

    #[test]
    fn a_click_on_the_arrow_toggles_elsewhere_selects() {
        let mut c = sample();
        c.move_by(1);
        let req = c.expand().expect("load");
        c.loaded(
            0,
            &req.path,
            Ok(entries(&[
                ("users", ObjectKind::Table, true),
                ("id", ObjectKind::Column, false),
            ])),
        );
        lines(&mut c); // draws, so the catalog knows its area
        let (x, y) = (c.area.x, c.area.y);
        // users, at depth 2: its arrow is at columns 4 and 5.
        assert_eq!(c.click(x + 4, y + 2), Some(CatalogClick::Arrow));
        assert_eq!(c.click(x + 5, y + 2), Some(CatalogClick::Arrow));
        assert_eq!(c.selection().map(|s| s.name), Some("users".to_owned()));
        assert_eq!(c.click(x + 6, y + 2), Some(CatalogClick::Row), "its name");
        assert_eq!(c.click(x + 3, y + 2), Some(CatalogClick::Row), "the indent");
        // The root's arrow, at the left edge.
        assert_eq!(c.click(x, y), Some(CatalogClick::Arrow));
        // A row with nothing to expand has no arrow.
        assert_eq!(c.click(x + 4, y + 3), Some(CatalogClick::Row));
        // Past the rows: nothing.
        assert_eq!(c.click(x, y + 10), None);
    }

    #[test]
    fn collapse_moves_to_parent_and_expand_enters() {
        let mut c = sample();
        c.move_by(1);
        let req = c.expand().expect("load");
        c.loaded(
            0,
            &req.path,
            Ok(entries(&[("id", ObjectKind::Column, false)])),
        );
        c.expand(); // already expanded: moves into first child
        assert_eq!(c.selection().map(|s| s.name).as_deref(), Some("id"));
        c.collapse(); // leaf: go to parent
        assert_eq!(c.selection().map(|s| s.name).as_deref(), Some("main"));
        c.collapse();
        assert_eq!(lines(&mut c).len(), 2);
    }

    /// The background prefetch stops at its budget; a later call (from
    /// completion) loads the rest, and nothing twice.
    #[test]
    fn prefetch_respects_the_budget_then_loads_the_rest() {
        let mut c = Catalog::default();
        c.add_session(0, "pg".into(), "postgres".into(), true);
        let names: Vec<String> = (0..70).map(|i| format!("s{i}")).collect();
        let list: Vec<(&str, ObjectKind, bool)> = names
            .iter()
            .map(|n| (n.as_str(), ObjectKind::Schema, true))
            .collect();
        c.loaded(0, &ObjectPath::root(), Ok(entries(&list)));
        assert_eq!(c.prefetch(0, 64).len(), 64);
        assert_eq!(c.prefetch(0, 256).len(), 6);
        assert!(c.prefetch(0, 256).is_empty());
    }

    #[test]
    fn refresh_reopens_expanded_paths() {
        let mut c = sample();
        c.move_by(1);
        let req = c.expand().expect("load");
        c.loaded(
            0,
            &req.path,
            Ok(entries(&[("users", ObjectKind::Table, true)])),
        );
        c.first();
        let reqs = c.refresh_session(0);
        assert_eq!(reqs.len(), 1);
        let follow = c.loaded(
            0,
            &ObjectPath::root(),
            Ok(entries(&[("main", ObjectKind::Database, true)])),
        );
        assert_eq!(follow.len(), 1, "main was expanded, so it reloads");
        assert_eq!(follow[0].path.to_string(), "main");
    }

    /// An entry the adapter marks open (the connection's database) opens
    /// on the first load; a refresh after the user closed it keeps it
    /// closed, and a reconnect opens it again.
    #[test]
    fn an_entry_marked_open_opens_on_the_first_load_only() {
        let mut c = Catalog::default();
        let root = ObjectPath::root();
        let dbs = || {
            vec![
                CatalogEntry::branch(ObjectKind::Database, "logs").opened(),
                CatalogEntry::branch(ObjectKind::Database, "other"),
            ]
        };
        let req = c.add_session(0, "ch".into(), "clickhouse".into(), true);
        assert!(req.is_some());
        let follow = c.loaded(0, &root, Ok(dbs()));
        assert_eq!(
            follow
                .iter()
                .map(|r| r.path.to_string())
                .collect::<Vec<_>>(),
            ["logs"]
        );
        c.loaded(
            0,
            &follow[0].path,
            Ok(entries(&[("events", ObjectKind::Table, true)])),
        );
        assert_eq!(lines(&mut c).len(), 4, "{:?}", lines(&mut c));
        // Closed by the user, then refreshed: stays closed.
        c.first();
        c.move_by(1);
        c.collapse();
        c.refresh_session(0);
        assert!(c.loaded(0, &root, Ok(dbs())).is_empty());
        // Reconnected: opens again.
        c.reset_session(0);
        c.select_session(0);
        c.expand();
        assert_eq!(c.loaded(0, &root, Ok(dbs())).len(), 1);
    }

    #[test]
    fn names_win_over_details_when_narrow() {
        let mut c = sample();
        c.move_by(1);
        let req = c.expand().expect("load");
        c.loaded(
            0,
            &req.path,
            Ok(vec![
                CatalogEntry::leaf(ObjectKind::Column, "created_at")
                    .with_detail("timestamp with time zone not null"),
            ]),
        );
        assert_eq!(lines(&mut c)[2], "      created_at timestamp wi…");
        assert_eq!(elide("abcdef", 4), "abc…");
        assert_eq!(elide("abc", 4), "abc");
    }

    #[test]
    fn collapsed_roots_load_on_expand_and_can_be_reset() {
        let mut c = Catalog::default();
        assert!(
            c.add_session(0, "saved".into(), "postgres".into(), false)
                .is_none()
        );
        assert!(
            c.add_session(1, "other".into(), "sqlite".into(), false)
                .is_none()
        );
        assert_eq!(
            lines(&mut c),
            vec![
                "▶ saved               postgres",
                "▶ other                 sqlite"
            ]
        );
        let req = c.expand().expect("connect + load");
        assert_eq!(req.session, 0);
        c.loaded(
            0,
            &ObjectPath::root(),
            Ok(entries(&[("public", ObjectKind::Schema, true)])),
        );
        assert_eq!(lines(&mut c).len(), 3);
        c.reset_session(0);
        assert_eq!(lines(&mut c).len(), 2);
        c.rename_session(1, "renamed".into(), "sqlite".into());
        c.remove_session(0);
        assert_eq!(lines(&mut c), vec!["▶ renamed               sqlite"]);
        c.select_session(1);
        assert_eq!(c.selection().map(|s| s.session), Some(1));
    }

    #[test]
    fn clicks_select_rows() {
        let mut c = sample();
        lines(&mut c); // render to record the area
        assert!(c.click(3, 1).is_some());
        assert_eq!(c.selection().map(|s| s.name).as_deref(), Some("main"));
        assert!(c.click(3, 9).is_none(), "below the last row");
    }

    #[test]
    fn load_errors_are_kept_on_the_node() {
        let mut c = Catalog::default();
        c.add_session(0, "x".into(), "pg".into(), true);
        c.loaded(0, &ObjectPath::root(), Err("permission denied".into()));
        assert_eq!(c.selected_error(), Some("permission denied"));
        assert!(lines(&mut c)[0].starts_with("✗ x"));
    }
}
