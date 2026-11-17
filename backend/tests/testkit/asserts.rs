//! Free-standing assert primitives (plan 0134 I2 / D2).
//!
//! Field-VALUE asserts for endpoints that are not conversation trees
//! (/tools, /models, /query, /user-background, /validate, /applications,
//! …): the test fetches the body itself (testkit HTTP free fns) and
//! asserts on it here. Tree-shaped assertions live on the tree DSL
//! instead — `TreeSpec::expect_field` (execute-time, per op) and
//! `Tree::assert_field` (post-grow, over the final detail snapshot).
//!
//! Boundary: only field-VALUE assertions. Structural asserts (length,
//! type — e.g. `body["bags"].as_array().unwrap().len() == 4`) are not
//! field values and stay hand-rolled in the test.
//!
//! Pointer convention: RFC 6901 JSON pointer (root `""`, arrays by
//! numeric index — `/bags/0/name`; `~0`/`~1` escapes).

use reqwest::StatusCode;
use serde_json::Value;

/// Resolve an RFC 6901 JSON pointer against a JSON body.
///
/// The ONE shared pointer-resolution helper for every field-assert
/// surface (this module's [`field`], `TreeSpec::expect_field`'s grow
/// arm, and `Tree::assert_field`). `""` resolves to the whole body;
/// each `/`-separated token is an object member name or an array
/// index; `~1` unescapes to `/` and `~0` to `~` (in that order, per
/// RFC 6901 §4.2). Returns `None` if any token fails to resolve
/// (missing member, out-of-range index, or a non-container
/// intermediate) — callers treat `None` as "field absent", which is
/// itself an assertion failure (no fallback).
pub(super) fn resolve_pointer<'a>(body: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer.is_empty() {
        return Some(body);
    }
    let mut cur = body;
    for token in pointer.strip_prefix('/')?.split('/') {
        // Escape order per RFC 6901: `~1` → `/` first, then `~0` → `~`.
        let token = token.replace("~1", "/").replace("~0", "~");
        cur = match cur {
            Value::Object(map) => map.get(&token)?,
            Value::Array(arr) => arr.get(token.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Assert that the value at RFC 6901 JSON pointer `pointer` in `body`
/// equals `expected` (plan 0134 I2 / D2).
///
/// Field-VALUE only — structural asserts (length/type) stay
/// hand-rolled. Fails with the pointer, the expected and actual
/// values, and the whole body — never a bare `assert_eq!`. A pointer
/// that does not resolve is itself a failure (the expected field is
/// absent).
pub fn field(body: &Value, pointer: &str, expected: &Value) {
    match resolve_pointer(body, pointer) {
        None => panic!("asserts::field: pointer '{pointer}' not found in body\n  body: {body}"),
        Some(actual) if actual != expected => {
            panic!("asserts::field: pointer '{pointer}'\n  expected: {expected}\n  actual:   {actual}\n  body: {body}")
        }
        Some(_) => {}
    }
}

/// Assert that a raw HTTP response carried status `expected` (plan
/// 0134 I2 / D2 — the free-standing half of D3, for non-tree
/// endpoints).
///
/// Fails with the expected and actual status — never a bare
/// `assert_eq!`.
pub fn status(got: StatusCode, expected: StatusCode) {
    if got != expected {
        panic!("asserts::status: got {got}, expected {expected}");
    }
}
