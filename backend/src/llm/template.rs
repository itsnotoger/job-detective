//! `{{variable}}` template resolution for the `.config` prompt files (D11,
//! plan 0128).
//!
//! The prompt files under `backend/.config` are raw-read at startup (the file
//! bytes ARE the prompt) and may carry `{{variable}}` placeholders that are
//! resolved at assembly time by their use site. This module is the PURE
//! resolution + validation mechanism — no I/O, no `AppState`, unit-tested.
//!
//! Two rules (D11):
//! - **Assembly time:** a placeholder PRESENT in the file but NOT resolved by
//!   the use site is a raw error (fail loud — never a silent pass-through).
//! - **Startup:** each use site declares the variables it REQUIRES; a required
//!   variable absent from its file is a startup panic (wired in `main.rs`).
//!
//! An empty value substitutes the empty string — the user owns the layout, so
//! an empty background leaves the user's label (D11, accepted).

use std::collections::HashMap;

/// A placeholder in the template whose variable has no value in the resolver's
/// `values`. The use site must resolve every placeholder present in the file —
/// a missing value is a configuration error, never a silent pass-through (the
/// D11 assembly-time rule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedVariable {
    pub variable: String,
}

impl std::fmt::Display for UnresolvedVariable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unresolved template variable: {{{{{}}}}}", self.variable)
    }
}

impl std::error::Error for UnresolvedVariable {}

/// Scan `template` for `{{variable}}` placeholders and return their names in
/// order of first appearance, de-duplicated.
///
/// A placeholder is the exact `{{name}}` form: `{{` followed by the name (any
/// bytes up to the next `}}`) and `}}`. The name is taken verbatim — no
/// whitespace trimming — so the convention is `{{variable}}` with no interior
/// spaces. A `{{` with no matching `}}` is not a well-formed placeholder; the
/// scan stops there and treats the remainder as literal.
pub fn placeholder_names(template: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        let after_open = &rest[open + 2..];
        match after_open.find("}}") {
            Some(close) => {
                let name = &after_open[..close];
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
                rest = &after_open[close + 2..];
            }
            None => {
                // No closing `}}` — malformed; stop scanning (the remainder is
                // literal, handled by the caller).
                break;
            }
        }
    }
    names
}

/// Resolve every `{{variable}}` placeholder in `template` using `values`.
///
/// - A placeholder with a value in `values` is replaced by that value (an
///   empty value substitutes the empty string).
/// - A placeholder with NO value in `values` is an [`UnresolvedVariable`]
///   error (fail loud — D11 assembly-time rule; never a silent pass-through).
/// - Text outside placeholders is preserved byte-for-byte. Substitution is
///   single-pass: a value that itself contains `{{...}}` is inserted verbatim,
///   not re-expanded. A `{{` with no matching `}}` is literal (passed through).
///
/// Pure: no I/O; the only allocation is the output string and the returned
/// error.
pub fn resolve(template: &str, values: &HashMap<String, String>) -> Result<String, UnresolvedVariable> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        // Literal text before the `{{`.
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 2..];
        match after_open.find("}}") {
            Some(close) => {
                let name = &after_open[..close];
                match values.get(name) {
                    Some(value) => out.push_str(value),
                    None => return Err(UnresolvedVariable { variable: name.to_string() }),
                }
                rest = &after_open[close + 2..];
            }
            None => {
                // No closing `}}`: the `{{` is literal; append it and the
                // remainder as-is, then stop scanning.
                out.push_str("{{");
                out.push_str(after_open);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// The required-variable presence check used at startup (`main.rs`): return the
/// names of `required` variables that are ABSENT from `template` (i.e., whose
/// `{{var}}` placeholder does not appear). An empty result means every required
/// variable is present. The caller (startup) panics on a non-empty result,
/// naming the missing variables — same convention as the missing-file panics.
pub fn missing_required<'a>(template: &str, required: &[&'a str]) -> Vec<&'a str> {
    let present = placeholder_names(template);
    required.iter().filter(|r| !present.iter().any(|p| p == *r)).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn resolves_a_single_placeholder() {
        let out = resolve("Hello {{name}}!", &values(&[("name", "world")])).unwrap();
        assert_eq!(out, "Hello world!");
    }

    #[test]
    fn resolves_multiple_distinct_placeholders() {
        let out = resolve("A={{a}} B={{b}}", &values(&[("a", "1"), ("b", "2")])).unwrap();
        assert_eq!(out, "A=1 B=2");
    }

    #[test]
    fn repeats_a_placeholder_its_value_each_time() {
        let out = resolve("{{x}}-{{x}}", &values(&[("x", "v")])).unwrap();
        assert_eq!(out, "v-v");
    }

    #[test]
    fn empty_value_substitutes_empty() {
        // D11: an empty value substitutes the empty string — the user's label
        // remains (the layout is user-owned, the code no longer omits it).
        let out = resolve("[{{name}}]", &values(&[("name", "")])).unwrap();
        assert_eq!(out, "[]");
    }

    #[test]
    fn no_placeholders_returns_the_template_unchanged() {
        let out = resolve("plain text, no vars", &values(&[])).unwrap();
        assert_eq!(out, "plain text, no vars");
    }

    #[test]
    fn empty_template_resolves_to_empty() {
        assert_eq!(resolve("", &values(&[])).unwrap(), "");
    }

    #[test]
    fn unresolved_placeholder_is_an_error_naming_the_variable() {
        let err = resolve("A={{a}} B={{b}}", &values(&[("a", "1")])).unwrap_err();
        assert_eq!(err, UnresolvedVariable { variable: "b".to_string() });
        assert!(err.to_string().contains("{{b}}"), "error names the variable: {err}");
    }

    #[test]
    fn extra_values_not_in_the_template_are_ignored() {
        // The template uses only {{a}}; the extra value {{c}} is not required.
        let out = resolve("{{a}}", &values(&[("a", "1"), ("c", "3")])).unwrap();
        assert_eq!(out, "1");
    }

    #[test]
    fn a_value_containing_placeholder_syntax_is_not_re_resolved() {
        // Single-pass substitution: a value that itself contains {{...}} is
        // inserted verbatim, not re-expanded.
        let out = resolve("{{a}}", &values(&[("a", "{{b}}")])).unwrap();
        assert_eq!(out, "{{b}}");
    }

    #[test]
    fn malformed_open_brace_without_close_is_literal() {
        // A `{{` with no matching `}}` passes through unchanged (literal).
        let out = resolve("price: {{", &values(&[])).unwrap();
        assert_eq!(out, "price: {{");
    }

    #[test]
    fn placeholder_names_extracts_in_first_appearance_order() {
        assert_eq!(placeholder_names("{{a}} mid {{b}} tail {{a}} again"), vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn placeholder_names_is_empty_without_placeholders() {
        assert!(placeholder_names("no vars here").is_empty());
    }

    #[test]
    fn missing_required_reports_only_absent_vars() {
        let template = "has {{user_background}} and {{questions}}";
        assert!(missing_required(template, &["user_background", "questions"]).is_empty());
        let missing = missing_required(template, &["user_background", "nope"]);
        assert_eq!(missing, vec!["nope"]);
    }

    #[test]
    fn missing_required_empty_template_missing_all() {
        assert_eq!(missing_required("", &["a", "b"]), vec!["a", "b"]);
    }
}
