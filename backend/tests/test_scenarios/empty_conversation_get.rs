//! Empty-conversation GET (plan 0051, inc 2): `GET /conversations/{id}` on a
//! conversation whose root leaf was deleted (zero messages) must return **200
//! with an EMPTY result** — `messages == []`, `selected_path_variants == []`,
//! `branch_viewed_child_variant == {}`. An empty conversation is a VALID empty
//! result, not an error.
//!
//! The bug: `get_conversation` (`handlers/conversations.rs`) calls
//! `tree::walk_selected_path`, which does
//! `find_root(...)?.ok_or_else(|| InternalError("No root message found"))?`.
//! An empty conversation has no root row (`parent_message_id IS NULL`), so
//! `find_root` returns `None` → **500**. The desired end state is a 200 with
//! the empty body; today the GET 500s.
//!
//! Reaching the empty state over the PUBLIC API (like a frontend user): the
//! delete handler (`handlers/apps.rs`) rejects a root-with-children delete
//! with a 400 ("cannot delete root message …: deleting it would remove the
//! whole conversation"), so a conversation is emptied bottom-up, deleting the
//! messages one at a time:
//!   1. `root_user` + `root_assy` → R (root U) → A0 (the root run head).
//!   2. `delete` the run (A0, `DeleteMode::Single`) → the runs route removes
//!      the run; R becomes a CHILDLESS U (a leaf).
//!   3. `delete` R (`DeleteMode::Single`) → R is now a leaf, so the messages
//!      route deletes it → the conversation has ZERO messages.
//! Then `GET /conversations/{id}` is asserted to be 200 with `messages == []`.
//!
//! No testkit shortcut is added: the growth uses the existing
//! `TreeSpec`/`Forest` public surface, and the GET is asserted through the
//! existing `get_json_status` helper (raw body, no panic on non-2xx) — the
//! same access pattern `poc_native_tool_call.rs` uses for its GET boundary.

use reqwest::StatusCode;

use crate::testkit::{get_json_status, DeleteMode, Forest, ForestGrow, TreeSpec};

/// An empty conversation (`GET /conversations/{id}` after its root leaf was
/// deleted) is a VALID empty result: it must return **200** with
/// `messages == []`, not a 500 from the root→leaf selected-path walk.
#[tokio::test]
async fn test_get_empty_conversation_returns_200_empty() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Empty Conversation GET")
                // Root chat: one POST that creates R (the root U) and its
                // head-A child A0 (the root run).
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: scope the MVP, pick the data source, build the scraper.")
                // Delete the run (A0) so R becomes a CHILDLESS U (a leaf). The
                // runs route removes the run; R keeps zero children. (A root
                // with a child cannot be deleted directly — the delete handler
                // 400s — so the run must go first.)
                .delete("$root_assistant", DeleteMode::Single)
                // R is now a leaf: delete it (the messages route) → the
                // conversation has ZERO messages (the empty-conversation state).
                .delete("$root_user", DeleteMode::Single),
        )
        .await;

    // The conversation is now empty (zero messages). Assert the GET is 200
    // with an EMPTY body — the desired end state.
    //
    // TODAY THIS FAILS: `get_conversation` walks the selected path from the
    // root, `find_root` returns `None` for the empty conversation, and the
    // handler maps that to a 500 ("No root message found").
    let conv_id = forest.first_conv_id();
    let (status, body) =
        get_json_status(&forest.client, &format!("{}/conversations/{}", forest.base_url, conv_id)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "GET of an empty conversation must return 200, got {status}: {body}"
    );

    // The empty body carries `messages == []` (and an empty selected path /
    // bvcv map — the `#[serde(default)]` fields).
    let value: serde_json::Value =
        serde_json::from_str(&body).expect("empty-conversation GET body is valid JSON");
    assert_eq!(
        value["messages"].as_array().map(|a| a.len()),
        Some(0),
        "an empty conversation must return messages == [], got: {body}"
    );
}
