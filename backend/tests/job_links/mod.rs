//! Dynamic job links (plan 0044, backend): the `conversation_applications`
//! m2m replaces the single `conversations.application_id` column. This module
//! grows incrementally — Inc 1 lands the bug-first RED test that pins the
//! at-birth validation the creation path is missing; Inc 3 adds the
//! link/unlink/list endpoints; Inc 4 adds the most-recently-active resolver.
//!
//! **Inc 1 — a nonexistent `application_id` at creation must 404 (RED):** the
//! `POST /` creation path (no `conversation_id`) captures
//! `payload.application_id` verbatim (`chat.rs`) and defers the `conversations`
//! INSERT to *after* the LLM call, so a nonexistent job id reaches the
//! `conversations.application_id` FK and 500s with a raw "FOREIGN KEY" body.
//! The test asserts the intended contract — a 404 naming the id, returned
//! before any work — so it is RED until Inc 2 adds the at-birth validation
//! (the `calibration.rs` pattern: reject an unknown `application_id` before
//! doing work).

use reqwest::{Client, StatusCode};
use serde_json::json;

use crate::testkit::{check_backend, get_backend_url, post_json_status};

/// A `POST /` that creates a new conversation (no `conversation_id`) and links
/// it to a NONEXISTENT application must 404 and name the id — the at-birth
/// validation the creation path is missing. RED today (500 with a raw
/// "FOREIGN KEY" body); GREEN once Inc 2 validates the id before the LLM call.
///
/// No tree / no cleanup: in the GREEN state the 404 is returned before any row
/// is written, and in the RED state the failed INSERT rolls the transaction
/// back — no rows persist in either state.
#[tokio::test]
async fn new_conversation_unknown_application_id_404s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing_app_id = uuid::Uuid::new_v4().to_string();

    let (status, text) = post_json_status(
        &client,
        &format!("{base_url}/"),
        &json!({
            "message": "link probe",
            "model_id": "test-model",
            "application_id": missing_app_id,
        }),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown application_id at creation must 404 (not 500 on the FK): {text}"
    );
    assert!(
        text.contains(&missing_app_id),
        "the 404 must name the missing application id: {text}"
    );
}
