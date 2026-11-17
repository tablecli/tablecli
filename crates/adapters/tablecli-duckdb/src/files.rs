//! The Files adapter (milestone 18, ADR 0016): a folder as a source. Its
//! catalog lists sub-folders and data files (CSV, TSV, Parquet, JSON, JSON
//! Lines); a file is a [`ObjectKind::File`] named by its full location, so
//! `SELECT * FROM '/data/sales.csv'` previews it and DuckDB, in memory,
//! does the reading. The SQL editor is DuckDB SQL.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tablecli_core::{
    Adapter, AdapterInfo, BlockingConnection, BlockingRowSink, Canceller, Capabilities,
    CatalogEntry, ConnectConfig, Connection, Dialect, ExecSummary, ObjectKind, ObjectPath,
    OptionKind, OptionSpec, OptionValues, ParsedTarget, Result, async_trait,
    spawn_blocking_connection,
};

use crate::DuckConnection;

/// The Files adapter.
#[derive(Debug, Clone, Copy, Default)]
pub struct FilesAdapter;

static INFO: AdapterInfo = AdapterInfo {
    id: "files",
    name: "Files",
    dialect: Dialect::DuckDb,
    capabilities: Capabilities {
        cancel: true,
        ddl: false,
        transactions: false,
    },
    url_schemes: &[],
    file_extensions: &[],
};

const PATH: &str = "path";

static OPTIONS: &[OptionSpec] = &[OptionSpec::new(PATH, "Folder", OptionKind::Path)
    .required()
    .placeholder("~/data")
    .help("A folder: its CSV, TSV, Parquet and JSON files open like tables")];

/// Extensions of the files listed (lower case).
pub(crate) const DATA_FILES: &[&str] = &["csv", "tsv", "parquet", "json", "jsonl", "ndjson"];

/// At most this many entries per folder are listed; the rest are counted.
pub(crate) const MAX_ENTRIES: usize = 1000;

/// How deep to look into `key=value` folders for the files' format.
const PARTITION_DEPTH: usize = 8;

#[async_trait]
impl Adapter for FilesAdapter {
    fn info(&self) -> &'static AdapterInfo {
        &INFO
    }

    fn options(&self) -> &'static [OptionSpec] {
        OPTIONS
    }

    /// An existing folder.
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        let dir = Path::new(target);
        if !dir.is_dir() {
            return None;
        }
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
        let mut values = OptionValues::new();
        values.insert(PATH.to_owned(), dir.to_string_lossy().into_owned());
        Some(ParsedTarget {
            values,
            ..ParsedTarget::default()
        })
    }

    /// The folder's name, with a slash: `data/`.
    fn describe(&self, values: &OptionValues) -> String {
        let path = values.get(PATH).map_or("", String::as_str);
        let trimmed = path.trim_end_matches('/');
        let name = Path::new(trimmed)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(trimmed);
        format!("{name}/")
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let root = expand_home(config.require(PATH)?);
        if !root.is_dir() {
            return Err(tablecli_core::Error::Connect(format!(
                "{} is not a folder",
                root.display()
            )));
        }
        spawn_blocking_connection("files", move || {
            Ok(FilesConnection {
                duck: DuckConnection::open(":memory:", false)?,
                root,
            })
        })
        .await
    }
}

/// `~/data` → the home folder's `data`.
fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ if path == "~" => std::env::var_os("HOME").map_or_else(|| path.into(), PathBuf::from),
        _ => PathBuf::from(path),
    }
}

struct FilesConnection {
    duck: DuckConnection,
    root: PathBuf,
}

/// One listed item of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    Folder(String),
    /// A data file: its name and size in bytes.
    File(String, u64),
}

/// The data-file extension of `name`, lower case.
pub(crate) fn data_extension(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    DATA_FILES.contains(&ext.as_str()).then_some(ext)
}

/// `year=2026`: a Hive partition folder.
pub(crate) fn is_partition(name: &str) -> bool {
    name.split_once('=')
        .is_some_and(|(k, v)| !k.is_empty() && !v.is_empty())
}

