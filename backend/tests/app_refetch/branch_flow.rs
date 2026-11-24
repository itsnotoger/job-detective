//! Plan 0078 B — the branch-flow staleness notice: a stale branch persists
//! the notice UNDER the U node (U → [v1, N → v2_head]); a quiet branch keeps
//! today's head-directly-under-U shape; and a repeated branch from a noticed
//! head resolves through the notice back to the U node.
use super::*;
use crate::testkit::asserts;
use crate::testkit::mock;
use crate::testkit::{BranchOp, ChatOp, Forest, ForestGrow, TreeSpec};

/// Plan 0078 B — the branch-flow staleness notice. When a branch re-scans a
/// viewed path that is stale, the synthetic notice is persisted UNDER the U
/// node (not above it, as in the chat flow) and the new run head hangs off the
/// notice: `U → [v1 (variant 1, untouched), N (variant 2) → v2_head (variant
/// 1)]`. v1's path stays byte-identical (cache-invariant). Asserts the full
/// persisted shape through the public conversation GET (the frontend's own
/// read path) and the response contract.
#[tokio::test]
async fn branch_notice_under_user_node() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // The base (a turn-1 fetch stamping the read marker at revision 1 on the
    // shared path, plus a quiet turn 2) + the stale branch, declaratively: the
    // bump lands between turn 2 and the branch (rev 1 → 2), and the branch
    // re-scans the viewed path (root→U2 inclusive) and fires the notice N
    // under U2.
    let spec = TreeSpec::new("branch_notice_under_user_node")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] });
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    // (2) Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let _u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    // (3) Turn 2 is quiet (nothing stale yet): it opens with the U node — no
    //     notice. run2 is a single text node (the mock's empty-fetch-set
    //     terminal text), so the run head is the assistant_message_id and
    //     run2's run_id is 'r_' || it.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    // (4) The bump advanced the revision to 2 — now stale relative to the
    //     turn-1 read marker at revision 1.
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // (5) The stale branch: a stale branch OPENS with the synthetic notice
    //     (N → v2_head → …), and the mock re-fetches.
    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    let v2_head = arr.get(1).expect("the notice is followed by the new run head");
    let v2_head_id = v2_head["id"].as_str().expect("the new run head carries an id").to_string();

    // (a) Response contract: the branch-parent is the U node (resolved through
    //     N), the new branch's topmost child is the notice (variant 2), and
    //     new_messages opens with N then the run head.
    asserts::field(branch, "/parent_message_id", &json!(u2_id));
    asserts::field(branch, "/variant", &json!(2));
    asserts::field(branch, "/conversation_id", &json!(conv_id));
    assert_ne!(
        branch["run_id"],
        json!(format!("r_{head2_id}")),
        "the branch produces a NEW run id (a sibling), not the branched one: {branch}"
    );
    asserts::field(branch, "/new_messages/0/id", &json!(notice_id));
    asserts::field(branch, "/new_messages/0/content_type", &json!("text"));

    // (b) The notice body: the [System notice] preamble plus the marker line
    //     stamping observed 1 → notified 2.
    let notice_text = text_block_text(notice, "branch notice node");
    assert!(notice_text.contains("[System notice]"), "the notice carries the [System notice] preamble: {notice_text}");
    assert!(
        notice_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "the notice stamps observed 1 -> notified 2: {notice_text}"
    );

    // (c) The mock re-fetched: the new run's first tool call is a
    //     get_application for this app (notified 2 > read 1).
    let tool_use = node_by_content_type(new_messages, "tool_use", "branch");
    let tu_block = block_of_type(&tool_use, "tool_use", "branch tool_use node");
    assert_eq!(tu_block["name"], json!("get_application"), "the re-fetch goes through get_application: {tu_block}");
    assert_eq!(tu_block["input"], json!({ "id": app_id }), "the re-fetch targets the same application: {tu_block}");

    // (d) Persisted shape (through the public conversation GET): N under U2 at
    //     variant 2, v1 (head2) untouched at variant 1, the new head under N at
    //     variant 1, and U2's bvcv repointed to N's variant (2).
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&u2_id);
    assert_eq!(u_row["role"], json!("user"), "the branch parent is the U node: {u_row}");
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(2),
        "U2's bvcv is repointed to the notice's variant (2): {u_row}"
    );

    let n_row = row(&notice_id);
    assert_eq!(n_row["role"], json!("synthetic"), "the notice is synthetic: {n_row}");
    assert_eq!(n_row["content_type"], json!("text"), "the notice is a text node: {n_row}");
    assert_eq!(
        n_row["parent_message_id"],
        json!(u2_id),
        "the notice hangs UNDER the U node (the 0078 B shape): {n_row}"
    );
    assert_eq!(n_row["variant"], json!(2), "the notice sits at variant 2 (one past v1's variant 1): {n_row}");
    assert_eq!(
        n_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the branch-flow notice is a member of the new run: its run_id is the run's id ('r_' || the new head's id): {n_row}"
    );
    assert_eq!(
        n_row["branch_viewed_child_variant"],
        json!(0),
        "the notice is a non-U node (bvcv 0, never keyed): {n_row}"
    );

    // v1 (the original run2 head) is untouched: still under U2 at variant 1,
    // its own run_id intact — the below-U placement keeps v1's path
    // byte-identical.
    let head2_row = row(&head2_id);
    assert_eq!(
        head2_row["parent_message_id"],
        json!(u2_id),
        "v1 (the original run head) is untouched under U2: {head2_row}"
    );
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");
    assert_eq!(head2_row["run_id"], json!(format!("r_{head2_id}")), "v1's run_id is unchanged: {head2_row}");

    // The new run head hangs off the notice at variant 1 (U → N → head).
    let v2_row = row(&v2_head_id);
    assert_eq!(
        v2_row["parent_message_id"],
        json!(notice_id),
        "the new run head hangs off the notice (U → N → head): {v2_row}"
    );
    assert_eq!(v2_row["variant"], json!(1), "the new run head is variant 1 under the notice: {v2_row}");
    assert_eq!(
        v2_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the new run head's run_id is 'r_' || its own id: {v2_row}"
    );

    // Run internals: the node below the new head (the re-fetch tool_result)
    // is a member of the same run — its run_id is the run's id too.
    let v2_internal = messages
        .iter()
        .find(|m| m["parent_message_id"] == json!(v2_head_id))
        .unwrap_or_else(|| panic!("the new run head must have a run-internal child: {conv}"))
        .clone();
    assert_eq!(
        v2_internal["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the run-internal member carries the new run's run_id: {v2_internal}"
    );

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}

