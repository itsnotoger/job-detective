//! `applications` CRUD (plan 0035, backend): the job (application) record is
//! the app's namesake, and plan 0035 adds the missing read/update/delete
//! surface over the existing `applications` table —
//!
//! - **CRUD flow** (test 1): grow a job-linked conversation (testkit creates
//!   the app via `INSERT OR IGNORE`) → `GET /applications` lists it →
//!   `GET /applications/:id` returns the full row → `PUT` sets only the
//!   provided field (partial-update semantics: absent fields unchanged) →
//!   `DELETE` unlinks the one linked conversation (the conversation itself
//!   survives — plan 0044 Inc 2);
//! - **missing id 404s raw** (test 2): get/put/delete on a nonexistent id all
//!   404 and name the missing id in the body (no-obfuscation);
//! - **unlink** (test 3): deleting a job removes ONLY the `conversation_applications`
//!   link row (the m2m FK is `ON DELETE CASCADE`); the linked conversation and
//!   its messages survive, and the response reports `links_removed`;
//! - **fork is path-derived** (test 4, plan 0045): forking a job-linked
//!   conversation whose viewed path never touched the app yields a fork with
//!   NO link rows — a parent link the path never wrote is not inherited
//!   (verified through the `conversation_applications` m2m via `/query`);
//! - **tri-state numerics** (test 1d, plan 0121 D9): a PUT with an explicit
//!   `null` clears a numeric column to NULL (a real write — `fields_updated`
//!   counts it, the revision bumps, and the column can be set again); an
//!   OMITTED numeric field is left unchanged; a `null` on a TEXT field is
//!   NOT a clear (only the numeric fields are tri-state).
//!
//! Five `#[tokio::test]`s against a running backend (mock provider). Tests 1,
//! 3, and 4 use `Forest` for RAII cleanup (each uses a fresh app UUID, so the
//! test's own `DELETE` makes the Drop cleanup a no-op); tests 1b/1c/1d create
//! through the public `POST` and clean up with a trailing `DELETE` (no
//! orphans); test 2 needs no tree.
//! Job-link state is asserted via the read-only `/query` endpoint against the
//! `conversation_applications` m2m (plan 0044 Inc 2).

use reqwest::{Client, StatusCode};
use serde_json::{json, Value};

use crate::testkit::{
    check_backend, delete_json_status, get_backend_url, get_json_status, get_parsed, post_json_status, put_json_status,
    Forest, ForestGrow, TreeSpec,
};

/// Run a read-only SELECT against the `/query` endpoint and return the
/// `data` rows (each an object keyed by column name). Plan 0044 Inc 2:
/// job-link state lives in the `conversation_applications` m2m, so link
/// assertions read it here (the conversations row no longer carries
/// `application_id`).
async fn query_rows(client: &Client, base_url: &str, sql: &str) -> Vec<Value> {
    let (status, text) = post_json_status(client, &format!("{base_url}/query"), &json!({ "query": sql })).await;
    assert_eq!(status, StatusCode::OK, "the /query call must succeed: {text}");
    let val: Value = serde_json::from_str(&text).expect("/query body is JSON");
    val["data"].as_array().expect("/query returns a data array").clone()
}

/// The `application_id`s of every `conversation_applications` link row for a
/// conversation (empty when the conversation is not job-linked).
async fn conv_link_app_ids(client: &Client, base_url: &str, conv_id: &str) -> Vec<Value> {
    let rows = query_rows(
        client,
        base_url,
        &format!("SELECT application_id FROM conversation_applications WHERE conversation_id = '{conv_id}'"),
    )
    .await;
    rows.into_iter().map(|r| r["application_id"].clone()).collect()
}

