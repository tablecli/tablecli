//! # tablecli-core
//!
//! The UI-free core of [tablecli](https://github.com/tgdn/tablecli).
//! This crate must not depend on any UI or database driver crate.

mod catalog;
mod dialect;
mod error;
mod value;

pub use catalog::{CatalogEntry, ObjectKind, ObjectPath, PathSegment};
pub use dialect::{Dialect, Statement, split_statements, statement_at};
pub use error::{Error, Result};
pub use value::{Column, Row, Value};
