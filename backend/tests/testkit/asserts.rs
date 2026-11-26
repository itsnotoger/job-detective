//! Field-VALUE only: structural asserts (length/type) are not field values and stay hand-rolled in the test.

use reqwest::StatusCode;
use serde_json::Value;

pub(super) fn resolve_pointer<'a>(body: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() {
        return Some(body);
    }
    let mut cur = body;
    for token in pointer.strip_prefix('/')?.split('/') {
        let token = token.replace("~1", "/").replace("~0", "~");
        cur = match cur {
            Value::Object(map) => map.get(&token)?,
            Value::Array(arr) => arr.get(token.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

pub fn field(body: &Value, pointer: &str, expected: &Value) {
    match resolve_pointer(body, pointer) {
        None => panic!("asserts::field: pointer '{pointer}' not found in body\n  body: {body}"),
        Some(actual) if actual != expected => {
            panic!("asserts::field: pointer '{pointer}'\n  expected: {expected}\n  actual:   {actual}\n  body: {body}")
        }
        Some(_) => {}
    }
}

pub fn status(got: StatusCode, expected: StatusCode) {
    if got != expected {
        panic!("asserts::status: got {got}, expected {expected}");
    }
}
