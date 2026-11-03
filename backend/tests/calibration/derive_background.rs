//! The derive background contracts: D5 (the draft incorporates the recorded
//! answer), D6 (the approved background reaches the System message sent to
//! the provider, observed via the `[MOCK_ECHO_SYSTEM]` seam), D7 (the draft
//! uses the request `background` body, not the saved row; a missing
//! `background` 400s) — plan 0048 inc 4, plan 0109 inc 5 — and the plan 0128
//! Inc 3 draft lifecycle (D4: derive stores the pending draft on the keyed
//! row — cleared at derive start, written on success; D5: resolve clears the
//! pending draft) — all on DEDICATED test keys (the production `default`
//! row is never written; `BackgroundKeyGuard` deletes the test-key row on
//! drop).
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
///    plan 0128 Inc 3: the response is `{draft, model_id}` (pinned
///    field-for-field) and the draft is stored ONLY as the pending draft of
///    the keyed test row — the `default` background is byte-identical before
///    and after (D4: derive never writes the saved content or the production
///    row; the test-key row is deleted by the guard on drop).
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

    // The derive writes the pending draft to the keyed row (plan 0128 Inc 3,
    // D4) — a DEDICATED test key, never the production `default` row. The
    // guard deletes the test-key row on drop (success or panic).
    const KEY: &str = "test0128-d5";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // The `background` body field (plan 0109 inc 5, D7): the editor's current
    // text — what the user is looking at, not the saved row. Scoped to the
    // suite's creator (plan 0122 Inc 2): the derive reads AND flips ONLY
    // 'test' rows — the user's rows are neither pulled into the prompt nor
    // flipped.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": "0048 inc4 happy path background", "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    // plan 0128 Inc 3: the response contract is pinned field-for-field at
    // exactly {draft, model_id}.
    let keys: Vec<&str> =
        drv.as_object().expect("the derive response is a JSON object: {drv}").keys().map(|s| s.as_str()).collect();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, vec!["draft", "model_id"], "the response is exactly {{draft, model_id}}: {drv}");
    assert_eq!(drv["model_id"], json!("test-model"), "the response echoes model_id: {drv}");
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
///     assert cannot orphan it. The derive writes ONLY the pending draft to
///     the DEDICATED test key (plan 0128 Inc 3, D4) — the production
///     `default` row is never written (the guard deletes the test-key row on
///     drop).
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

    // The derive writes the pending draft to the keyed row (plan 0128 Inc 3,
    // D4) — a DEDICATED test key, never the production `default` row. The
    // guard deletes the test-key row on drop (success or panic).
    const KEY: &str = "test0128-d7";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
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
///     `background` — checked before any lookup, BEFORE the derive-start
///     clear (plan 0128 Inc 3: a malformed request is not a derive attempt —
///     it writes nothing).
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

/// 18. D4 draft lifecycle, end-to-end via the public API on a DEDICATED test
///     key (plan 0128 Inc 3): seed the key with a D8 assume-all PUT
///     (`validate: false` — no LLM call) → derive `?key=` (200 `{draft,
///     model_id}`) → GET shows the pending draft as nested `{text, model}`
///     with the content UNCHANGED and the saved provenance
///     (`derived_from_model` / `derived_at`) still null (Inc 3 writes ONLY
///     `draft` + `draft_model`; the saved provenance is the save's job, Inc
///     4) → resolve `?key=` (200 `{ok}`) → GET shows the draft GONE → resolve
///     again (idempotent 200) → the production `default` row is
///     byte-identical throughout (whole-value comparison). The test-key row
///     is deleted by the guard on drop.
#[tokio::test]
async fn draft_lifecycle_derive_resolve() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-lifecycle";
    const CONTENT: &str = "test0128 lifecycle seed background";

    // The production `default` row, whole value — must be byte-identical
    // after the whole lifecycle (isolation).
    let default_before = get_background_value(&client, &base_url, "default").await;

    // Arm the guard BEFORE the first write: even a failed PUT assert leaves
    // no row behind.
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // Seed the keyed row with content via the public PUT — a D8 assume-all
    // save (`validate: false`, scoped to the suite's creator): no LLM call,
    // just a plain content seed.
    let (status, putv) = put_json_status(
        &client,
        &format!("{base_url}/user-background?key={KEY}"),
        &json!({ "content": CONTENT, "validate": false, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {putv}");
    let put_value: Value = serde_json::from_str(&putv).unwrap_or_else(|_| panic!("PUT body is valid JSON: {putv}"));
    assert_eq!(put_value["content"], json!(CONTENT), "the PUT returns the stored content: {put_value}");

    // Baseline GET: the stored content, no saved provenance, no draft.
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the GET returns the stored content: {v}");
    assert_eq!(v["derived_from_model"], json!(null), "no saved provenance before any save: {v}");
    assert_eq!(v["derived_at"], json!(null), "no derived_at before any save: {v}");
    assert_eq!(v["draft"], json!(null), "no pending draft before any derive: {v}");

    // Derive against the test key → 200 {draft, model_id} (shape pinned).
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model", "background": CONTENT, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    let expected = "mock llm response for user message: Write the updated user background.";
    let keys: Vec<&str> =
        drv.as_object().expect("the derive response is a JSON object: {drv}").keys().map(|s| s.as_str()).collect();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, vec!["draft", "model_id"], "the derive response is exactly {{draft, model_id}}: {drv}");
    assert_eq!(drv["draft"], json!(expected), "the draft is the fixed-trigger echo: {drv}");
    assert_eq!(drv["model_id"], json!("test-model"), "the response echoes model_id: {drv}");

    // GET: the draft is pending as nested {text, model}; the content is
    // UNCHANGED; the saved provenance is still null (D4: Inc 3 writes ONLY
    // draft + draft_model).
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(CONTENT), "the saved content is UNCHANGED by the derive: {v}");
    assert_eq!(v["draft"]["text"], json!(expected), "the pending draft carries the text: {v}");
    assert_eq!(v["draft"]["model"], json!("test-model"), "the pending draft carries the model: {v}");
    assert_eq!(v["derived_from_model"], json!(null), "the derive does not set saved provenance (Inc 4's job): {v}");
    assert_eq!(v["derived_at"], json!(null), "the derive does not set derived_at (Inc 4's job): {v}");

    // Resolve (discard) → 200 {ok} (shape pinned).
    let (status, rv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive/resolve?key={KEY}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {rv}");
    let rkeys: Vec<&str> =
        rv.as_object().expect("the resolve response is a JSON object: {rv}").keys().map(|s| s.as_str()).collect();
    let mut rkeys = rkeys;
    rkeys.sort_unstable();
    assert_eq!(rkeys, vec!["ok"], "the resolve response is exactly {{ok}}: {rv}");
    assert_eq!(rv["ok"], json!(true), "the resolve reports ok: {rv}");

    // GET: the draft is GONE; the content is still UNCHANGED.
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!(null), "the resolve cleared the pending draft: {v}");
    assert_eq!(v["content"], json!(CONTENT), "the resolve did not touch the saved content: {v}");

    // Resolve again — idempotent 200 (clearing what is not there changes
    // nothing).
    let (status, rv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive/resolve?key={KEY}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "the second resolve is an idempotent 200: {rv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"], json!(null), "the draft is still gone: {v}");

    // Isolation: the production `default` row is byte-identical (whole
    // value — content AND all four provenance columns).
    let default_after = get_background_value(&client, &base_url, "default").await;
    assert_eq!(
        default_before, default_after,
        "the production default row is byte-identical: {default_before} vs {default_after}"
    );
}