/// 1. Full CRUD flow: create (via grow) → list → get → partial put → get →
///    delete (unlinks) → get 404s.
#[tokio::test]
async fn applications_crud_flow() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    // grow() creates the app (company "TestApp-CRUD App") and a conversation
    // linked to it, both registered for RAII cleanup.
    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("CRUD App").application_id(app_id.clone()).root_user("hello").root_assy("mock: hello"))
        .await;

    // (1) The list shows the job.
    let (status, list) = get_parsed(&client, &format!("{base_url}/applications")).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    let arr = list.as_array().expect("the list is an array");
    assert!(arr.iter().any(|item| item["id"] == json!(app_id)), "the created job must be in the list: {list}");

    // (2) Get returns the full row.
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["id"], json!(app_id));
    assert_eq!(row["company"], json!("TestApp-CRUD App"));

    // (3) Partial PUT: provide only `score`. It must be set; the absent
    //     `company` and `job_title` must be unchanged.
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({ "score": 85 })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    assert_eq!(put_val["fields_updated"], json!(1));

    let (status, row2) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row2}");
    assert_eq!(row2["score"], json!(85), "the provided field is set");
    assert_eq!(row2["company"], json!("TestApp-CRUD App"), "an absent field is unchanged");
    assert_eq!(row2["job_title"], Value::Null, "an absent field stays null");

    // (4) DELETE unlinks the one linked conversation (the conversation row
    //     itself survives — plan 0044 Inc 2).
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
    assert_eq!(del_val["links_removed"], json!(1));

    // (5) The row is gone.
    let (status, _) = get_parsed(&client, &format!("{base_url}/applications/{app_id}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
}

/// 1b. Plan 0042 D2 — `GET /applications` returns the FULL field set (the
///     richer projection). Every `Application` column is present on each list
///     item, and the fields we set on the seeded application (`reasons`,
///     `company_score`, `job_type`, `llm_score`) round-trip correctly. The
///     `reasons` assertion is RED before the widening (the lean projection
///     omitted it) and GREEN after.
#[tokio::test]
async fn applications_list_returns_full_projection() {
    let client = Client::new();
    let base_url = get_backend_url();

    // Seed a job through the public POST with the full-field-set values we
    // will assert on. A plain POST creates only the application row (no
    // conversation, no link), so the trailing DELETE cleans up fully.
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({
            "company": "FullProj Co",
            "company_score": 42,
            "llm_score": 7,
            "job_title": "Senior Engineer",
            "source": "referral",
            "reasons": "strong system-design fit",
            "job_type": "full-time",
            "extra_stats": "{\"referrals\": 2}",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    // The list returns the full field set on the seeded item.
    let (status, list) = get_parsed(&client, &format!("{base_url}/applications")).await;
    assert_eq!(status, StatusCode::OK, "body: {list}");
    let item = list
        .as_array()
        .expect("the list is an array")
        .iter()
        .find(|i| i["id"] == json!(created_id))
        .expect("the seeded job must be in the list");

    // Every full-row field key is present (the lean projection would lack the
    // 17 beyond id/company/job_title/source/score).
    let full_fields: &[&str] = &[
        "id",
        "company",
        "company_score",
        "llm_score",
        "source",
        "resume_version",
        "job_title",
        "job_description",
        "applicants",
        "cover_letter",
        "response_delay",
        "initial_response",
        "interview_invite",
        "code_challenge",
        "first_interview",
        "tech_interview",
        "declined_referred",
        "score",
        "reasons",
        "job_type",
        "extra_stats",
        "revision",
        "created_at",
    ];
    for field in full_fields {
        assert!(item.get(field).is_some(), "the list item must carry `{field}`: {item}");
    }

    // The values we set round-trip (not just presence).
    assert_eq!(item["company"], json!("FullProj Co"));
    assert_eq!(item["company_score"], json!(42));
    assert_eq!(item["llm_score"], json!(7));
    assert_eq!(item["job_title"], json!("Senior Engineer"));
    assert_eq!(item["source"], json!("referral"));
    assert_eq!(
        item["reasons"],
        json!("strong system-design fit"),
        "reasons (absent from the old lean projection) must be present and correct"
    );
    assert_eq!(item["job_type"], json!("full-time"));
    assert_eq!(item["extra_stats"], json!("{\"referrals\": 2}"));

    // Cleanup: a plain POST created only the application row, so the DELETE
    // leaves no rows behind.
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
}

/// 1c. Plan 0043 Inc 2 — the `revision` counter: a row created through the
///     public `POST` starts at `revision == 1` (the INSERT binds `1`); every
///     REAL `PUT` (≥1 field) bumps it by exactly one; a no-op `PUT` (zero
///     fields) leaves it untouched. The testkit does NOT create applications
///     through the HTTP create handler (it does a raw `INSERT OR IGNORE`), so
///     the create→1 assertion is only reachable through this API test.
#[tokio::test]
async fn applications_revision_bumps_on_write() {
    let client = Client::new();
    let base_url = get_backend_url();

    // Create through the public POST (the testkit's raw INSERT would start at
    // the migration default 0, which is what this test is asserting against).
    let company = format!("RevBump Co-{}", uuid::Uuid::new_v4().simple());
    let (status, create_text) =
        post_json_status(&client, &format!("{base_url}/applications"), &json!({ "company": company })).await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    // (1) A freshly created row has revision == 1 (the INSERT binds `1`).
    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["revision"], json!(1), "a created row must start at revision 1");

    // (2) A real PUT (one field) reports fields_updated == 1 and bumps to 2.
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "score": 85 })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    assert_eq!(put_val["fields_updated"], json!(1));

    let (status, row2) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row2}");
    assert_eq!(row2["revision"], json!(2), "a real PUT must bump the revision to 2");

    // (3) A no-op PUT (zero fields) reports fields_updated == 0 and leaves the
    //     revision unchanged at 2.
    let (status, noop_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {noop_text}");
    let noop_val: Value = serde_json::from_str(&noop_text).expect("PUT body is JSON");
    assert_eq!(noop_val["fields_updated"], json!(0));

    let (status, row3) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row3}");
    assert_eq!(row3["revision"], json!(2), "a no-op PUT must not bump the revision");

    // Cleanup: the POST created only the application row, so the DELETE leaves
    // no rows behind.
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
}

