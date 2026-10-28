//! The derive background contracts (the sign-off boundary): D5 (the draft
//! incorporates the recorded answer), D6 (the approved background reaches the
//! System message sent to the provider, observed via the `[MOCK_ECHO_SYSTEM]`
//! seam), and D7 (the draft uses the request `background` body, not the saved
//! row; a missing `background` 400s) — plan 0048 inc 4, plan 0109 inc 5.
use super::*;

/// 9. D5 happy path (plan 0048 inc 4): `POST /calibration/derive` (mock)
///    returns a draft that INCORPORATES the recorded answer — the recorded Q&A
///    reaches the LLM and round-trips into the draft (the re-derive half of the
///    sign-off boundary). Mock-determinism contract: a single `[System, User]`
///    call with no Assistant message → the mock echoes the LAST User message,
///    which carries the recorded answers + current background, so the draft is
///    a pure function that CONTAINS the recorded question and answer. The
///    non-write guarantee is pinned separately (test 3); here we also assert it
///    (the draft is a proposal, NOT persisted).
#[tokio::test]
async fn calibration_derive_draft_incorporates_recorded_answer() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Record an answer the derive will read.
    let question = "0048 inc4 happy path question";
    let answer = "0048 inc4 happy path answer";
    let q_id = record_question(&client, &base_url, question, answer).await;

    // Capture the `default` background BEFORE the derive (read-only).
    let before = get_default_background(&client, &base_url).await;

    // The `background` body field (plan 0109 inc 5, D7): the editor's current
    // text — what the user is looking at, not the saved row.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": "0048 inc4 happy path background" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    // Happy path: the draft is non-empty AND incorporates the recorded Q&A
    // (the recorded answer reached the LLM and came back in the draft).
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");
    assert!(
        draft.contains(question),
        "the draft INCORPORATES the recorded question (the Q&A reached the LLM): {draft}"
    );
    assert!(draft.contains(answer), "the draft INCORPORATES the recorded answer (the Q&A reached the LLM): {draft}");

    // Sign-off boundary: the draft is a proposal — the `default` background is
    // byte-identical after the derive (no auto-save).
    let after = get_default_background(&client, &base_url).await;
    assert_eq!(
        before, after,
        "derive must NOT write user_background (the default key must be \
         byte-identical before and after)"
    );

    // Cleanup: delete the recorded row via the public DELETE endpoint (the
    // global library is not ours to leave rows in).
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");
}

/// 10. D6 (plan 0048 inc 4): the approved user background reaches the
///     provider's System message. The System message is NOT persisted to the
///     DB (only the system prompt is un-stored), so the mock's
///     `[MOCK_ECHO_SYSTEM]` seam — which echoes the received System message
///     text back as the assistant reply — is the ONLY observable. The test
///     sets a unique sentinel background under the `default` key (the same key
///     `load_user_background` reads for `build_messages`), chats with the echo
///     trigger, and asserts the assistant reply CONTAINS the sentinel. Teardown
///     is RAII: `BkgGuard` restores the `default` background to its exact
///     pre-test state (row absent/present + content) and `ConvGuard` deletes
///     the server-generated conversation (messages first) — success or panic —
///     so no orphan data remains.
#[tokio::test]
async fn background_reaches_provider_system_message() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // Capture the EXACT prior state of the `default` background (row absent →
    // None; present → Some(content)) so teardown restores it precisely.
    let prior_default: Option<String> =
        sqlx::query_scalar!("SELECT content FROM user_background WHERE key = 'default'")
            .fetch_optional(&pool)
            .await
            .expect("reading the prior default background succeeds");
    let _bkg_guard = BkgGuard::new(prior_default);

    // Set a unique sentinel background under the `default` key (the same key
    // the LLM path reads) via the public PUT endpoint.
    const SENTINEL: &str = "ZZ_BG_SENTINEL_0048";
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/user-background"), &json!({ "content": SENTINEL })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    assert_eq!(
        get_default_background(&client, &base_url).await,
        SENTINEL,
        "the sentinel background is stored under the default key"
    );

    // Chat with the echo trigger: the mock echoes the received System message
    // (which carries the background) back as the assistant reply.
    let chat: Value = post_run(
        &client,
        &base_url,
        &json!({
            "message": "[MOCK_ECHO_SYSTEM]",
            "model_id": "test-model",
        }),
    )
    .await;
    let conv_id = chat["conversation_id"].as_str().expect("the chat response carries a conversation_id").to_string();
    // Arm the conversation guard immediately: even if a later assert fails, the
    // server-generated conversation is deleted on drop (no orphan row).
    let _conv_guard = ConvGuard::new(conv_id);

    let reply = chat["reply"].as_str().expect("the chat response carries a reply string").to_string();
    assert!(
        reply.contains(SENTINEL),
        "the approved background must reach the provider's System message \
         (the echoed assistant reply must contain the sentinel): {reply}"
    );

    // Teardown is RAII: `_bkg_guard` restores the `default` background to its
    // exact prior state and `_conv_guard` deletes the conversation (messages
    // first) on drop — success or panic. No orphan data remains.
}

