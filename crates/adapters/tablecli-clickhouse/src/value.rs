//! ClickHouse JSON values to tablecli values, by column type.

use serde_json::Value as Json;
use tablecli_core::Value;

/// `Nullable(LowCardinality(String))` → `String`.
fn base(ty: &str) -> &str {
    let mut t = ty.trim();
    loop {
        let inner = ["Nullable(", "LowCardinality("]
            .iter()
            .find_map(|w| t.strip_prefix(w).and_then(|r| r.strip_suffix(')')));
        match inner {
            Some(i) => t = i.trim(),
            None => return t,
        }
    }
}

/// A cell of a column of type `ty`.
pub(crate) fn convert(v: Json, ty: &str) -> Value {
    if v.is_null() {
        return Value::Null;
    }
    let t = base(ty);
    let name = t.split('(').next().unwrap_or(t);
    match (name, v) {
        ("Bool", Json::Bool(b)) => Value::Bool(b),
        ("Date" | "Date32", Json::String(s)) => Value::Date(s.into()),
        ("DateTime" | "DateTime64", Json::String(s)) => Value::Timestamp(s.into()),
        ("UUID", Json::String(s)) => Value::Uuid(s.into()),
        (n, Json::String(s)) if n.starts_with("Decimal") || n.contains("Int") => {
            // 128/256-bit integers and decimals arrive as strings.
            Value::Decimal(s.into())
        }
        (n, Json::String(s)) if n.starts_with("Float") => s
            .parse::<f64>()
            .map_or_else(|_| Value::text(s), Value::Float),
        ("Array" | "Map" | "Tuple" | "JSON" | "Object" | "Nested" | "Variant" | "Dynamic", v) => {
            Value::Json(v.to_string().into())
        }
        (_, Json::String(s)) => Value::text(s),
        (_, Json::Bool(b)) => Value::Bool(b),
        (_, Json::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                Value::UInt(u)
            } else {
                Value::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        (_, other) => Value::Json(other.to_string().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_by_type() {
        assert_eq!(convert(json!(5), "UInt8"), Value::Int(5));
        assert_eq!(convert(json!(u64::MAX), "UInt64"), Value::UInt(u64::MAX));
        assert_eq!(
            convert(json!("170141183460469231731687303715884105727"), "Int128"),
            Value::Decimal("170141183460469231731687303715884105727".into())
        );
        assert_eq!(
            convert(json!("12.50"), "Decimal(10, 2)"),
            Value::Decimal("12.50".into())
        );
        assert_eq!(convert(json!(null), "Nullable(String)"), Value::Null);
        assert_eq!(
            convert(json!("x"), "LowCardinality(Nullable(String))"),
            Value::text("x")
        );
        assert_eq!(
            convert(json!("2026-11-16 10:00:00"), "DateTime('UTC')"),
            Value::Timestamp("2026-11-16 10:00:00".into())
        );
        assert_eq!(
            convert(json!([1, 2]), "Array(UInt8)"),
            Value::Json("[1,2]".into())
        );
        assert_eq!(
            convert(json!("inf"), "Float64"),
            Value::Float(f64::INFINITY)
        );
        assert_eq!(convert(json!(true), "Bool"), Value::Bool(true));
    }
}