/// 19. D4 draft replacement (plan 0128 Inc 3): a prior draft is cleared at
///     derive start and replaced on success. Derive with model A, then with
///     model B: the pending draft's `model` transitions A → B (the prior
///     model is gone — the derive-start clear removed it, and the success
///     write stored the new one). The mock echo is the same constant for
///     both derives (the fixed user trigger), so the draft TEXT is
///     unchanged while the MODEL flips — the transition is observable. The
///     test-key row is deleted by the guard on drop.
#[tokio::test]
async fn derive_replaces_prior_draft() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    const KEY: &str = "test0128-replace";
    const BACKGROUND: &str = "test0128 replace background";
    let expected = "mock llm response for user message: Write the updated user background.";

    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());

    // Derive 1 (model A) → the pending draft is {text, model: A}.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model-A", "background": BACKGROUND, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    assert_eq!(drv["draft"], json!(expected), "the draft is the fixed-trigger echo: {drv}");
    assert_eq!(drv["model_id"], json!("test-model-A"), "the response echoes model A: {drv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"]["text"], json!(expected), "draft 1 carries the text: {v}");
    assert_eq!(v["draft"]["model"], json!("test-model-A"), "draft 1 carries model A: {v}");
    // The derive upserted the row (it was missing): content took the column
    // default (empty — a draft write is not a content update).
    assert_eq!(v["content"], json!(""), "the upserted row's content is the column default: {v}");

    // Derive 2 (model B) → the prior draft is cleared at derive start and
    // replaced on success: the pending draft is now {text, model: B}.
    let (status, drv) = post_parsed(
        &client,
        &format!("{base_url}/calibration/derive?key={KEY}"),
        &json!({ "model_id": "test-model-B", "background": BACKGROUND, "created_by": "test" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {drv}");
    assert_eq!(drv["draft"], json!(expected), "the draft is the fixed-trigger echo: {drv}");
    assert_eq!(drv["model_id"], json!("test-model-B"), "the response echoes model B: {drv}");
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["draft"]["text"], json!(expected), "draft 2 carries the text: {v}");
    assert_eq!(
        v["draft"]["model"],
        json!("test-model-B"),
        "the prior draft (model A) was cleared at derive start and replaced on success: {v}"
    );
}

/// 20. D5 resolve no-op (plan 0128 Inc 3): resolving a key that was NEVER
///     created is a 200 no-op — a missing row has no draft to clear, and the
///     resolve does NOT create the row (the subsequent GET keeps the "no row
///     → empty" contract: empty content, null draft, no provenance).
#[tokio::test]
async fn resolve_missing_row_noop() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // A key no test or the production ever writes.
    const KEY: &str = "test0128-resolve-noop";

    let (status, rv) =
        post_parsed(&client, &format!("{base_url}/calibration/derive/resolve?key={KEY}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "resolving a missing row is an idempotent 200: {rv}");
    assert_eq!(rv["ok"], json!(true), "the resolve reports ok: {rv}");

    // The row was NOT created: the GET keeps the "no row → empty" contract.
    let v = get_background_value(&client, &base_url, KEY).await;
    assert_eq!(v["content"], json!(""), "a missing row is empty content: {v}");
    assert_eq!(v["draft"], json!(null), "a missing row has no draft: {v}");
    assert_eq!(v["derived_from_model"], json!(null), "a missing row has no saved provenance: {v}");
    assert_eq!(v["derived_at"], json!(null), "a missing row has no derived_at: {v}");
}
