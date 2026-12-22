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

/// The items of the array `key` of `value`; none when it is no array.
#[must_use]
pub fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    field(value, key).as_array().map_or(&[], Vec::as_slice)
}

/// The strings of the array `key` of `value`; anything else in it is passed over.
#[must_use]
pub fn strings(value: &Value, key: &str) -> Vec<String> {
    items(value, key).iter().filter_map(Value::as_str).map(str::to_owned).collect()
}

/// The id of a JSON-RPC request as the key callers name it by.
#[must_use]
pub fn request_key(id: &Value) -> String {
    id.as_str().map_or_else(|| id.to_string(), str::to_owned)
}

/// Moves `key` out of `value`, leaving `null`.
pub fn take(value: &mut Value, key: &str) -> Value {
    value.get_mut(key).map(Value::take).unwrap_or_default()
}
