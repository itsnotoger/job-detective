//! Plan 0116: the `background_included` flag lifecycle over the record/derive loop (D2)
//! and the `query_questions` tool end-to-end (D3) — the default not-derived
//! set, the `search_deep` restriction-lift, the case-insensitive question-text
//! `query`, and the limit-10 truncation.
use crate::testkit::mock;
use crate::testkit::{delete_row, find_row, list_questions, record_question, render, run_query_questions};

use super::*;

/// 13. D2 (plan 0116): the `background_included` flag over the record/derive loop, read
///     through the public `GET /calibration/questions` — a recorded row
///     starts `background_included: false`; a successful SCOPED `POST
///     /calibration/derive` (`created_by: 'test'` — plan 0122 Inc 2) sets
///     `background_included: true` on that creator's rows and leaves every pre-existing
///     (user) row's flag UNCHANGED (the scoped derive neither reads them into
///     the prompt nor flips them); a row recorded AFTER the derive starts
///     `background_included: false` again while the old rows stay `true`. Under D11 (plan
///     0128) the recorded Q&A now travels in the resolved System message, so
///     the draft is the CONSTANT fixed-trigger echo, NOT a function of the
///     recorded answer (the data's reach to the LLM is unit-covered by
///     `llm::template`).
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
    assert_eq!(a_row["background_included"], json!(false), "a freshly recorded row starts not-derived: {a_row}");
    // The pre-existing (user) rows' flags — the scoped derive must leave
    // every one of them exactly as it was.
    let pre_flags: Vec<(String, bool)> = pre_list
        .iter()
        .filter(|q| q["id"] != json!(a))
        .map(|q| {
            (
                q["id"].as_str().expect("each row carries an id").to_string(),
                q["background_included"].as_bool().expect("each row carries a background_included flag"),
            )
        })
        .collect();

    // A successful SCOPED derive flips ONLY the creator's rows. Under D11
    // (plan 0128) the recorded Q&A now travels in the resolved System message,
    // so the mock echoes the LAST User message — the short fixed trigger — and
    // the draft is the CONSTANT trigger echo, NOT a function of the recorded
    // answer (the data's reach to the LLM is unit-covered by `llm::template`).
    // The derive writes ONLY the pending draft to a DEDICATED test key (plan
    // 0128 Inc 3, D4) — never the production `default` row; the guard deletes
    // the test-key row on drop.
    const KEY: &str = "test0128-flag";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());
    let draft = run_derive(&client, &base_url, KEY, "0116flag derive background").await;
    assert_eq!(
        draft, "mock llm response for user message: Write the updated user background.",
        "the draft is the constant fixed-trigger echo (D11 — the data moved to the System message): {draft}"
    );
    assert!(
        !draft.contains("0116flag first recorded answer"),
        "the recorded answer is NOT in the User-message echo (D11 — it moved to the System message): {draft}"
    );

    // A is now derived; every pre-existing row's flag is UNCHANGED (the
    // scoped derive must not flip user rows); no row added/removed.
    let post_list = list_questions(&client, &base_url).await;
    assert_eq!(post_list.len(), pre_list.len(), "the derive adds and removes no rows: {post_list:?}");
    let a_after = find_row(&post_list, &a).expect("the first row is still in the global list");
    assert_eq!(
        a_after["background_included"],
        json!(true),
        "the scoped derive sets derived on the creator's row: {a_after}"
    );
    for (id, flag) in &pre_flags {
        let row = find_row(&post_list, id)
            .unwrap_or_else(|| panic!("the pre-existing row {id} is intact: {}", render(&post_list)));
        assert_eq!(
            row["background_included"],
            json!(flag),
            "the scoped derive leaves the pre-existing row's flag UNCHANGED: {row}"
        );
    }

    // A row recorded AFTER the derive starts not-derived; the old rows stay derived.
    let b = record_question(&client, &base_url, "0116flag second recorded question", "0116flag second recorded answer")
        .await;
    let final_list = list_questions(&client, &base_url).await;
    let b_row = find_row(&final_list, &b).expect("the second row is in the global list");
    assert_eq!(
        b_row["background_included"],
        json!(false),
        "a row recorded after the derive starts not-derived: {b_row}"
    );
    let a_after = find_row(&final_list, &a).expect("the first row is still in the global list");
    assert_eq!(a_after["background_included"], json!(true), "the old row stays derived: {a_after}");

    // No orphan rows: delete both via the public endpoint.
    delete_row(&client, &base_url, &a).await;
    delete_row(&client, &base_url, &b).await;
}

