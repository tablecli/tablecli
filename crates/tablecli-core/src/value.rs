//! Cell values and column metadata.
//!
//! See ADR 0004: values keep their *kind* without depending on date or decimal
//! crates. Text-like payloads use `Box<str>` / `Box<[T]>` (16 bytes) instead of
//! `String` / `Vec<T>` (24 bytes) so a `Value` is 24 bytes, which matters for
//! large result sets.

use std::fmt;

/// A single cell value as produced by an adapter.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// SQL `NULL`.
    Null,
    /// No value at all: the row's document doesn't have this field (a
    /// MongoDB document, a DynamoDB item), which is not the same as a field
    /// that holds null. Shown blank, left out of a JSON export, empty in
    /// CSV. [`Value::is_null`] is true for it too: it holds no value.
    Absent,
    /// Boolean.
    Bool(bool),
    /// Signed integer (any width up to 64 bits).
    Int(i64),
    /// Unsigned integer that does not fit in `i64`, or unsigned column types.
    UInt(u64),
    /// Floating point number.
    Float(f64),
    /// Exact numeric, already formatted by the driver (e.g. `"12.50"`).
    Decimal(Box<str>),
    /// Text.
    Text(Box<str>),
    /// Binary data.
    Bytes(Box<[u8]>),
    /// Calendar date, ISO 8601 (`2026-11-09`).
    Date(Box<str>),
    /// Time of day, ISO 8601 (`16:15:00`).
    Time(Box<str>),
    /// Timestamp without time zone, ISO 8601 with a space separator.
    Timestamp(Box<str>),
    /// Timestamp with time zone, ISO 8601 with offset.
    TimestampTz(Box<str>),
    /// Interval / duration as formatted by the driver.
    Interval(Box<str>),
    /// UUID in canonical hyphenated form.
    Uuid(Box<str>),
    /// JSON document as text.
    Json(Box<str>),
    /// Array / list value.
    List(Box<[Value]>),
    /// Any other type, formatted by the driver.
    Other(Box<str>),
    /// A value of a type the other variants don't keep exactly (a MongoDB
    /// ObjectId, long or date), with its form in the source's own JSON:
    /// shown, sorted and written to CSV as [`Exact::shown`], written to a
    /// JSON export as [`Exact::json`]. See [`Value::plain`].
    Exact(Box<Exact>),
}

/// A value and its exact form in its source's own JSON (see
/// [`Value::Exact`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Exact {
    /// What the grid shows, sorts and filters by, and what CSV and plain
    /// copies write: never itself a [`Value::Exact`].
    pub shown: Value,
    /// The value as one JSON value in the source's own terms (for
    /// MongoDB, Extended JSON: `{"$oid": "…"}`, `{"$numberLong": "5"}`),
    /// written in its place in a JSON or JSON Lines export so that the
    /// source reads it back as the same value and type.
    pub json: Box<str>,
}

impl Value {
    /// Builds a [`Value::Text`].
    pub fn text(s: impl Into<Box<str>>) -> Self {
        Self::Text(s.into())
    }

    /// A [`Value::Exact`] showing `shown`, written to JSON as `json`.
    pub fn exact(shown: Value, json: impl Into<Box<str>>) -> Self {
        Self::Exact(Box::new(Exact {
            shown: shown.plain().clone(),
            json: json.into(),
        }))
    }

    /// The value as shown: [`Exact::shown`] for a [`Value::Exact`], else
    /// the value itself. Code that looks at what kind of value a cell
    /// holds (a number, a date) looks at this.
    pub fn plain(&self) -> &Value {
        match self {
            Self::Exact(e) => &e.shown,
            v => v,
        }
    }

    /// `true` for a cell without a value: SQL `NULL`, or a field the row
    /// doesn't have ([`Value::Absent`]).
    pub fn is_null(&self) -> bool {
        matches!(self.plain(), Self::Null | Self::Absent)
    }

