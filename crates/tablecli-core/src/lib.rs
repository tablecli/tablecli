//! # tablecli-core
//!
//! The UI-free core of [tablecli](https://github.com/tablecli/tablecli): the
//! contract between database adapters and the application.
//!
//! - [`Adapter`] / [`Connection`]: implement these for a new database
//!   (or [`BlockingConnection`] for blocking drivers).
//! - [`RowSink`]: streams result rows to the UI in batches, with a row limit.
//! - [`Value`] / [`Column`]: typed cells and column metadata.
//! - [`ObjectPath`] / [`CatalogEntry`]: the lazily-loaded catalog tree.
//! - [`OptionSpec`] / [`ConnectConfig`]: declarative connection options.
//! - [`split_statements`] / [`statement_at`]: dialect-aware statement splitting.
//! - [`format_sql`]: SQL formatting that never changes literals or comments.
//! - [`read_only_violation`]: which statements a read-only connection refuses.
//! - [`Browser`]: the statements that browse a relation, as each dialect writes them.
//! - [`mongo`]: MongoDB's statements (shell syntax): splitting, and what reads.
//! - [`dashboard`]: the pages of a connection's dashboard, as data.
//! - [`schema_diff`]: two schemas compared table by table, and the script
//!   that turns one into the other.
//! - [`ServerUrl`]: parses `scheme://user:pass@host:port/db?k=v` targets.
//!
//! This crate must not depend on any UI or database driver crate.

mod adapter;
mod blocking;
mod browse;
mod catalog;
mod complete;
pub mod dashboard;
mod dialect;
pub mod erd;
mod error;
mod format;
mod guard;
pub mod mongo;
mod options;
mod sample;
pub mod schema_diff;
mod sink;
mod structure;
pub mod temporal;
mod tokens;
mod url;
mod value;

pub use adapter::{
    Adapter, AdapterInfo, Cancel, Canceller, Capabilities, Connection, Encryption, ParsedTarget,
    TransactionFlag, Transport,
};
pub use blocking::{BlockingConnection, CLOSE_TIMEOUT, spawn_blocking_connection};
pub use browse::{Browser, Condition, Field, Kind, Op, QuickCount, View};
pub use catalog::{
    CatalogEntry, DASHBOARD, DIAGRAM, OTHER_DATABASES, ObjectKind, ObjectPath, PathSegment,
};
pub use complete::{Completer, Known, Place, Suggestion, Wanted};
pub use dashboard::DashboardSupport;
pub use dialect::{Dialect, Statement, split_statements, statement_at};
pub use error::{Error, Result};
pub use format::format_sql;
pub use guard::{
    READ_ONLY_OPTION, destructive, read_only_violation, transaction_effect, unsupported,
};
pub use options::{ConnectConfig, OptionKind, OptionSpec, OptionValues};
pub use sample::{MAX_FIELDS, PATH_SEPARATOR, Sample, SampledField};
pub use sink::{
    BlockingRowSink, DEFAULT_BATCH_SIZE, DEFAULT_CHANNEL_CAPACITY, ExecSummary, MAX_MESSAGE_BYTES,
    MAX_MESSAGES, Message, MessageBudget, ResultEvent, RowSink,
};
pub use structure::{
    ColumnInfo, ForeignKey, IncomingKey, IndexInfo, IndexUses, TableInfo, UnsafeLiteral,
    collect_columns_and_rows, collect_rows, quote_literal, referencing, row_document, sql_literal,
    table_info, typed_literal,
};
pub use tokens::{Token, TokenKind, is_bare_identifier, keywords, tokenize, type_names};
pub use url::ServerUrl;
pub use value::{Column, Exact, Row, Value};

/// Re-exported so adapters use the same versions as core.
pub use async_trait::async_trait;
pub use secrecy;
