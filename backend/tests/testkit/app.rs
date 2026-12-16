use reqwest::{Client, StatusCode};
use serde_json::Value;

use super::asserts;
use super::http::{delete_json_status, get_parsed, post_json_status, put_json_status};

#[derive(Debug, Clone)]
pub struct AppSeed {
    company_name: String,
    job_title: String,
    action_state: String,
    outcome: Option<String>,
    verdict_score: f64,
    company_score: f64,
    boilerplate: String,
    integrity: String,
    energy_draw: String,
    normalized_role: String,
    seniority: String,
    work_arrangement: String,
    employment_type: String,
    location: String,
    job_description_text: String,
    discovery_source: String,
    next_action: Option<String>,
    applicants: Option<i64>,
}

impl AppSeed {
    pub fn new(company_name: impl Into<String>) -> Self {
        Self {
            company_name: company_name.into(),
            job_title: "seed role".to_string(),
            action_state: "to_apply".to_string(),
            outcome: None,
            verdict_score: 5.0,
            company_score: 5.0,
            boilerplate: "medium".to_string(),
            integrity: "mixed".to_string(),
            energy_draw: "medium".to_string(),
            normalized_role: "seed role".to_string(),
            seniority: "general".to_string(),
            work_arrangement: "remote".to_string(),
            employment_type: "full_time".to_string(),
            location: "Seed City".to_string(),
            job_description_text: "Seed JD text".to_string(),
            discovery_source: "other".to_string(),
            next_action: None,
            applicants: None,
        }
    }

    pub fn job_title(mut self, job_title: impl Into<String>) -> Self {
        self.job_title = job_title.into();
        self
    }

    pub fn action_state(mut self, action_state: impl Into<String>) -> Self {
        self.action_state = action_state.into();
        self
    }

    pub fn outcome(mut self, outcome: impl Into<String>) -> Self {
        self.outcome = Some(outcome.into());
        self
    }

    pub fn company_score(mut self, company_score: f64) -> Self {
        self.company_score = company_score;
        self
    }

    pub fn verdict_score(mut self, verdict_score: f64) -> Self {
        self.verdict_score = verdict_score;
        self
    }

    pub fn discovery_source(mut self, discovery_source: impl Into<String>) -> Self {
        self.discovery_source = discovery_source.into();
        self
    }

    pub fn employment_type(mut self, employment_type: impl Into<String>) -> Self {
        self.employment_type = employment_type.into();
        self
    }

    pub fn applicants(mut self, applicants: i64) -> Self {
        self.applicants = Some(applicants);
        self
    }

    pub fn next_action(mut self, next_action: impl Into<String>) -> Self {
        self.next_action = Some(next_action.into());
        self
    }

    pub fn body(&self) -> Value {
        let mut body = serde_json::Map::new();
        for (key, value) in [
            ("company_name", Value::String(self.company_name.clone())),
            ("job_title", Value::String(self.job_title.clone())),
            ("action_state", Value::String(self.action_state.clone())),
            ("verdict_score", Value::from(self.verdict_score)),
            ("company_score", Value::from(self.company_score)),
            ("boilerplate", Value::String(self.boilerplate.clone())),
            ("integrity", Value::String(self.integrity.clone())),
            ("energy_draw", Value::String(self.energy_draw.clone())),
            ("normalized_role", Value::String(self.normalized_role.clone())),
            ("seniority", Value::String(self.seniority.clone())),
            ("work_arrangement", Value::String(self.work_arrangement.clone())),
            ("employment_type", Value::String(self.employment_type.clone())),
            ("location", Value::String(self.location.clone())),
            ("job_description_text", Value::String(self.job_description_text.clone())),
            ("discovery_source", Value::String(self.discovery_source.clone())),
        ] {
            body.insert(key.to_string(), value);
        }
        for (key, value) in [
            ("outcome", self.outcome.clone().map(Value::String)),
            ("next_action", self.next_action.clone().map(Value::String)),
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
    let (status, text) = get_parsed(client, &format!("{base_url}/applications/{app_id}")).await;
    asserts::status(status, StatusCode::OK);
    let live_revision = text["revision"].as_i64().expect("the fetched application row carries a revision");
    let mut guarded = body.clone();
    guarded
        .as_object_mut()
        .expect("the bump body is a JSON object")
        .insert("observed_revision".to_string(), Value::from(live_revision));
    let (status, text) = put_json_status(client, &format!("{base_url}/applications/{app_id}"), &guarded).await;
    let resp: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("the update response is valid JSON ({e}): {text}"));
    asserts::status(status, StatusCode::OK);
    resp
}
