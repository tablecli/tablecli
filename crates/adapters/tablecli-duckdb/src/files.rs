//! The Files adapter (milestone 18, ADR 0016): a folder or an S3 bucket
//! (or prefix) as a source. Its catalog lists sub-folders and data files
//! (CSV, TSV, Parquet, JSON, JSON Lines); a file is a [`ObjectKind::File`]
//! named by its full location, so `SELECT * FROM 's3://b/sales.csv'`
//! previews it and DuckDB, in memory, does the reading. The SQL editor is
//! DuckDB SQL.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use tablecli_core::{
    Adapter, AdapterInfo, BlockingConnection, BlockingRowSink, Canceller, Capabilities,
    CatalogEntry, ConnectConfig, Connection, Dialect, ExecSummary, ObjectKind, ObjectPath,
    OptionKind, OptionSpec, OptionValues, ParsedTarget, Result, async_trait,
    spawn_blocking_connection,
};

use crate::DuckConnection;
use crate::s3::{self, S3, S3Url};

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
        dashboard: tablecli_core::DashboardSupport::SameConnection,
        diagram: false,
    },
    url_schemes: &["s3"],
    file_extensions: &[],
};

const PATH: &str = "path";

static OPTIONS: &[OptionSpec] = &[
    OptionSpec::new(PATH, "Folder or S3 URL", OptionKind::Path)
        .required()
        .placeholder("~/data or s3://bucket/prefix")
        .help("A folder or an S3 bucket (or prefix): its CSV, TSV, Parquet and JSON files open like tables"),
    OptionSpec::new(s3::REGION, "Region", OptionKind::Text)
        .placeholder("eu-west-1")
        .help("S3 only; empty: from AWS_REGION or your AWS profile"),
    OptionSpec::new(s3::PROFILE, "AWS profile", OptionKind::Text)
        .help("S3 only: a named profile from ~/.aws/config; empty: the default chain"),
    OptionSpec::new(s3::ENDPOINT, "Endpoint URL", OptionKind::Text)
        .placeholder("http://localhost:9000")
        .help("S3 only: an S3-compatible store; empty: AWS"),
    OptionSpec::new(s3::ACCESS_KEY, "Access key ID", OptionKind::Text)
        .help("S3 only: static credentials; empty: the AWS credential chain"),
    OptionSpec::new(s3::SECRET_KEY, "Secret access key", OptionKind::Secret),
];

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

    /// An existing folder, or `s3://bucket/prefix` (with `?region=…`,
    /// `profile=…` or `endpoint=…`).
    fn parse_target(&self, target: &str) -> Option<ParsedTarget> {
        if let Some(url) = S3Url::parse(target) {
            let mut values = OptionValues::new();
            values.insert(
                PATH.to_owned(),
                format!("s3://{}/{}", url.bucket, url.prefix),
            );
            if let Some((_, query)) = target.split_once('?') {
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=')
                        && [s3::REGION, s3::PROFILE, s3::ENDPOINT].contains(&k)
                        && !v.is_empty()
                    {
                        values.insert(k.to_owned(), v.to_owned());
                    }
                }
            }
            return Some(ParsedTarget {
                values,
                ..ParsedTarget::default()
            });
        }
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

    /// The folder's name, with a slash: `data/`; a bucket and its prefix:
    /// `bucket/sales/`.
    fn describe(&self, values: &OptionValues) -> String {
        let path = values.get(PATH).map_or("", String::as_str);
        if let Some(url) = S3Url::parse(path) {
            return format!("{}/{}", url.bucket, url.prefix);
        }
        let trimmed = path.trim_end_matches('/');
        let name = Path::new(trimmed)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(trimmed);
        format!("{name}/")
    }

    async fn connect(&self, config: ConnectConfig) -> Result<Arc<dyn Connection>> {
        let path = config.require(PATH)?.to_owned();
        if let Some(url) = S3Url::parse(&path) {
            return spawn_blocking_connection("files", move || {
                let bucket = S3::connect(url, &config)?;
                let duck = DuckConnection::open(":memory:", false)?;
                // Fetched once and cached by DuckDB, so later use works
                // offline (ADR 0016).
                duck.batch("INSTALL httpfs; LOAD httpfs;").map_err(|e| {
                    tablecli_core::Error::Connect(s3::explain_duckdb_error(&e.to_string()))
                })?;
                let mut conn = FilesConnection {
                    duck,
                    root: Root::S3(Box::new(bucket)),
                    expiry: None,
                };
                conn.renew_secret()?;
                Ok(conn)
            })
            .await;
        }
        let root = expand_home(&path);
        if !root.is_dir() {
            return Err(tablecli_core::Error::Connect(format!(
                "{} is not a folder",
                root.display()
            )));
        }
        spawn_blocking_connection("files", move || {
            Ok(FilesConnection {
                duck: DuckConnection::open(":memory:", false)?,
                root: Root::Local(root),
                expiry: None,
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
    root: Root,
    /// When DuckDB's S3 credentials expire (temporary ones).
    expiry: Option<SystemTime>,
}

/// Where the files are.
enum Root {
    Local(PathBuf),
    S3(Box<S3>),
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
/// the format of files under its `key=value` folders, if any. `unlisted`:
/// the listing stopped before the end (S3), so the rest isn't counted.
pub(crate) fn entries(
    mut items: Vec<Item>,
    location: &dyn Fn(&str) -> String,
    partitioned: Option<&str>,
    unlisted: bool,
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
            CatalogEntry::branch(ObjectKind::File, location(&glob))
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
            CatalogEntry::branch(ObjectKind::File, location(&glob))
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
                CatalogEntry::branch(ObjectKind::File, location(&name))
                    .with_label(name)
                    .with_detail(format!("{ext} · {}", size_label(size)))
            }
        });
    }
    if unlisted {
        out.push(
            CatalogEntry::leaf(ObjectKind::Other, "more")
                .with_label(format!("… more (the first {MAX_ENTRIES} shown)")),
        );
    } else if total > MAX_ENTRIES {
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

/// The format of the files under the first `key=value` folder of `items`
/// (listed at `rel`), looking down through partition folders only.
/// `list(rel)` lists a folder given relative to the root (`a/b/`).
fn partition_format(
    rel: &str,
    items: &[Item],
    list: &dyn Fn(&str) -> Option<Vec<Item>>,
) -> Option<String> {
    let first_partition = |items: &[Item], rel: &str| {
        items.iter().find_map(|i| match i {
            Item::Folder(n) if is_partition(n) => Some(format!("{rel}{n}/")),
            _ => None,
        })
    };
    let mut next = first_partition(items, rel)?;
    for _ in 0..PARTITION_DEPTH {
        let inner = list(&next)?;
        if let Some(ext) = inner.iter().find_map(|i| match i {
            Item::File(n, _) => data_extension(n),
            Item::Folder(_) => None,
        }) {
            return Some(ext);
        }
        next = first_partition(&inner, &next)?;
    }
    None
}

impl FilesConnection {
    /// A catalog path's folder, relative to the root: `a/b/` (empty for
    /// the root); `None` for anything but plain folder names.
    fn folder(parent: &ObjectPath) -> Option<String> {
        let mut rel = String::new();
        for s in parent.segments() {
            if s.kind != ObjectKind::Folder
                || s.name.is_empty()
                || s.name.contains('/')
                || s.name == ".."
                || s.name == "."
            {
                return None;
            }
            rel.push_str(&s.name);
            rel.push('/');
        }
        Some(rel)
    }

    /// A file's columns and types (`DESCRIBE`: a CSV is sniffed, Parquet
    /// read from its footer).
    fn columns(&mut self, location: &str) -> Result<Vec<CatalogEntry>> {
        if matches!(self.root, Root::S3(_)) && S3::needs_renewal(self.expiry) {
            self.renew_secret()?;
        }
        let literal = format!("'{}'", location.replace('\'', "''"));
        let rows = self
            .duck
            .strings(
                &format!("SELECT column_name, column_type FROM (DESCRIBE SELECT * FROM {literal})"),
                &[],
            )
            .map_err(|e| match e {
                tablecli_core::Error::Query(m) => {
                    tablecli_core::Error::Query(s3::explain_duckdb_error(&m))
                }
                other => other,
            })?;
        Ok(rows
            .into_iter()
            .map(|r| {
                CatalogEntry::leaf(ObjectKind::Column, r[0].clone())
                    .with_detail(r[1].to_lowercase())
            })
            .collect())
    }

    /// Gives DuckDB the S3 credentials resolved now.
    fn renew_secret(&mut self) -> Result<()> {
        if let Root::S3(bucket) = &self.root {
            let (sql, expiry) = bucket.secret_sql()?;
            self.duck.batch(&sql).map_err(|e| {
                tablecli_core::Error::Connect(format!("DuckDB refused the S3 credentials: {e}"))
            })?;
            self.expiry = expiry;
        }
        Ok(())
    }
}

impl BlockingConnection for FilesConnection {
    fn execute(&mut self, sql: &str, sink: BlockingRowSink) -> Result<ExecSummary> {
        if !matches!(self.root, Root::S3(_)) {
            return self.duck.execute(sql, sink);
        }
        if S3::needs_renewal(self.expiry) {
            self.renew_secret()?;
        }
        self.duck.execute(sql, sink).map_err(|e| match e {
            tablecli_core::Error::Query(m) => {
                tablecli_core::Error::Query(s3::explain_duckdb_error(&m))
            }
            other => other,
        })
    }

    fn children(&mut self, parent: &ObjectPath) -> Result<Vec<CatalogEntry>> {
        // A file: its columns, as DuckDB reads them.
        if let Some(file) = parent.last().filter(|s| s.kind == ObjectKind::File) {
            return self.columns(&file.name);
        }
        let Some(rel) = Self::folder(parent) else {
            return Ok(Vec::new());
        };
        match &self.root {
            Root::Local(root) => {
                let dir = root.join(&rel);
                let items = list_dir(&dir).map_err(|e| {
                    tablecli_core::Error::Query(format!("Couldn't list {}: {e}", dir.display()))
                })?;
                let list = |r: &str| list_dir(&root.join(r)).ok();
                let partitioned = partition_format(&rel, &items, &list);
                let location = |name: &str| dir.join(name).to_string_lossy().into_owned();
                Ok(entries(items, &location, partitioned.as_deref(), false))
            }
            Root::S3(bucket) => {
                let (items, more) = bucket
                    .list(&rel, MAX_ENTRIES)
                    .map_err(|e| tablecli_core::Error::Query(e.to_string()))?;
                let list = |r: &str| bucket.list(r, 50).ok().map(|(items, _)| items);
                let partitioned = partition_format(&rel, &items, &list);
                let location = |name: &str| bucket.url.location(&format!("{rel}{name}"));
                Ok(entries(items, &location, partitioned.as_deref(), more))
            }
        }
    }

    fn canceller(&self) -> Option<Canceller> {
        self.duck.canceller()
    }

    /// The engine's pages: DuckDB in memory, so no size and no
    /// maintenance.
    fn dashboard(&mut self) -> Result<Option<tablecli_core::dashboard::Dashboard>> {
        self.duck.dashboard()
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
        let e = entries(items, &|n| format!("/d/{n}"), None, false);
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
        let e = entries(
            items,
            &|n| format!("s3://b/sales/{n}"),
            Some("parquet"),
            false,
        );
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
        let e = entries(items.clone(), &|n| n.to_owned(), None, false);
        assert_eq!(e.len(), MAX_ENTRIES + 1);
        assert_eq!(e[MAX_ENTRIES].display(), "… 5 more");
        assert_eq!(e[MAX_ENTRIES].kind, ObjectKind::Other);
        // S3 stops listing: the rest isn't counted.
        let e = entries(items, &|n| n.to_owned(), None, true);
        assert_eq!(e[MAX_ENTRIES].display(), "… more (the first 1000 shown)");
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