/// 1d. Plan 0121 D9 — the tri-state numeric contract on PUT: an explicit
///     `null` clears the column to NULL (a real write — `fields_updated`
///     counts it, the revision bumps, and the cleared column can be set
///     again); an OMITTED numeric field leaves the column unchanged; and a
///     `null` on a text field is NOT a clear (only the numeric fields are
///     tri-state — for the others, `null` behaves like absent). No orphans:
///     the row is created through the public POST (tracked by the response
///     id) and deleted at the end.
#[tokio::test]
async fn applications_numeric_tri_state_clear_and_omit() {
    let client = Client::new();
    let base_url = get_backend_url();

    // Seed through the public POST with numeric values to clear and re-set,
    // plus a text field whose stability we assert across the writes.
    let company = format!("TriState Co-{}", uuid::Uuid::new_v4().simple());
    let (status, create_text) = post_json_status(
        &client,
        &format!("{base_url}/applications"),
        &json!({ "company": company, "score": 85, "applicants": 12, "reasons": "initial note" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {create_text}");
    let created: Value = serde_json::from_str(&create_text).expect("create body is JSON");
    let created_id = created["id"].as_str().expect("the create response carries an id");

    // (1) An explicit null on a numeric field CLEARS the column to NULL — a
    //     real write: both clears count in fields_updated and the revision
    //     bumps 1 → 2.
    let (status, put_text) = put_json_status(
        &client,
        &format!("{base_url}/applications/{created_id}"),
        &json!({ "score": null, "applicants": null }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    assert_eq!(put_val["fields_updated"], json!(2), "each cleared column counts as a set column");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["score"], Value::Null, "an explicit null clears score to NULL");
    assert_eq!(row["applicants"], Value::Null, "an explicit null clears applicants to NULL");
    assert_eq!(row["revision"], json!(2), "a clear is a real write: the revision bumps");
    assert_eq!(row["reasons"], json!("initial note"), "an absent field is unchanged");

    // (2) The cleared column can be set again (proves a real NULL, not a skip
    //     of the original value).
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "score": 90 })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["score"], json!(90), "a cleared column can be set again");
    assert_eq!(row["applicants"], Value::Null, "the other cleared column stays cleared");

    // (3) An OMITTED numeric field leaves the column unchanged.
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "applicants": 7 })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    assert_eq!(put_val["fields_updated"], json!(1), "only the provided column is set");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["applicants"], json!(7));
    assert_eq!(row["score"], json!(90), "an omitted numeric field is unchanged");

    // (4) A null on a TEXT field is NOT a clear (contract boundary: only the
    //     numeric fields are tri-state) — a no-op: zero fields set, the
    //     revision is untouched.
    let (status, put_text) =
        put_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({ "reasons": null })).await;
    assert_eq!(status, StatusCode::OK, "body: {put_text}");
    let put_val: Value = serde_json::from_str(&put_text).expect("PUT body is JSON");
    assert_eq!(put_val["fields_updated"], json!(0), "a null text field is not a change (null behaves like absent)");

    let (status, row) = get_parsed(&client, &format!("{base_url}/applications/{created_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {row}");
    assert_eq!(row["reasons"], json!("initial note"), "a null text field leaves the column unchanged");
    assert_eq!(row["revision"], json!(4), "the text-null no-op did not bump the revision");

    // Cleanup: the POST created only the application row, so the DELETE leaves
    // no rows behind.
    let (status, del_text) =
        delete_json_status(&client, &format!("{base_url}/applications/{created_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {del_text}");
    let del_val: Value = serde_json::from_str(&del_text).expect("DELETE body is JSON");
    assert_eq!(del_val["status"], json!("deleted"));
}

/// 2. A missing id 404s raw on every mutating/reading verb, naming the id.
#[tokio::test]
async fn applications_missing_id_404s_raw() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;

    let missing = uuid::Uuid::new_v4().to_string();
    let url = format!("{base_url}/applications/{missing}");

    // GET
    let (status, text) = get_json_status(&client, &url).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");

    // PUT
    let (status, text) = put_json_status(&client, &url, &json!({ "score": 1 })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");

    // DELETE
    let (status, text) = delete_json_status(&client, &url, &json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "body: {text}");
    assert!(text.contains(&missing), "the 404 must name the missing id: {text}");
}

/// 3. Deleting a job UNLINKS its conversation (plan 0044 Inc 2): only the
///    `conversation_applications` m2m row is removed (its `application_id` FK
///    is `ON DELETE CASCADE`); the linked conversation and its messages
///    SURVIVE, and the response reports `links_removed`. This is the inversion
///    of the old cascade contract, where deleting the app deleted the
///    conversation (the `conversations.application_id` FK was `ON DELETE
///    CASCADE`) — the bug this increment fixes.
#[tokio::test]
async fn applications_delete_unlinks_conversations() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    let forest = Forest::fresh()
        .await
        .grow(TreeSpec::new("Unlink App").application_id(app_id.clone()).root_user("hi").root_assy("mock: hi"))
        .await;

    let conv_id = forest.first_conv_id();

    // The conversation exists before the delete and is job-linked.
    let (status, before) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "the conversation must exist before the delete");
    assert!(
        !before["messages"].as_array().unwrap_or(&Vec::new()).is_empty(),
        "the conversation must carry its messages: {before}"
    );
    assert_eq!(
        conv_link_app_ids(&client, &base_url, &conv_id).await,
        vec![json!(app_id)],
        "the conversation must be job-linked before the delete"
    );

    // Delete the job: only the m2m link row is removed.
    let (status, text) = delete_json_status(&client, &format!("{base_url}/applications/{app_id}"), &json!({})).await;
    assert_eq!(status, StatusCode::OK, "body: {text}");
    let val: Value = serde_json::from_str(&text).expect("DELETE body is JSON");
    assert_eq!(val["links_removed"], json!(1));

    // The link row is gone (the m2m no longer references the conversation).
    assert_eq!(
        conv_link_app_ids(&client, &base_url, &conv_id).await,
        Vec::<Value>::new(),
        "the conversation_applications link row must be removed by the delete"
    );

    // The conversation SURVIVES with its messages intact (the inversion): the
    // two entities are independent; deleting one never cascades into the
    // other.
    let (status, after) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the conversation must survive the job delete (it is no longer cascade-removed): {after}"
    );
    assert!(
        !after["messages"].as_array().unwrap_or(&Vec::new()).is_empty(),
        "the conversation's messages must survive the job delete: {after}"
    );

    let _ = forest; // alive until here: its Drop cleanup is a no-op now.
}

