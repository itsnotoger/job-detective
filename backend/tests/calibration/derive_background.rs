//! The derive background contracts (the sign-off boundary): D5 (the draft
//! incorporates the recorded answer), D6 (the approved background reaches the
//! System message sent to the provider, observed via the `[MOCK_ECHO_SYSTEM]`
//! seam), and D7 (the draft uses the request `background` body, not the saved
//! row; a missing `background` 400s) — plan 0048 inc 4, plan 0109 inc 5.
use super::*;

/// 9. D5 happy path (plan 0048 inc 4; D11, plan 0128 re-pinned): `POST
///    /calibration/derive` (mock) returns 200 with a non-empty draft. Under
///    D11 the recorded Q&A now travels in the resolved System message
///    (derive-prompt.txt `{{questions}}` + `{{user_background}}`), and the mock
///    echoes the LAST User message — the short fixed trigger — so the draft is
///    the CONSTANT trigger echo, NOT a function of the recorded answer. The
///    end-to-end "the answer reached the LLM" is no longer observable under the
///    mock (the data is in the System message, which the plain echo does not
///    return); it is unit-covered by the template mechanism (`llm::template`).
///    The non-write guarantee is pinned here (the draft is a proposal, NOT
///    persisted): the `default` background is byte-identical before and after.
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

    // Happy path: the draft is non-empty AND is the constant fixed-trigger
    // echo (D11, plan 0128: the recorded Q&A now travels in the resolved
    // System message, which the plain mock echo does not return — the data's
    // reach to the LLM is unit-covered by `llm::template`). The draft no
    // longer carries the recorded answer end-to-end: the mock echoes the
    // LAST User message (the fixed trigger), not the System message.
    assert!(!draft.is_empty(), "the draft is non-empty: {drv}");
    assert_eq!(
        draft, "mock llm response for user message: Write the updated user background.",
        "the draft is the constant fixed-trigger echo (D11): {draft}"
    );
    assert!(
        !draft.contains(question),
        "the recorded question is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );
    assert!(
        !draft.contains(answer),
        "the recorded answer is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );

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
///     (System = resolved system-prompt.txt: the `"\n\nUser Background:\n"`
///     label + B — messages.rs, D11). Under D11 (plan 0128) the label is
///     USER-OWNED in the template, so an EMPTY background substitutes empty and
///     the label REMAINS — the seam is present even when B is empty (the
///     accepted divergence: the code no longer omits the section). `ConvGuard`
///     deletes the server-generated conversation (messages first) — success or
///     panic — so no orphan data remains.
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
        // D11 (plan 0128): the template ALWAYS carries the "User Background:"
        // label; an empty background substitutes empty (the label REMAINS —
        // the layout is user-owned, the accepted D11 divergence). So the seam
        // is present even when the saved background is empty.
        assert!(
            reply.contains("User Background:"),
            "D11: the User Background label remains even when the saved \
             background is empty (the layout is user-owned): {reply}"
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

/// 11. D7 (plan 0109 inc 5; D11, plan 0128 re-pinned): `POST
///     /calibration/derive` returns the constant fixed-trigger echo — proving
///     the data moved from the User message to the resolved System message.
///     Scoped to the suite's creator (plan 0122 Inc 2), the derive reads ONLY
///     the test's own `'test'` row; a single `[System, User]` mock call with no
///     Assistant message echoes the LAST User message byte-for-byte (`"mock llm
///     response for user message: " + User message — mock.rs), and under D11
///     that User message is the SHORT FIXED TRIGGER (calibration.rs), not the
///     data. The EXACT echo assertion pins the D11 move: the body background
///     and the recorded answer are NOT in the echo (they are in the System
///     message, which the plain echo does not return). The body-vs-saved-row
///     distinction (0109 inc 5 D7) is no longer end-to-end observable under the
///     mock — it is a backend-internal detail of which string fills
///     `{{user_background}}`. The recorded question row is deleted via the
///     public DELETE endpoint BEFORE the draft assert, so a failed derive
///     assert cannot orphan it. The test is READ-ONLY with respect to
///     `user_background` (no sentinel PUT).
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
    // — the User message is the short fixed trigger under D11). The body
    // background and the recorded answer are NOT in the echo: they moved into
    // the resolved System message (derive-prompt.txt `{{user_background}}` +
    // `{{questions}}`), which the plain mock echo does not return.
    let expected = "mock llm response for user message: Write the updated user background.";
    assert_eq!(
        draft, expected,
        "the draft is the constant fixed-trigger echo (D11 — the data moved to the System message): {draft}"
    );
    assert!(
        !draft.contains(BODY),
        "the body background is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );
    assert!(
        !draft.contains(QUESTION),
        "the recorded question is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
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