/// Plan 0078 B — the quiet branch: when a branch re-scans a viewed path that is
/// NOT stale (no revision bump), there is no notice — the new run head hangs
/// directly under the U node at the next variant, exactly today's behavior.
/// Asserts the response and the persisted shape.
#[tokio::test]
async fn branch_quiet_head_directly_under_user_node() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // The base (a turn-1 fetch + a quiet turn 2) + a quiet branch (NO external
    // PUT): the re-scan sees observed 1 == live 1 → not stale → no notice.
    let spec = TreeSpec::new("branch_quiet_head_directly_under_user_node")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] })
        .delete_app(app_id.clone());
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    // Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let _u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    // Turn 2 is quiet (nothing stale): it opens with the U node — no notice.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    // (a) No notice: new_messages opens with the run head (not synthetic), and
    //     the branch-parent is the U node at variant 2 (head directly under U).
    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let first = arr.first().expect("a quiet branch's new_messages is non-empty");
    assert_ne!(first["role"], json!("synthetic"), "a quiet branch must NOT open with a synthetic notice: {first}");
    asserts::field(branch, "/parent_message_id", &json!(u2_id));
    asserts::field(branch, "/variant", &json!(2));
    let v2_head_id = first["id"].as_str().expect("the new run head carries an id").to_string();
    asserts::field(branch, "/run_id", &json!(format!("r_{v2_head_id}")));

    // (b) The mock did NOT re-fetch: the quiet run is a single text node
    //     ("app data is up to date"), so new_messages has exactly one node.
    assert_eq!(arr.len(), 1, "the quiet run (no re-fetch) is a single text node: {new_messages}");
    asserts::field(branch, "/new_messages/0/content_type", &json!("text"));

    // (c) Persisted shape: the new head hangs directly under U2 at variant 2
    //     (NOT under a notice), and U2's bvcv is repointed to 2.
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    // No synthetic node exists anywhere in the conversation.
    let any_synthetic = messages.iter().any(|m| m["role"] == json!("synthetic"));
    assert!(!any_synthetic, "a quiet branch must not persist a synthetic notice: {conv}");

    let u_row = row(&u2_id);
    assert_eq!(
        u_row["branch_viewed_child_variant"],
        json!(2),
        "U2's bvcv is repointed to the new head's variant (2): {u_row}"
    );

    let v2_row = row(&v2_head_id);
    assert_eq!(
        v2_row["parent_message_id"],
        json!(u2_id),
        "the new run head hangs directly under U2 (no notice): {v2_row}"
    );
    assert_eq!(v2_row["variant"], json!(2), "the new run head is variant 2 directly under U: {v2_row}");
    assert_eq!(
        v2_row["run_id"],
        json!(format!("r_{v2_head_id}")),
        "the new run head's run_id is 'r_' || its own id: {v2_row}"
    );
    // v1 (the original run2 head) is untouched at variant 1.
    let head2_row = row(&head2_id);
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");

    // The seeded app is cleaned by the spec's delete step (the grow arm
    // replays the public DELETE /applications, asserting 200 + status
    // "deleted" — the same wire as the original's end-of-test delete).
}