/// 4. Fork is path-derived (plan 0045): forking a job-linked conversation
///    whose viewed path NEVER touched the app yields a fork with NO link
///    rows — a parent link the cloned path never touched with a write is
///    NOT inherited. The parent's link is seeded through the testkit's
///    `TreeSpec::application_id` (the m2m row via SQL), so the link exists
///    on the parent while the path carries no `@@jd-app … write` marker to
///    derive from. The positive case — the fork inherits exactly the
///    touched path's apps — is covered by
///    `conversation_applications::fork_links_derived_from_the_cloned_path`.
///    Verified through the m2m via `/query` (plan 0044 Inc 2 — the
///    conversation row no longer carries `application_id`).
#[tokio::test]
async fn fork_does_not_inherit_untouched_parent_link() {
    let client = Client::new();
    let base_url = get_backend_url();
    let app_id = uuid::Uuid::new_v4().to_string();

    // A job-linked conversation (m2m seeded via TreeSpec) whose root chat
    // pair never touches the app; fork at the root assistant (on the viewed
    // path).
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Fork Link App")
                .application_id(app_id.clone())
                .root_user("hello")
                .root_assy("mock: hello")
                .fork("$root_assistant", "Forked Job Link"),
        )
        .await;

    // The source conversation is job-linked (sanity).
    let src_id = forest.first_conv_id();
    let (status, src) = get_parsed(&client, &format!("{base_url}/conversations/{src_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {src}");
    assert_eq!(
        conv_link_app_ids(&client, &base_url, &src_id).await,
        vec![json!(app_id)],
        "the source conversation must be job-linked to the app: {src}"
    );

    // The fork carries NO link rows (plan 0045 path-derived fork): the
    // parent's link was seeded without any write-marker touch in the viewed
    // path, so nothing is derived.
    let fork_id =
        forest.name_to_id.get("Forked Job Link").expect("the forked conversation is registered under its name");
    let (status, forked) = get_parsed(&client, &format!("{base_url}/conversations/{fork_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {forked}");
    assert_eq!(
        conv_link_app_ids(&client, &base_url, fork_id).await,
        Vec::<Value>::new(),
        "the fork must not inherit a parent link the viewed path never touched (plan 0045 path-derived fork): {forked}"
    );

    let _ = forest; // alive until here for RAII cleanup.
}
