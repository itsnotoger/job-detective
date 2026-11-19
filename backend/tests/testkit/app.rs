//! Application setup over the public HTTP API (plan 0134 I7 / D10).
//!
//! Consolidates the four local helper families that previously duplicated the
//! `applications` endpoints per test module (`create_app` / `delete_app` /
//! `linked_app_ids` / the bump variants in conversation_applications,
//! job_links, app_refetch, and run_continuation). The free functions are
//! the canonical layer; [`Forest`](super::forest::Forest) re-exposes the
//! cleanup-registering subset as methods.

use reqwest::{Client, StatusCode};
use serde_json::Value;

use super::asserts;
use super::http::{delete_json_status, get_parsed, post_json_status, put_json_status};

// ── AppSeed ────────────────────────────────────────────────────────────

/// A builder for a `POST /applications` body.
///
/// `company` is the only required field (the endpoint rejects a body without
/// it); every other setter is optional and uses OMIT semantics — a `None`
/// never emits a key. Explicit null-clears (the tri-state contract) are not
/// expressible through this builder; those endpoint tests keep their raw
/// `json!` bodies.
///
/// ```ignore
/// AppSeed::new("Acme").job_title("Backend Engineer").company_score(4)
/// ```
#[derive(Debug, Clone)]
pub struct AppSeed {
    company: String,
    job_title: Option<String>,
    company_score: Option<i64>,
    llm_score: Option<i64>,
    source: Option<String>,
    reasons: Option<String>,
    job_type: Option<String>,
    /// A JSON-encoded string (e.g. `"{\"referrals\": 2}"`), NOT an object —
    /// the column is TEXT carrying JSON.
    extra_stats: Option<String>,
    score: Option<i64>,
    applicants: Option<i64>,
}

impl AppSeed {
    pub fn new(company: impl Into<String>) -> Self {
        Self {
            company: company.into(),
            job_title: None,
            company_score: None,
            llm_score: None,
            source: None,
            reasons: None,
            job_type: None,
            extra_stats: None,
            score: None,
            applicants: None,
        }
    }

    pub fn job_title(mut self, job_title: impl Into<String>) -> Self {
        self.job_title = Some(job_title.into());
        self
    }

    pub fn company_score(mut self, company_score: i64) -> Self {
        self.company_score = Some(company_score);
        self
    }

    pub fn llm_score(mut self, llm_score: i64) -> Self {
        self.llm_score = Some(llm_score);
        self
    }

    pub fn source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    pub fn reasons(mut self, reasons: impl Into<String>) -> Self {
        self.reasons = Some(reasons.into());
        self
    }

    pub fn job_type(mut self, job_type: impl Into<String>) -> Self {
        self.job_type = Some(job_type.into());
        self
    }

    pub fn extra_stats(mut self, extra_stats: impl Into<String>) -> Self {
        self.extra_stats = Some(extra_stats.into());
        self
    }

    pub fn score(mut self, score: i64) -> Self {
        self.score = Some(score);
        self
    }

    pub fn applicants(mut self, applicants: i64) -> Self {
        self.applicants = Some(applicants);
        self
    }

    /// Build the `POST /applications` body: `company` always, every optional
    /// field only when set (a `None` never emits a key). Borrows (`&self`)
    /// so the seed stays reusable across calls.
    pub fn body(&self) -> Value {
        let mut body = serde_json::Map::new();
        body.insert("company".to_string(), Value::String(self.company.clone()));
        for (key, value) in [
            ("job_title", self.job_title.clone().map(Value::String)),
            ("company_score", self.company_score.map(Value::from)),
            ("llm_score", self.llm_score.map(Value::from)),
            ("source", self.source.clone().map(Value::String)),
            ("reasons", self.reasons.clone().map(Value::String)),
            ("job_type", self.job_type.clone().map(Value::String)),
            ("extra_stats", self.extra_stats.clone().map(Value::String)),
            ("score", self.score.map(Value::from)),
            ("applicants", self.applicants.map(Value::from)),
        ] {
            if let Some(v) = value {
                body.insert(key.to_string(), v);
            }
        }
        Value::Object(body)
    }
}

// ── Free functions ─────────────────────────────────────────────────────

/// Create an application via the public `POST /applications` API and return
/// its id. Asserts 200. The created row starts at revision 1.
pub async fn seed_app(client: &Client, base_url: &str, seed: AppSeed) -> String {
    let (status, text) = post_json_status(client, &format!("{base_url}/applications"), &seed.body()).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the create response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    resp["id"].as_str().expect("the create response carries an id").to_string()
}

/// Delete an application via the public `DELETE /applications/:id` API and
/// return the response body. Asserts 200 AND `/status == "deleted"` (the
/// stricter of the two historical local definitions; every current call
/// site's response already carries it). Linked rows cascade.
pub async fn delete_app(client: &Client, base_url: &str, app_id: &str) -> Value {
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/applications/{app_id}"), &serde_json::json!({})).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the delete response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    asserts::field(&resp, "/status", &Value::String("deleted".to_string()));
    resp
}

/// The ids of the applications linked to a conversation, in list order
/// (`GET /conversations/:id/applications`). Asserts 200. The endpoint
/// returns FULL application rows (each carries `id`).
pub async fn linked_app_ids(client: &Client, base_url: &str, conv_id: &str) -> Vec<String> {
    let (status, value) = get_parsed(client, &format!("{base_url}/conversations/{conv_id}/applications")).await;
    asserts::status(status, StatusCode::OK);
    value
        .as_array()
        .expect("the linked-applications response is an array")
        .iter()
        .map(|row| row["id"].as_str().expect("each linked application row carries an id").to_string())
        .collect()
}

/// Update an application via the public `PUT /applications/:id` API and
/// return the response body. Asserts 200.
///
/// The body is a raw `&Value` deliberately (NOT [`AppSeed`]): AppSeed always
/// emits `company`, which would change the wire body of callers that bump a
/// single other field. A body that changes no fields returns
/// `fields_updated == 0` and does NOT bump the revision; any real change
/// bumps the revision by one.
pub async fn bump_app(client: &Client, base_url: &str, app_id: &str, body: &Value) -> Value {
    let (status, text) = put_json_status(client, &format!("{base_url}/applications/{app_id}"), body).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the update response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    resp
}