/// Plan 0078 B — a repeated branch from a noticed head. From the branch-notice
/// state (U → [v1, N → v2_head]), branch AGAIN from v2_head (whose parent is N).
/// The branch point must resolve THROUGH N back to U (not become a sibling
/// under N, which would give N two children and 500 the walker). The re-scan
/// sees the read marker (observed 1) but the notice N sits BELOW U and is
/// excluded, so it is still stale → a second notice N2 (variant 3) fires under
/// U, with the new head beneath it. No 500, walker intact.
#[tokio::test]
async fn branch_from_noticed_head_resolves_through_notice() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // The base + the stale branch (notice N under U2, v2_head under N) + a
    // SECOND branch from v2_head (the head under the first notice — whose
    // parent is N): the branch point must resolve THROUGH N back to U2.
    let spec = TreeSpec::new("branch_from_noticed_head_resolves_through_notice")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .branch(BranchOp { target: "$root_assistant_chat_0_assy", assy: "", tools: vec!["get_application".into()] })
        .branch(BranchOp {
            target: "$root_assistant_chat_0_assy_branch_0",
            assy: "",
            tools: vec!["get_application".into()],
        });
    let forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    // Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    let _u1_id = turn1["user_message_id"].as_str().expect("turn 1 carries a user_message_id (the U node)").to_string();
    assert_turn1_read_marker(turn1, &app_id);

    // Turn 2 is quiet (nothing stale yet): it opens with the U node — no
    // notice.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    asserts::field(turn2, "/new_messages/0/role", &json!("user"));
    let u2_id = turn2["user_message_id"].as_str().expect("turn 2 carries a user_message_id (the U node)").to_string();
    let head2_id = turn2["assistant_message_id"]
        .as_str()
        .expect("turn 2 carries an assistant_message_id (the single-text run2 head)")
        .to_string();

    // The bump advanced the revision to 2 — now stale relative to the turn-1
    // read marker at revision 1.
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // The first (stale) branch: it OPENS with the synthetic notice N under
    // U2, and the new run head hangs off N.
    let branch =
        forest.op_response("$root_assistant_chat_0_assy_branch_0").expect("the branch op response is recorded");
    let new_messages = &branch["new_messages"];
    let arr = new_messages.as_array().expect("branch new_messages is an array");
    let notice = arr.first().expect("a stale branch's new_messages is non-empty");
    asserts::field(branch, "/new_messages/0/role", &json!("synthetic"));
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    // Branch AGAIN from v2_head (the head under the first notice).
    let branch2 = forest
        .op_response("$root_assistant_chat_0_assy_branch_0_branch_0")
        .expect("the second branch op response is recorded");

    // (a) The branch point resolved THROUGH N back to U (NOT a sibling under
    //     N): parent is U2, and the topmost child is a NEW notice N2 at
    //     variant 3 (one past the first notice's variant 2).
    asserts::field(branch2, "/parent_message_id", &json!(u2_id));
    asserts::field(branch2, "/variant", &json!(3));
    let new_messages2 = &branch2["new_messages"];
    let arr2 = new_messages2.as_array().expect("branch 2 new_messages is an array");
    let n2 = arr2.first().expect("the second branch opens with its notice");
    asserts::field(branch2, "/new_messages/0/role", &json!("synthetic"));
    let n2_id = n2["id"].as_str().expect("N2 carries an id").to_string();
    let v3_head = arr2.get(1).expect("N2 is followed by the new run head");
    let v3_head_id = v3_head["id"].as_str().expect("v3 head carries an id").to_string();

    // (b) N2's body is the same stale marker (observed 1 → notified 2 — the
    //     re-scan still sees only the turn-1 read marker; N1 is below U).
    let n2_text = text_block_text(n2, "N2 node");
    assert!(
        n2_text.contains(&format!("@@jd-app {app_id} notice observed:1 notified:2")),
        "N2 re-notifies the same stale observation: {n2_text}"
    );

    // (c) Persisted shape: N2 under U2 at variant 3, the new head under N2 at
    //     variant 1, U2's bvcv repointed to 3, and v1 (variant 1) + N1
    //     (variant 2) untouched.
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let row = |id: &str| -> Value {
        messages
            .iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("node {id} must be in the conversation tree: {conv}"))
            .clone()
    };

    let u_row = row(&u2_id);
    assert_eq!(u_row["branch_viewed_child_variant"], json!(3), "U2's bvcv is repointed to N2's variant (3): {u_row}");

    let n2_row = row(&n2_id);
    assert_eq!(
        n2_row["parent_message_id"],
        json!(u2_id),
        "N2 hangs under U2 (NOT under N1 — that would give N1 two children): {n2_row}"
    );
    assert_eq!(n2_row["variant"], json!(3), "N2 sits at variant 3: {n2_row}");
    assert_eq!(n2_row["role"], json!("synthetic"), "N2 is synthetic: {n2_row}");

    let v3_row = row(&v3_head_id);
    assert_eq!(v3_row["parent_message_id"], json!(n2_id), "the new head hangs under N2: {v3_row}");
    assert_eq!(v3_row["variant"], json!(1), "the new head is variant 1 under N2: {v3_row}");
    assert_eq!(
        v3_row["run_id"],
        json!(format!("r_{v3_head_id}")),
        "the new head's run_id is 'r_' || its own id: {v3_row}"
    );

    // N1 and v1 are untouched: N1 still under U2 at variant 2, v1 at variant 1.
    let n1_row = row(&notice_id);
    assert_eq!(n1_row["variant"], json!(2), "N1 keeps variant 2: {n1_row}");
    assert_eq!(n1_row["parent_message_id"], json!(u2_id), "N1 is still under U2: {n1_row}");
    let head2_row = row(&head2_id);
    assert_eq!(head2_row["variant"], json!(1), "v1 keeps variant 1: {head2_row}");

    delete_app(&forest.client, &forest.base_url, &app_id).await;
}
