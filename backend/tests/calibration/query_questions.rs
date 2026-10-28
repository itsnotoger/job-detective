//! Plan 0116: the `derived` flag lifecycle over the record/derive loop (D2)
//! and the `query_questions` tool end-to-end (D3) — the default not-derived
//! set, the `search_deep` restriction-lift, the case-insensitive question-text
//! `query`, and the limit-10 truncation.
use super::*;

/// 13. D2 (plan 0116): the `derived` flag over the record/derive loop, read
///     through the public `GET /calibration/questions` — a recorded row
///     starts `derived: false`; a successful `POST /calibration/derive` sets
///     `derived: true` on ALL rows (Inc 1's whole-library flag-set hook); a
///     row recorded AFTER the derive starts `derived: false` again while the
///     old rows stay `true`. The draft round-trips the recorded answer (mock
///     contract: the draft echoes the User message, which carries every
///     `- Q: … A: …` line).
#[tokio::test]
async fn query_questions_flag_lifecycle() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    // Record row A; it starts not-derived.
    let a =
        record_question(&client, &base_url, "0116flag first recorded question", "0116flag first recorded answer").await;
    let pre_list = list_questions(&client, &base_url).await;
    let a_row = find_row(&pre_list, &a).expect("the recorded row is in the global list");
    assert_eq!(a_row["derived"], json!(false), "a freshly recorded row starts not-derived: {a_row}");
    let pre_ids: Vec<String> =
        pre_list.iter().map(|q| q["id"].as_str().expect("each row carries an id").to_string()).collect();

    // A successful derive flips the WHOLE library (Inc 1's hook) and
    // round-trips the recorded answer into the draft.
    let draft = run_derive(&client, &base_url, "0116flag derive background").await;
    assert!(
        draft.contains("0116flag first recorded answer"),
        "the recorded answer reaches the derive prompt (and round-trips into the draft): {draft}"
    );

    // Every pre-existing row (and A) is now derived; no row added/removed.
    let post_list = list_questions(&client, &base_url).await;
    assert_eq!(post_list.len(), pre_ids.len(), "the derive adds and removes no rows: {post_list:?}");
    for row in &post_list {
        let id = row["id"].as_str().expect("each row carries an id");
        assert!(pre_ids.contains(&id.to_string()), "no row appeared or changed id: {row}");
        assert_eq!(row["derived"], json!(true), "the successful derive sets derived on EVERY pre-existing row: {row}");
    }

    // A row recorded AFTER the derive starts not-derived; the old rows stay derived.
    let b = record_question(&client, &base_url, "0116flag second recorded question", "0116flag second recorded answer")
        .await;
    let final_list = list_questions(&client, &base_url).await;
    let b_row = find_row(&final_list, &b).expect("the second row is in the global list");
    assert_eq!(b_row["derived"], json!(false), "a row recorded after the derive starts not-derived: {b_row}");
    let a_after = find_row(&final_list, &a).expect("the first row is still in the global list");
    assert_eq!(a_after["derived"], json!(true), "the old row stays derived: {a_after}");

    // No orphan rows: delete both via the public endpoint.
    delete_row(&client, &base_url, &a).await;
    delete_row(&client, &base_url, &b).await;
}

