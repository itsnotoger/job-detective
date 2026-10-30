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
    // text — what the user is looking at, not the saved row. Scoped to the
    // suite's creator (plan 0122 Inc 2): the derive reads AND flips ONLY
    // 'test' rows — the user's rows are neither pulled into the prompt nor
    // flipped.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": "0048 inc4 happy path background", "created_by": "test" }),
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
///     text back as the assistant reply — is the ONLY observable. The test is
///     READ-ONLY (plan 0122 Inc 2 — never modify real data): it GETs the
///     saved `default` background B (a missing row is empty content), chats
///     with the echo trigger, and asserts the echoed System message ENDS with
///     B and carries the `"User Background:\n"` seam when B is non-empty
///     (System = prompt + `"\n\nUser Background:\n"` + B — messages.rs), or
///     carries NO seam when B is empty. `ConvGuard` deletes the
///     server-generated conversation (messages first) — success or panic — so
///     no orphan data remains.
#[tokio::test]
async fn background_reaches_provider_system_message() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // The saved `default` background B — read-only (a missing row is empty
    // content; the GET endpoint preserves that contract).
    let saved = get_default_background(&client, &base_url).await;

    // Chat with the echo trigger: the mock echoes the received System message
    // (which carries B when non-empty) back as the assistant reply.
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
    if saved.is_empty() {
        assert!(
            !reply.contains("User Background:"),
            "an empty saved background must NOT add the User Background seam \
             to the System message: {reply}"
        );
    } else {
        assert!(
            reply.contains("User Background:\n"),
            "a non-empty saved background must reach the provider's System \
             message (the seam is present): {reply}"
        );
        assert!(
            reply.ends_with(&saved),
            "the echoed System message must END with the saved background B \
             (System = prompt + \"\\n\\nUser Background:\\n\" + B): {reply}"
        );
    }

    // Teardown is RAII: `_conv_guard` deletes the conversation (messages
    // first) on drop — success or panic. The background was never written.
}

/// 11. D7 (plan 0109 inc 5): `POST /calibration/derive` computes the draft
///     from the request's `background` body text — what the user is looking
///     at in the editor — NOT the saved row. Scoped to the suite's creator
///     (plan 0122 Inc 2), the derive reads ONLY the test's own `'test'` row,
///     so the draft is a KNOWN pure function: a single `[System, User]` mock
///     call with no Assistant message echoes the User message byte-for-byte
///     (`"mock llm response for user message: " + User message — mock.rs),
///     and the User message is
///     `"Recorded answers:\n- Q: … A: …\n\nCurrent background:\n" + body`
///     (calibration.rs). The EXACT echo assertion pins "uses body" AND "no DB
///     fallback" in one check (no other question/answer and no saved
///     user_background can appear in the draft). The recorded question row is
///     deleted via the public DELETE endpoint BEFORE the draft assert, so a
///     failed derive assert cannot orphan it. The test is READ-ONLY with
///     respect to `user_background` (no sentinel PUT).
#[tokio::test]
async fn calibration_derive_uses_body_background() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A recorded question (stamped `created_by: 'test'`) so the answers
    // section is non-empty and the echo is a known pure function.
    const QUESTION: &str = "D7 body question";
    const ANSWER: &str = "D7 body answer";
    let q_id = record_question(&client, &base_url, QUESTION, ANSWER).await;

    // Body text: the editor's current text.
    const BODY: &str = "ZZ_BODY_TEXT_0109";
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive"),
        &json!({ "model_id": "test-model", "background": BODY, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let draft = drv["draft"].as_str().expect("the derive response carries a draft string").to_string();

    // Delete the recorded row BEFORE asserting — a failed derive assert must
    // not leave an orphan in the global library.
    let (dstatus, dtext) =
        delete_json_status(&client, &format!("{base_url}/calibration/questions/{q_id}"), &json!({})).await;
    assert_eq!(dstatus, StatusCode::OK, "body: {dtext}");

    // The exact mock echo (verified against `mock.rs` — the plain echo:
    // `"mock llm response for user message: {user_content}"` for a single
    // `[System, User]` call with no Assistant message — and `calibration.rs`
    // — the User message:
    // `"Recorded answers:\n{answers}\n\nCurrent background:\n{background}"`
    // with one recorded `- Q: … A: …` line). The scoped derive read ONLY this
    // test's row: no other question/answer can appear, and the saved
    // user_background is never consulted (no DB fallback — the body text is
    // the only background in the draft).
    let expected = format!(
        "mock llm response for user message: Recorded answers:\n- Q: {QUESTION} A: {ANSWER}\n\nCurrent background:\n{BODY}"
    );
    assert_eq!(
        draft, expected,
        "the draft is the exact echo of the User message (uses the body; \
         no DB fallback): {draft}"
    );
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