/// 11. D7 (plan 0109 inc 5): `POST /calibration/derive` computes the draft
///     from the request's `background` body text — what the user is looking
///     at in the editor — NOT the saved row. The saved row gets a unique
///     sentinel (the text the OLD DB-reading code would have used); the body
///     carries different text. Mock-determinism contract: the mock echoes the
///     LAST User message byte-for-byte, so the draft must CONTAIN the body
///     text and NOT the saved-row sentinel (no DB fallback). Teardown is
///     RAII: `BkgGuard` restores the `default` background to its exact prior
///     state (success or panic), and the recorded question row is deleted via
///     the public DELETE endpoint BEFORE the draft asserts, so a failed
///     derive assert cannot orphan it.
#[tokio::test]
async fn calibration_derive_uses_body_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // Capture the EXACT prior state of the `default` background (row absent →
    // None; present → Some(content)) so teardown restores it precisely.
    let prior_default: Option<String> =
        sqlx::query_scalar!("SELECT content FROM user_background WHERE key = 'default'")
            .fetch_optional(&pool)
            .await
            .expect("reading the prior default background succeeds");
    let _bkg_guard = BkgGuard::new(prior_default);

    // Saved row: a unique sentinel — the text a DB-reading implementation
    // would have used. It must NOT reach the draft.
    const SAVED: &str = "ZZ_SAVED_ROW_0109";
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/user-background"), &json!({ "content": SAVED })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");

    // A recorded question so the answers section is non-empty (the two
    // sections of the User message stay distinguishable in the echo).
    let q_id = record_question(&client, &base_url, "D7 body question", "D7 body answer").await;

    // Body text: different from the saved row — the editor's current text.
    const BODY: &str = "ZZ_BODY_TEXT_0109";
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": BODY }),
    )
    .await;

    // Delete the recorded row BEFORE asserting — a failed derive assert must
    // not leave an orphan in the global library.
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");

    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();
    assert!(
        draft.contains(BODY),
        "the draft must contain the BODY background (what the user is looking \
         at), not the saved row: {draft}"
    );
    assert!(!draft.contains(SAVED), "the draft must NOT contain the saved-row background (no DB fallback): {draft}");

    // Teardown is RAII: `_bkg_guard` restores the `default` background to its
    // exact prior state on drop (success or panic).
}

/// 12. D7 (plan 0109 inc 5): a missing `background` 400s and NAMES
///     `background` — checked before any lookup (no DB fallback, so no job or
///     background row needs to exist).
#[tokio::test]
async fn calibration_derive_missing_background_400s() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // model_id present, background absent → 400 naming background.
    let (status, drv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive"), &json!({ "model_id": "test-model" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "body: {drv}");
    let err = drv["error"].as_str().expect("the 400 carries an error string");
    assert!(err.contains("background"), "the 400 must name background: {err}");
}
