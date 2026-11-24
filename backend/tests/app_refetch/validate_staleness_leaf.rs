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
//! the public run delete): the tree is the declarative spec — the marker root
//! chat (the fetch that stamps the read marker at revision 1), the mid-tree
//! `bump_app` step (the revision-2 PUT, replayed as a public PUT between the
//! chats), the turn-2 chat (the notice + the re-fetch run), and the
//! single-mode run delete (the public runs route, with the dense pre-op map
//! from the DSL's tracked navigation state). The wire facts are asserted on
//! the recorded op responses; the validate call goes through
//! `Forest::validate` (the public GET /validate wrapper, plan 0135 I2 / D14).
//!
//! The conversation is removed by the Forest's drop guard; the application
//! row is a separate table and is deleted through the public DELETE at the
//! end (the convention of the sibling tests).
use super::*;
use crate::testkit::mock;
use crate::testkit::{asserts, ChatOp, DeleteMode, Forest, ForestGrow, TreeSpec};

/// Deleting the run under a chat-flow staleness notice strands the notice as a
/// leaf under its U — a genuine dead end that validate must still flag as
/// `notice_leaf` (level=error, on the active path) after the issue-2 fix
/// excludes the first-class user-run N.
#[tokio::test]
async fn test_validate_staleness_notice_leaf_after_run_delete() {
    let mut forest = Forest::fresh().await;
    let app_id = forest.seed_app(AppSeed::new("Acme").job_title("Backend Engineer")).await;

    // (1) The marker root chat fetches the application (stamping the read
    //     marker at revision 1); (2) the mid-tree bump takes the application
    //     to revision 2 — now stale vs the turn-1 marker; (3) the turn-2 chat
    //     inserts the staleness notice N (run_id NULL) under U2, above the
    //     run head (shape `A1 → U2 → N → C → R → A2`), and the mock
    //     re-fetches; (4) the single-mode run delete targets the re-fetch run
    //     (the delete resolves the run through its head — the same
    //     role-agnostic run-head criterion the original applied): N is NOT a
    //     run member (run_id NULL), so it SURVIVES and becomes a leaf:
    //     `A1 → U2 → N`.
    let spec = TreeSpec::new("test_validate_staleness_notice_leaf_after_run_delete")
        .root_user(format!("{} show me this application", mock::app_refetch(&[&app_id])))
        .root_assy("mock: hi")
        .root_tools(["get_application"])
        .bump_app(app_id.clone(), json!({ "job_title": "Senior Backend Engineer" }))
        .chat(ChatOp {
            target: "$root_assistant",
            message: "is it still the same?",
            user: "",
            assy: "",
            tools: vec!["get_application".into()],
        })
        .delete("$root_assistant_chat_0_assy", DeleteMode::Single);
    let mut forest = forest.grow(spec).await;
    let conv_id = forest.first_conv_id();

    // Turn 1: the fetch stamped the read marker at revision 1.
    let turn1 = forest.op_response("root_chat").expect("the root chat op response is recorded");
    assert_turn1_read_marker(turn1, &app_id);

    // The bump advanced the revision to 2 (stale vs the turn-1 read marker).
    let (status, row) = get_parsed(&forest.client, &format!("{}/applications/{app_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
    asserts::field(&row, "/revision", &json!(2));

    // Turn 2: the staleness scan inserts the synthetic notice N (run_id NULL)
    // under U2, above the run head, and the mock re-fetches.
    let turn2 = forest.op_response("$root_assistant_chat_0").expect("the turn-2 chat op response is recorded");
    let new_messages2 = &turn2["new_messages"];
    let arr2 = new_messages2.as_array().expect("turn 2 new_messages is an array");
    // The turn opens with the U node; the notice is the SECOND node (the U
    // node's child, above the run head — the 0081 follow-up shape).
    let notice = arr2.get(1).expect("turn 2 new_messages has a notice as its second node");
    asserts::field(turn2, "/new_messages/1/role", &json!("synthetic"));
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

    // The single-mode run delete: N is not a run member (run_id NULL), so it
    // SURVIVES and becomes a leaf: A1 → U2 → N.
    let delete_val =
        forest.op_response("$root_assistant_chat_0_assy_delete_0").expect("the delete op response is recorded");
    asserts::field(delete_val, "/status", &json!("deleted"));

    // Post-delete persisted shape (through the public conversation GET — the
    // frontend's own read path): N survived the run delete and is a LEAF.
    let (status, conv) = get_parsed(&forest.client, &format!("{}/conversations/{conv_id}", forest.base_url)).await;
    asserts::status(status, StatusCode::OK);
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
    let (status, val) = forest.validate("test_validate_staleness_notice_leaf_after_run_delete").await;
    asserts::status(status, StatusCode::OK);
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
    // Forest's drop guard deletes the conversation at drop; no job link exists
    // — plain reads only).
    delete_app(&forest.client, &forest.base_url, &app_id).await;
}
