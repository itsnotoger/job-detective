//! Plan 0102 increment 5 issue 2 (keep-flagging side): a GENUINE dead end —
//! a run_id-NULL chat-flow staleness notice left childless under its U after
//! its run was deleted — must STILL be flagged as `notice_leaf` by validate.
//!
//! The issue-2 fix to the `notice_leaf` query (conversations.rs) excludes ONLY
//! the first-class user-run N (plan 0102 DD1: a synthetic child of a U with
//! `run_id = 'r_' || U.id` — the paused `[U, N]` user run, a legal continuable
//! state, pinned in `test_scenarios/validate_paused_user_run.rs`). A chat-flow
//! staleness notice (plan 0043/0081: run_id NULL, the U node's child above the
//! run head) whose run is deleted is a different shape: its run is gone, the
//! notice is stranded as a leaf, and chat rejects a turn from it (plan 0096
//! I4) — so it stays an ERROR `notice_leaf`. The fix's exclusion is keyed on
//! the run_id discriminator, which a run_id-NULL notice never matches, so this
//! shape is untouched.
//!
//! Setup (public API only — the same flow as `refetch.rs`'s round trip, plus
//! the public run delete, no DSL, no shortcuts):
//!   1. create an application; chat turn 1 fetches it (read marker at rev 1);
//!   2. bump the application to rev 2; chat turn 2 inserts the staleness
//!      notice N (run_id NULL) under U2, above the run head (shape
//!      `A1 → U2 → N → C → R → A2`);
//!   3. delete the run (`r_{head}`) through the public runs route — N is NOT a
//!      run member (run_id NULL), so it SURVIVES and becomes a leaf:
//!      `A1 → U2 → N`;
//!   4. validate must report the `notice_leaf` for N (level=error,
//!      on_active_path=true — N is the current leaf) as the ONLY violation.
//!
//! The conversation is removed by the module's [`ConversationCleanup`] drop
//! guard; the application row is a separate table and is deleted through the
//! public DELETE at the end (the convention of the sibling tests).
use super::*;

