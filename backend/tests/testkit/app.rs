use reqwest::{Client, StatusCode};
use serde_json::Value;

use super::asserts;
use super::http::{delete_json_status, get_parsed, post_json_status, put_json_status};

#[derive(Debug, Clone)]
pub struct AppSeed {
    company_name: String,
    job_title: Option<String>,
    action_state: String,
    company_score: Option<f64>,
    verdict_score: Option<f64>,
    discovery_source: Option<String>,
    employment_type: Option<String>,
    applicants: Option<i64>,
}

impl AppSeed {
    pub fn new(company_name: impl Into<String>) -> Self {
        Self {
            company_name: company_name.into(),
            // job_title required by ApplicationInput; default keeps role-agnostic seeds valid.
            job_title: Some("seed role".to_string()),
            action_state: "to_apply".to_string(),
            company_score: None,
            verdict_score: None,
            discovery_source: None,
            employment_type: None,
            applicants: None,
        }
    }

    pub fn job_title(mut self, job_title: impl Into<String>) -> Self {
        self.job_title = Some(job_title.into());
        self
    }

    pub fn action_state(mut self, action_state: impl Into<String>) -> Self {
        self.action_state = action_state.into();
        self
    }

    pub fn company_score(mut self, company_score: f64) -> Self {
        self.company_score = Some(company_score);
        self
    }

    pub fn verdict_score(mut self, verdict_score: f64) -> Self {
        self.verdict_score = Some(verdict_score);
        self
    }

    pub fn discovery_source(mut self, discovery_source: impl Into<String>) -> Self {
        self.discovery_source = Some(discovery_source.into());
        self
    }

    pub fn employment_type(mut self, employment_type: impl Into<String>) -> Self {
        self.employment_type = Some(employment_type.into());
        self
    }

    pub fn applicants(mut self, applicants: i64) -> Self {
        self.applicants = Some(applicants);
        self
    }

    pub fn body(&self) -> Value {
        let mut body = serde_json::Map::new();
        body.insert("company_name".to_string(), Value::String(self.company_name.clone()));
        body.insert("action_state".to_string(), Value::String(self.action_state.clone()));
        for (key, value) in [
            ("job_title", self.job_title.clone().map(Value::String)),
            ("company_score", self.company_score.map(Value::from)),
            ("verdict_score", self.verdict_score.map(Value::from)),
            ("discovery_source", self.discovery_source.clone().map(Value::String)),
            ("employment_type", self.employment_type.clone().map(Value::String)),
            ("applicants", self.applicants.map(Value::from)),
        ] {
            if let Some(v) = value {
                body.insert(key.to_string(), v);
            }
        }
        Value::Object(body)
    }
}

pub async fn seed_app(client: &Client, base_url: &str, seed: AppSeed) -> String {
    let (status, text) = post_json_status(client, &format!("{base_url}/applications"), &seed.body()).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the create response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    resp["id"].as_str().expect("the create response carries an id").to_string()
}

pub async fn delete_app(client: &Client, base_url: &str, app_id: &str) -> Value {
    let (status, text) =
        delete_json_status(client, &format!("{base_url}/applications/{app_id}"), &serde_json::json!({})).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the delete response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    asserts::field(&resp, "/status", &Value::String("deleted".to_string()));
    resp
}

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

pub async fn bump_app(client: &Client, base_url: &str, app_id: &str, body: &Value) -> Value {
    let (status, text) = put_json_status(client, &format!("{base_url}/applications/{app_id}"), body).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the update response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    resp
}