/// 14. D3 (plan 0116): `query_questions` with NO input returns exactly the
///     `derived: false` rows — in `created_at ASC, rowid ASC` order (the
///     same order `GET /calibration/questions` returns), capped at the limit
///     of 10 with the `truncated` flag. The row flipped `derived: true` by
///     the derive is EXCLUDED. The result contract is pinned field-for-field
///     and the terminal A echoes the tool result verbatim.
#[tokio::test]
async fn query_questions_default_is_not_derived_only() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    // A: recorded, then flipped derived by the derive. B: recorded after.
    let a =
        record_question(&client, &base_url, "0116qdef first recorded question", "0116qdef first recorded answer").await;
    let _draft = run_derive(&client, &base_url, "0116qdef derive background").await;
    let b = record_question(&client, &base_url, "0116qdef second recorded question", "0116qdef second recorded answer")
        .await;

    // Expected: the global list filtered to derived == false (in list order —
    // the tool's ORDER BY is the same `created_at ASC, rowid ASC`), capped at
    // 10 with the truncation flag.
    let list = list_questions(&client, &base_url).await;
    let expected: Vec<String> = list
        .iter()
        .filter(|q| q["derived"] == json!(false))
        .map(|q| q["id"].as_str().expect("each row carries an id").to_string())
        .collect();
    let expected_capped: Vec<String> = expected.iter().take(10).cloned().collect();
    assert!(expected.contains(&b), "the freshly recorded row is not-derived in the DB: {list:?}");

    let (conv_id, result_json, reply) = run_query_questions(&client, &base_url, &pool, "[MOCK_QUERY_QUESTIONS]").await;
    let _conv_guard = ConvGuard::new(conv_id);
    let result: Value = serde_json::from_str(&result_json).expect("the tool result is JSON: {result_json}");
    let ids = result_question_ids(&result, expected.len() > 10);
    assert_eq!(ids, expected_capped, "the default set is exactly the not-derived rows, in order: {result}");
    assert!(!ids.contains(&a), "the derive-flipped row is excluded from the default set: {result}");
    assert_eq!(
        reply,
        format!("mock query_questions completed: {result_json}"),
        "the terminal A echoes the tool result verbatim: {reply}"
    );

    delete_row(&client, &base_url, &a).await;
    delete_row(&client, &base_url, &b).await;
}

/// 15. D3 (plan 0116): `search_deep: true` lifts the derived restriction —
///     derived rows come back in the deep set (at least one derived row
///     inside the capped window — data-size independent: the window cap can
///     push the test's own row `a` out in a grown library, so the
///     restriction-lift check on `a` itself lives in the deep + `query` part
///     below). Bare deep returns the WHOLE library (in order, capped); deep
///     + `query` returns exactly the question-text matches (the token is
///     unique to this test).
#[tokio::test]
async fn query_questions_search_deep_lifts_the_derived_restriction() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    let a =
        record_question(&client, &base_url, "0116deep first recorded question", "0116deep first recorded answer").await;
    let _draft = run_derive(&client, &base_url, "0116deep derive background").await;
    let b = record_question(&client, &base_url, "0116deep second recorded question", "0116deep second recorded answer")
        .await;

    // The first row IS derived — the restriction is live before the deep call.
    let list = list_questions(&client, &base_url).await;
    let a_row = find_row(&list, &a).expect("the first row is in the global list");
    assert_eq!(a_row["derived"], json!(true), "the first row is derived (the restriction is live): {a_row}");
    let expected_all: Vec<String> =
        list.iter().map(|q| q["id"].as_str().expect("each row carries an id").to_string()).collect();

    // Bare deep: the whole library, in order, capped.
    let (conv1, r1, reply1) = run_query_questions(&client, &base_url, &pool, "[MOCK_QUERY_QUESTIONS_DEEP]").await;
    let _g1 = ConvGuard::new(conv1);
    let res1: Value = serde_json::from_str(&r1).expect("the tool result is JSON: {r1}");
    let ids1 = result_question_ids(&res1, expected_all.len() > 10);
    assert_eq!(
        ids1,
        expected_all.iter().take(10).cloned().collect::<Vec<_>>(),
        "the bare deep set is the whole library, in order: {res1}"
    );
    // Restriction-lift check on the window: the bare deep set carries at
    // least one DERIVED row. Data-size independent — in a grown library the
    // 10-row cap (created_at ASC) pushes the test's own row `a` out of the
    // window, so `a`'s own lift is pinned by the deep + query part below.
    // Holds in both regimes: fresh library (the window is exactly the
    // test's rows, `a` among them) and grown library (the real rows are
    // mostly derived).
    let derived_ids: Vec<String> = list
        .iter()
        .filter(|q| q["derived"] == json!(true))
        .map(|q| q["id"].as_str().expect("each row carries an id").to_string())
        .collect();
    assert!(
        ids1.iter().any(|id| derived_ids.iter().any(|d| *d == id.as_str())),
        "the bare deep set carries at least one derived row (the restriction is lifted): {res1}"
    );
    assert_eq!(
        reply1,
        format!("mock query_questions completed: {r1}"),
        "the terminal A echoes the tool result verbatim: {reply1}"
    );

    // Deep + query: exactly the question-text matches, in order.
    let (conv2, r2, _reply2) =
        run_query_questions(&client, &base_url, &pool, "[MOCK_QUERY_QUESTIONS_DEEP: 0116deep]").await;
    let _g2 = ConvGuard::new(conv2);
    let res2: Value = serde_json::from_str(&r2).expect("the tool result is JSON: {r2}");
    let ids2 = result_question_ids(&res2, false);
    assert_eq!(ids2, vec![a.clone(), b.clone()], "the deep query returns exactly the matching rows, in order: {res2}");

    delete_row(&client, &base_url, &a).await;
    delete_row(&client, &base_url, &b).await;
}