/// Deleting the run under a chat-flow staleness notice strands the notice as a
/// leaf under its U — a genuine dead end that validate must still flag as
/// `notice_leaf` (level=error, on the active path) after the issue-2 fix
/// excludes the first-class user-run N.
#[tokio::test]
async fn test_validate_staleness_notice_leaf_after_run_delete() {
    let client = Client::new();
    let base_url = get_backend_url();
    check_backend(&client, &base_url).await;
    let mut cleanup = ConversationCleanup::new();

    // (1) Create the application (revision 1) and fetch it in chat turn 1
    //     (stamping the read marker at revision 1).
    let app_id = create_app(&client, &base_url).await;
    let (conv_id, a1_id, turn1) = turn1_refetch(&client, &base_url, &app_id).await;
    cleanup.track(&conv_id);
    assert_turn1_read_marker(&turn1, &app_id);

    // (2) Bump the application to revision 2 — now stale vs the turn-1 marker.
    put_bump_rev2(&client, &base_url, &app_id).await;

    // (3) Chat turn 2: the staleness scan inserts the synthetic notice N
    //     (run_id NULL) under U2, above the run head, and the mock re-fetches.
    //     The dense pre-op bvcv map is synced verbatim from turn 1's response
    //     (exactly what the frontend sends).
    let mut turn2_body = json!({
        "conversation_id": conv_id,
        "message": "is it still the same?",
        "parent_id": a1_id,
        "tools": ["get_application"],
        "model_id": "test-model",
    });
    turn2_body["branch_viewed_child_variant"] = turn1["branch_viewed_child_variant"].clone();
    let turn2: Value = post_run(&client, &format!("{base_url}/"), &turn2_body).await;

    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");
    // The turn opens with the U node; the notice is the SECOND node (the U
    // node's child, above the run head — the 0081 follow-up shape).
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    assert_eq!(notice["role"], json!("synthetic"), "the notice is the second new node (the U node's child): {notice}");
    let notice_id = notice["id"].as_str().expect("the notice node carries an id").to_string();
    assert_eq!(
        notice["run_id"],
        Value::Null,
        "the chat-flow staleness notice is run_id NULL (not a run member): {notice}"
    );

    // The re-fetch run is C → R → A2 (the notice N is run_id NULL, NOT a run
    // member). Its head is the node whose run_id names its own id
    // ('r_' || own id) — the run-head criterion, identified role-agnostic
    // (it is the tool_use C node, not the terminal assistant text A2).
    let head = arr2
        .iter()
        .find(|n| {
            let id = n["id"].as_str().unwrap_or("");
            n["run_id"] == json!(format!("r_{id}"))
        })
        .expect("turn 2 carries a run head (a node whose run_id names its own id)");
    let head_id = head["id"].as_str().expect("the run head carries an id").to_string();
    assert_ne!(head_id, notice_id, "the run head is not the run_id-NULL notice: {head}");

    // (4) Delete the run through the public runs route (single mode, dense
    //     pre-op map synced verbatim from turn 2's response). N is not a run
    //     member (run_id NULL), so it SURVIVES and becomes a leaf: A1 → U2 → N.
    let mut delete_body = json!({ "delete_sibling_set": false });
    delete_body["branch_viewed_child_variant"] = turn2["branch_viewed_child_variant"].clone();
    let (status, delete_text) =
        delete_json_status(&client, &format!("{base_url}/conversations/{conv_id}/runs/r_{head_id}"), &delete_body)
            .await;
    assert_eq!(status, StatusCode::OK, "deleting the noticed run (single mode) must succeed: {delete_text}");
    let delete_val: Value = serde_json::from_str(&delete_text).expect("delete body is JSON");
    assert_eq!(delete_val["status"], json!("deleted"), "the run is deleted: {delete_val}");

    // Post-delete persisted shape (through the public conversation GET — the
    // frontend's own read path): N survived the run delete and is a LEAF.
    let (status, conv) = get_parsed(&client, &format!("{base_url}/conversations/{conv_id}")).await;
    assert_eq!(status, StatusCode::OK, "body: {conv}");
    let messages = conv["messages"].as_array().expect("the conversation carries its messages");
    let notice_row = messages
        .iter()
        .find(|m| m["id"] == json!(notice_id))
        .unwrap_or_else(|| panic!("the run_id-NULL staleness notice {notice_id} must survive the run delete: {conv}"))
        .clone();
    // Premise: this is the run_id-NULL staleness shape (NOT the first-class
    // user-run N) — the fix's exclusion is keyed on run_id, so a NULL run_id
    // never matches and this shape stays flaggable.
    assert_eq!(
        notice_row["run_id"],
        Value::Null,
        "the stranded notice is run_id NULL (the staleness shape, not the first-class user-run N): {notice_row}"
    );
    let n_children: Vec<Value> =
        messages.iter().filter(|m| m["parent_message_id"] == json!(notice_id)).cloned().collect();
    assert!(n_children.is_empty(), "the notice is a LEAF after the run delete (no children): {n_children:?}");

    // (5) Validate: the stranded leaf notice is a genuine dead end (chat
    //     rejects a turn from it) — the `notice_leaf` ERROR is reported on the
    //     active path (N is the current leaf), and it is the ONLY violation
    //     (no misplaced_notice: N's parent is a U; no invariant: the bvcv stays
    //     well-formed after the public delete). The issue-2 exclusion (keyed on
    //     `run_id = 'r_' || parent.id`) must not over-exclude this shape:
    //     run_id NULL never matches the discriminator.
    let (status, val) = validate(&client, &base_url, &conv_id).await;
    assert_eq!(status, StatusCode::OK, "the validate endpoint returns 200: {val}");
    let arr = val["violations"].as_array().expect("violations is an array");
    arr.iter()
        .find(|v| {
            v["type"] == "notice_leaf"
                && v["node_id"] == json!(notice_id)
                && v["level"] == "error"
                && v["on_active_path"] == true
        })
        .unwrap_or_else(|| {
            panic!(
                "no notice_leaf violation (level=error, on_active_path=true) for the stranded leaf notice {notice_id} in {val}"
            )
        });
    assert_eq!(arr.len(), 1, "the only violation is the notice_leaf: {val}");

    // Cleanup: the application row is separate from the conversation (the
    // guard deletes the conversation at drop; no job link exists — plain
    // reads only).
    delete_app(&client, &base_url, &app_id).await;
}
