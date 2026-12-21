//! Reading what a binary says in JSON: a field that is missing or of another kind is an empty one.

use serde_json::Value;

/// The field `key` of `value`; `null` when there is none.
#[must_use]
pub fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// The string `key` of `value`, if it is one.
#[must_use]
pub fn opt_text(value: &Value, key: &str) -> Option<String> {
    field(value, key).as_str().map(str::to_owned)
}

/// The string `key` of `value`; empty when there is none.
#[must_use]
pub fn text(value: &Value, key: &str) -> String {
    opt_text(value, key).unwrap_or_default()
}

/// The whole number `key` of `value`; 0 when there is none.
#[must_use]
pub fn number(value: &Value, key: &str) -> u64 {
    field(value, key).as_u64().unwrap_or(0)
}

/// Whether `key` of `value` is `true`.
#[must_use]
pub fn flag(value: &Value, key: &str) -> bool {
    field(value, key).as_bool().unwrap_or(false)
}

/// Moves `key` out of `value`, leaving `null`.
pub fn take(value: &mut Value, key: &str) -> Value {
    value.get_mut(key).map(Value::take).unwrap_or_default()
}