/// 16. D3 (plan 0116): `query` is a CASE-INSENSITIVE substring over the
///     QUESTION text only — a mixed-case probe matches the recorded
///     question, and a probe of the ANSWER text matches nothing (the search
///     never touches the answer column).
#[tokio::test]
async fn query_questions_query_is_case_insensitive_question_text_only() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    let a = record_question(&client, &base_url, "0116sub CamelCase Question", "0116sub ANSWER-ONLY answer").await;

    // Mixed-case probe: a case-insensitive substring of the question.
    let (conv1, r1, _reply1) =
        run_query_questions(&client, &base_url, &pool, "[MOCK_QUERY_QUESTIONS: 0116SUB CAMELCASE]").await;
    let _g1 = ConvGuard::new(conv1);
    let res1: Value = serde_json::from_str(&r1).expect("the tool result is JSON: {r1}");
    let ids1 = result_question_ids(&res1, false);
    assert_eq!(ids1, vec![a.clone()], "the mixed-case probe matches the question text (case-insensitive): {res1}");

    // Answer-only probe: the search is question-text only.
    let (conv2, r2, _reply2) =
        run_query_questions(&client, &base_url, &pool, "[MOCK_QUERY_QUESTIONS: 0116sub ANSWER-ONLY]").await;
    let _g2 = ConvGuard::new(conv2);
    let res2: Value = serde_json::from_str(&r2).expect("the tool result is JSON: {r2}");
    let ids2 = result_question_ids(&res2, false);
    assert!(ids2.is_empty(), "the answer text never matches (question text only): {res2}");

    delete_row(&client, &base_url, &a).await;
}

/// 17. D3 (plan 0116): a match set larger than the limit returns the FIRST
///     10 in order with `truncated: true` — the 11th (newest) match is cut.
///     The token is unique to this test, so the match set is exactly the
///     11 rows this test records.
#[tokio::test]
async fn query_questions_truncates_at_the_limit() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    let mut ids = Vec::new();
    for i in 0..11 {
        ids.push(
            record_question(&client, &base_url, &format!("0116trunc row {i}"), &format!("0116trunc answer {i}")).await,
        );
    }

    let (conv_id, result_json, reply) =
        run_query_questions(&client, &base_url, &pool, "[MOCK_QUERY_QUESTIONS_DEEP: 0116trunc]").await;
    let _conv_guard = ConvGuard::new(conv_id);
    let result: Value = serde_json::from_str(&result_json).expect("the tool result is JSON: {result_json}");
    let got = result_question_ids(&result, true);
    assert_eq!(got.len(), 10, "the result is capped at the limit: {result}");
    assert_eq!(
        got,
        ids.iter().take(10).cloned().collect::<Vec<_>>(),
        "the first 10 matches, in insertion order: {result}"
    );
    assert!(!got.contains(&ids[10]), "the 11th match is cut: {result}");
    assert_eq!(
        reply,
        format!("mock query_questions completed: {result_json}"),
        "the terminal A echoes the tool result verbatim: {reply}"
    );

    for id in &ids {
        delete_row(&client, &base_url, id).await;
    }
}