/// `12 KB`, `3.4 MB`.
pub(crate) fn size_label(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 || size >= 10.0 {
        format!("{size:.0} {}", UNITS[unit])
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Catalog entries for a folder's `items` (sorted, at most
/// [`MAX_ENTRIES`]), given how to name an item by location. `partitioned`:
/// the format of files under its `key=value` folders, if any.
pub(crate) fn entries(
    mut items: Vec<Item>,
    location: &dyn Fn(&str) -> String,
    partitioned: Option<&str>,
) -> Vec<CatalogEntry> {
    items.sort_by(|a, b| match (a, b) {
        (Item::Folder(x), Item::Folder(y)) | (Item::File(x, _), Item::File(y, _)) => x.cmp(y),
        (Item::Folder(_), Item::File(..)) => std::cmp::Ordering::Less,
        (Item::File(..), Item::Folder(_)) => std::cmp::Ordering::Greater,
    });
    let mut out = Vec::new();
    // Every file of a format, as one table: the partitioned ones, or two
    // or more side by side.
    if let Some(ext) = partitioned {
        let glob = format!("**/*.{ext}");
        out.push(
            CatalogEntry::leaf(ObjectKind::File, location(&glob))
                .with_label(glob)
                .with_detail("all partitions"),
        );
    }
    let mut counts: Vec<(String, usize)> = Vec::new();
    for item in &items {
        if let Item::File(name, _) = item
            && let Some(ext) = data_extension(name)
        {
            match counts.iter_mut().find(|(e, _)| *e == ext) {
                Some((_, n)) => *n += 1,
                None => counts.push((ext, 1)),
            }
        }
    }
    for (ext, n) in counts.into_iter().filter(|(_, n)| *n > 1) {
        let glob = format!("*.{ext}");
        out.push(
            CatalogEntry::leaf(ObjectKind::File, location(&glob))
                .with_label(glob)
                .with_detail(format!("all {n}")),
        );
    }
    let total = items.len();
    for item in items.into_iter().take(MAX_ENTRIES) {
        out.push(match item {
            Item::Folder(name) => CatalogEntry::branch(ObjectKind::Folder, name),
            Item::File(name, size) => {
                let ext = data_extension(&name).unwrap_or_default();
                CatalogEntry::leaf(ObjectKind::File, location(&name))
                    .with_label(name)
                    .with_detail(format!("{ext} · {}", size_label(size)))
            }
        });
    }
    if total > MAX_ENTRIES {
        out.push(
            CatalogEntry::leaf(ObjectKind::Other, "more")
                .with_label(format!("… {} more", total - MAX_ENTRIES)),
        );
    }
    out
}

/// The folders and data files directly in `dir` (hidden ones left out).
fn list_dir(dir: &Path) -> std::io::Result<Vec<Item>> {
    let mut items = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        // Follows symbolic links, as a shell would.
        let Ok(meta) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() {
            items.push(Item::Folder(name));
        } else if data_extension(&name).is_some() {
            items.push(Item::File(name, meta.len()));
        }
    }
    Ok(items)
}

/// The format of the files under `dir`'s first `key=value` folder, looking
/// down through partition folders only.
fn partition_format(dir: &Path, items: &[Item]) -> Option<String> {
    let mut next = items.iter().find_map(|i| match i {
        Item::Folder(n) if is_partition(n) => Some(dir.join(n)),
        _ => None,
    })?;
    for _ in 0..PARTITION_DEPTH {
        let inner = list_dir(&next).ok()?;
        if let Some(ext) = inner.iter().find_map(|i| match i {
            Item::File(n, _) => data_extension(n),
            Item::Folder(_) => None,
        }) {
            return Some(ext);
        }
        next = inner.iter().find_map(|i| match i {
            Item::Folder(n) if is_partition(n) => Some(next.join(n)),
            _ => None,
        })?;
    }
    None
}

impl FilesConnection {
    /// The folder a catalog path points at (its folder segments under the
    /// root).
    fn folder(&self, parent: &ObjectPath) -> Option<PathBuf> {
        let mut dir = self.root.clone();
        for s in parent.segments() {
            if s.kind != ObjectKind::Folder || s.name.contains('/') || s.name == ".." {
                return None;
            }
            dir.push(&s.name);
        }
        Some(dir)
    }
}

impl BlockingConnection for FilesConnection {
    fn execute(&mut self, sql: &str, sink: BlockingRowSink) -> Result<ExecSummary> {
        self.duck.execute(sql, sink)
    }

    fn children(&mut self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        let Some(dir) = self.folder(parent) else {
            return Ok(Vec::new());
        };
        let items = list_dir(&dir).map_err(|e| {
            tablecli_core::Error::Query(format!("Couldn't list {}: {e}", dir.display()))
        })?;
        let partitioned = partition_format(&dir, &items);
        let location = |name: &str| dir.join(name).to_string_lossy().into_owned();
        Ok(entries(items, &location, partitioned.as_deref()))
    }

    fn canceller(&self) -> Option<Canceller> {
        self.duck.canceller()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(entries: &[CatalogEntry]) -> Vec<(ObjectKind, &str, Option<&str>)> {
        entries
            .iter()
            .map(|e| (e.kind, e.display(), e.detail.as_deref()))
            .collect()
    }

    #[test]
    fn folders_first_then_files_with_format_and_size() {
        let items = vec![
            Item::File("b.parquet".into(), 3_500_000),
            Item::Folder("raw".into()),
            Item::File("a.csv".into(), 12_000),
            Item::Folder("archive".into()),
        ];
        let e = entries(items, &|n| format!("/d/{n}"), None);
        assert_eq!(
            names(&e),
            vec![
                (ObjectKind::Folder, "archive", None),
                (ObjectKind::Folder, "raw", None),
                (ObjectKind::File, "a.csv", Some("csv · 12 KB")),
                (ObjectKind::File, "b.parquet", Some("parquet · 3.3 MB")),
            ]
        );
        assert_eq!(e[2].name, "/d/a.csv", "named by location");
    }

    #[test]
    fn several_files_of_a_format_and_partitions_get_one_table_each() {
        let items = vec![
            Item::File("jan.csv".into(), 1),
            Item::File("feb.csv".into(), 1),
            Item::File("notes.json".into(), 1),
            Item::Folder("year=2026".into()),
        ];
        let e = entries(items, &|n| format!("s3://b/sales/{n}"), Some("parquet"));
        assert_eq!(e[0].name, "s3://b/sales/**/*.parquet");
        assert_eq!(
            (e[0].display(), e[0].detail.as_deref()),
            ("**/*.parquet", Some("all partitions"))
        );
        assert_eq!(
            (e[1].display(), e[1].detail.as_deref()),
            ("*.csv", Some("all 2"))
        );
        assert_eq!(e.len(), 2 + 4, "no glob for a single JSON file");
    }

    #[test]
    fn big_folders_are_capped_and_counted() {
        let items: Vec<Item> = (0..MAX_ENTRIES + 5)
            .map(|i| Item::Folder(format!("f{i:05}")))
            .collect();
        let e = entries(items, &|n| n.to_owned(), None);
        assert_eq!(e.len(), MAX_ENTRIES + 1);
        assert_eq!(e[MAX_ENTRIES].display(), "… 5 more");
        assert_eq!(e[MAX_ENTRIES].kind, ObjectKind::Other);
    }

    #[test]
    fn helpers() {
        assert_eq!(data_extension("A.CSV").as_deref(), Some("csv"));
        assert_eq!(data_extension("x.txt"), None);
        assert_eq!(data_extension("noext"), None);
        assert!(is_partition("year=2026"));
        assert!(!is_partition("=x") && !is_partition("y=") && !is_partition("plain"));
        assert_eq!(size_label(0), "0 B");
        assert_eq!(size_label(1023), "1023 B");
        assert_eq!(size_label(1536), "1.5 KB");
        assert_eq!(size_label(10 * 1024 * 1024), "10 MB");
        assert_eq!(
            FilesAdapter.describe(&[(PATH.to_owned(), "/x/data/".to_owned())].into()),
            "data/"
        );
    }
}
