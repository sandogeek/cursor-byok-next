//! Converts protobuf Value/Struct to JSON.
//!
//! Protobuf numbers are f64. JSON schema constraints such as `minItems` must
//! be integers, so exact integer-valued floats are emitted as JSON integers
//! when they fit in `u64` / `i64` without saturating.

use prost_types::{Struct, Value as ProtoValue, value::Kind};
use serde_json::Value;

pub(crate) fn prost_json(value: &ProtoValue) -> Value {
    match value.kind.as_ref() {
        None | Some(Kind::NullValue(_)) => Value::Null,
        Some(Kind::NumberValue(value)) => json_number(*value),
        Some(Kind::StringValue(value)) => Value::String(value.clone()),
        Some(Kind::BoolValue(value)) => Value::Bool(*value),
        Some(Kind::StructValue(value)) => prost_struct(value),
        Some(Kind::ListValue(value)) => Value::Array(value.values.iter().map(prost_json).collect()),
    }
}

pub(crate) fn prost_struct(value: &Struct) -> Value {
    Value::Object(
        value
            .fields
            .iter()
            .map(|(key, value)| (key.clone(), prost_json(value)))
            .collect(),
    )
}

/// JSON object → `google.protobuf.Struct`, for the one direction the loop needs
/// (tool arguments received as text, sent back inside a canonical message).
///
/// A non-finite number has no protobuf representation and becomes `null`
/// instead of failing the turn; model output decides those numbers.
pub(crate) fn json_struct(value: &Value) -> Struct {
    let mut fields = std::collections::BTreeMap::new();
    if let Value::Object(object) = value {
        for (key, value) in object {
            fields.insert(key.clone(), json_value(value));
        }
    }
    Struct { fields }
}

fn json_value(value: &Value) -> ProtoValue {
    let kind = match value {
        Value::Null => Kind::NullValue(0),
        Value::Bool(value) => Kind::BoolValue(*value),
        Value::Number(number) => Kind::NumberValue(number.as_f64().unwrap_or_default()),
        Value::String(value) => Kind::StringValue(value.clone()),
        Value::Array(values) => Kind::ListValue(prost_types::ListValue {
            values: values.iter().map(json_value).collect(),
        }),
        Value::Object(_) => Kind::StructValue(json_struct(value)),
    };
    ProtoValue { kind: Some(kind) }
}

fn json_number(value: f64) -> Value {
    if let Some(int_value) = crate::saturating::integral_u64(value) {
        return Value::from(int_value);
    }
    if let Some(int_value) = integral_i64(value) {
        return Value::from(int_value);
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// -2^63 and 2^63: `i64`'s range. Exactly representable.
const I64_MIN_LIMIT: f64 = -9_223_372_036_854_775_808.0;
const I64_MAX_LIMIT: f64 = 9_223_372_036_854_775_808.0;

/// Whether `value` is finite with no fractional part. Compares bit patterns
/// instead of the value so the check is exact and `-0.0` counts as integral.
fn is_integral(value: f64) -> bool {
    value.is_finite() && value.trunc().to_bits() == value.to_bits()
}

/// Integral `f64` inside `i64`'s range is exactly representable as `i64`.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "range-checked to [-2^63, 2^63) and integral, so the cast is exact"
)]
fn integral_i64(value: f64) -> Option<i64> {
    if is_integral(value) && (I64_MIN_LIMIT..I64_MAX_LIMIT).contains(&value) {
        Some(value as i64)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_protobuf_integers_serialize_as_json_integers() {
        let value = prost_json(&ProtoValue {
            kind: Some(Kind::NumberValue(2.0)),
        });
        assert_eq!(value, serde_json::json!(2));
        assert_eq!(serde_json::to_string(&value).unwrap(), "2");
    }

    #[test]
    fn non_integer_protobuf_numbers_remain_json_floats() {
        let value = prost_json(&ProtoValue {
            kind: Some(Kind::NumberValue(2.5)),
        });
        assert_eq!(value, serde_json::json!(2.5));
        assert_eq!(serde_json::to_string(&value).unwrap(), "2.5");
    }
}