    /// `true` for a field the row doesn't have ([`Value::Absent`]).
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    /// Approximate memory this value uses, in bytes (the 24-byte value itself
    /// plus heap payload). Used to cap result memory.
    pub fn heap_size(&self) -> usize {
        let payload = match self {
            Self::Decimal(s)
            | Self::Text(s)
            | Self::Date(s)
            | Self::Time(s)
            | Self::Timestamp(s)
            | Self::TimestampTz(s)
            | Self::Interval(s)
            | Self::Uuid(s)
            | Self::Json(s)
            | Self::Other(s) => s.len(),
            Self::Bytes(b) => b.len(),
            Self::List(items) => items.iter().map(Self::heap_size).sum(),
            Self::Exact(e) => std::mem::size_of::<Exact>() + e.shown.heap_size() + e.json.len(),
            _ => 0,
        };
        std::mem::size_of::<Self>() + payload
    }

    /// `true` for numeric kinds, which the UI right-aligns.
    pub fn is_numeric(&self) -> bool {
        matches!(
            self.plain(),
            Self::Int(_) | Self::UInt(_) | Self::Float(_) | Self::Decimal(_)
        )
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Text(v.into())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::Text(v.into_boxed_str())
    }
}
impl From<Vec<u8>> for Value {
    fn from(v: Vec<u8>) -> Self {
        Self::Bytes(v.into_boxed_slice())
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Self::Null, Into::into)
    }
}

/// Maximum number of bytes rendered for a [`Value::Bytes`] before eliding.
const MAX_HEX_BYTES: usize = 64;

impl fmt::Display for Value {
    /// Single-line display form used by the results grid and plain exports.
    /// `NULL` renders as `NULL`; the UI styles it separately. An absent
    /// field renders as nothing.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("NULL"),
            Self::Absent => Ok(()),
            Self::Exact(e) => e.shown.fmt(f),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::UInt(u) => write!(f, "{u}"),
            Self::Float(x) => write!(f, "{x}"),
            Self::Decimal(s)
            | Self::Text(s)
            | Self::Date(s)
            | Self::Time(s)
            | Self::Timestamp(s)
            | Self::TimestampTz(s)
            | Self::Interval(s)
            | Self::Uuid(s)
            | Self::Json(s)
            | Self::Other(s) => f.write_str(s),
            Self::Bytes(b) => {
                f.write_str("\\x")?;
                for byte in b.iter().take(MAX_HEX_BYTES) {
                    write!(f, "{byte:02x}")?;
                }
                if b.len() > MAX_HEX_BYTES {
                    write!(f, "… ({} bytes)", b.len())?;
                }
                Ok(())
            }
            Self::List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
        }
    }
}

/// One result row.
pub type Row = Box<[Value]>;

/// Metadata for one result column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// Column name or label as returned by the database.
    pub name: String,
    /// Database type name as reported by the driver (e.g. `varchar(255)`),
    /// empty when unknown.
    pub type_name: String,
}

impl Column {
    /// Creates a column.
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_is_24_bytes() {
        assert_eq!(std::mem::size_of::<Value>(), 24);
    }

    #[test]
    fn display_forms() {
        assert_eq!(Value::Null.to_string(), "NULL");
        assert_eq!(Value::from(42i64).to_string(), "42");
        assert_eq!(Value::from(vec![0xde, 0xad]).to_string(), "\\xdead");
        let list = Value::List(vec![Value::Int(1), Value::Null].into_boxed_slice());
        assert_eq!(list.to_string(), "[1, NULL]");
        assert_eq!(Value::from(None::<i64>), Value::Null);
        assert_eq!(Value::Absent.to_string(), "");
        assert!(Value::Absent.is_null() && Value::Absent.is_absent());
        assert!(!Value::Null.is_absent());
        let long = Value::exact(Value::Int(5), r#"{"$numberLong": "5"}"#);
        assert_eq!(long.to_string(), "5");
        assert!(long.is_numeric() && !long.is_null());
        assert_eq!(long.plain(), &Value::Int(5));
        // Never nested.
        assert_eq!(Value::exact(long.clone(), "5").plain(), &Value::Int(5));
        assert!(Value::exact(Value::Null, r#"{"$undefined": true}"#).is_null());
    }

    #[test]
    fn long_bytes_are_elided() {
        let v = Value::from(vec![0u8; 100]);
        assert!(v.to_string().ends_with("… (100 bytes)"));
    }
}