/// 14. D3 (plan 0116): `query_questions` with NO input returns exactly the
///     `background_included: false` rows — in `created_at ASC, rowid ASC` order (the
///     same order `GET /calibration/questions` returns), capped at the limit
///     of 10 with the `truncated` flag. The row flipped `background_included: true` by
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
    // The derive writes ONLY the pending draft to a DEDICATED test key (plan
    // 0128 Inc 3, D4) — never the production `default` row; the guard deletes
    // the test-key row on drop.
    const KEY: &str = "test0128-qdef";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());
    let _draft = run_derive(&client, &base_url, KEY, "0116qdef derive background").await;
    let b = record_question(&client, &base_url, "0116qdef second recorded question", "0116qdef second recorded answer")
        .await;

    // Expected: the global list filtered to derived == false (in list order —
    // the tool's ORDER BY is the same `created_at ASC, rowid ASC`), capped at
    // 10 with the truncation flag.
    let list = list_questions(&client, &base_url).await;
    let expected: Vec<String> = list
        .iter()
        .filter(|q| q["background_included"] == json!(false))
        .map(|q| q["id"].as_str().expect("each row carries an id").to_string())
        .collect();
    let expected_capped: Vec<String> = expected.iter().take(10).cloned().collect();
    assert!(expected.contains(&b), "the freshly recorded row is not-derived in the DB: {list:?}");

    let (_conv_id, _conv_guard, result_json, reply) =
        run_query_questions(&client, &base_url, &pool, mock::query_questions(None).as_str()).await;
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
///     the derive-flipped row `a` (background_included: true) comes back in the deep +
///     `query` set: without the lift, `a` (the only derived match) would be
///     excluded and the set would be just `[b]`. Bare deep returns the WHOLE
///     library (in order, capped); deep + `query` returns exactly the
///     question-text matches (the token is unique to this test).
#[tokio::test]
async fn query_questions_search_deep_lifts_the_derived_restriction() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let pool = get_db_pool().await;

    let a =
        record_question(&client, &base_url, "0116deep first recorded question", "0116deep first recorded answer").await;
    // The derive writes ONLY the pending draft to a DEDICATED test key (plan
    // 0128 Inc 3, D4) — never the production `default` row; the guard deletes
    // the test-key row on drop.
    const KEY: &str = "test0128-deep";
    let _bg_guard = BackgroundKeyGuard::new(KEY.to_string());
    let _draft = run_derive(&client, &base_url, KEY, "0116deep derive background").await;
    let b = record_question(&client, &base_url, "0116deep second recorded question", "0116deep second recorded answer")
        .await;

    // The first row IS derived — the restriction is live before the deep call.
    let list = list_questions(&client, &base_url).await;
    let a_row = find_row(&list, &a).expect("the first row is in the global list");
    assert_eq!(
        a_row["background_included"],
        json!(true),
        "the first row is derived (the restriction is live): {a_row}"
    );
    let expected_all: Vec<String> =
        list.iter().map(|q| q["id"].as_str().expect("each row carries an id").to_string()).collect();

    // Bare deep: the whole library, in order, capped.
    let (_conv1, _g1, r1, reply1) =
        run_query_questions(&client, &base_url, &pool, mock::query_questions_deep(None).as_str()).await;
    let res1: Value = serde_json::from_str(&r1).expect("the tool result is JSON: {r1}");
    let ids1 = result_question_ids(&res1, expected_all.len() > 10);
    assert_eq!(
        ids1,
        expected_all.iter().take(10).cloned().collect::<Vec<_>>(),
        "the bare deep set is the whole library, in order: {res1}"
    );
    // (The restriction-lift on the flipped row is pinned by the deep +
    // query part below — `a` is derived, so it can only appear there if the
    // `search_deep` lift is live.)
    assert_eq!(
        reply1,
        format!("mock query_questions completed: {r1}"),
        "the terminal A echoes the tool result verbatim: {reply1}"
    );

    // Deep + query: exactly the question-text matches, in order.
    let (_conv2, _g2, r2, _reply2) =
        run_query_questions(&client, &base_url, &pool, mock::query_questions_deep(Some("0116deep")).as_str()).await;
    let res2: Value = serde_json::from_str(&r2).expect("the tool result is JSON: {r2}");
    let ids2 = result_question_ids(&res2, false);
    // The restriction-lift pin: `a` is derived (flipped above) and yet
    // appears — without the `search_deep` lift, the derived match would be
    // excluded and the set would be just `[b]`.
    assert_eq!(
        ids2,
        vec![a.clone(), b.clone()],
        "the deep query returns exactly the matching rows — including the derived one (the restriction is lifted): {res2}"
    );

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
    let (_conv1, _g1, r1, _reply1) =
        run_query_questions(&client, &base_url, &pool, mock::query_questions(Some("0116SUB CAMELCASE")).as_str()).await;
    let res1: Value = serde_json::from_str(&r1).expect("the tool result is JSON: {r1}");
    let ids1 = result_question_ids(&res1, false);
    assert_eq!(ids1, vec![a.clone()], "the mixed-case probe matches the question text (case-insensitive): {res1}");

    // Answer-only probe: the search is question-text only.
    let (_conv2, _g2, r2, _reply2) =
        run_query_questions(&client, &base_url, &pool, mock::query_questions(Some("0116sub ANSWER-ONLY")).as_str())
            .await;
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

    let (_conv_id, _conv_guard, result_json, reply) =
        run_query_questions(&client, &base_url, &pool, mock::query_questions_deep(Some("0116trunc")).as_str()).await;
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
