//! Chat under a childless U: verify that attempting to `chat` when the active
//! path ends at a *childless user node* (a U whose run was deleted) is
//! rejected with a specific 400, rather than accepted with a broken dense-bvcv
//! map.
//!
//! The bug: `chat()` under a childless U currently inserts a new U under the
//! old U (a U→U edge) and builds the post-op `branch_viewed_child_variant` as
//! `payload + {new_U → 1}` only. The old U then has ≥1 child, but the dense
//! bvcv invariant (handlers/bvcv.rs Check 2) requires an entry for it — so the
//! response violates the invariant and the NEXT edit op 400s. Today the
//! chat-under-childless-U returns 200 (with a broken map); after the fix it
//! must return a 400 whose body names that the parent is not a valid
//! generation point.
//!
//! Setup (public API, like a frontend user):
//!   1. `root_user` + `root_assy` → R (the root U) with its head-A child A0
//!      (the root run). The root chat is one POST that creates the 2-node
//!      chain R(U) → A0(A); R now has a child, so R is NOT a leaf and is not a
//!      valid chat parent.
//!   2. `chat` under A0 (a legitimate leaf assistant) → creates a run under
//!      A0: U1 (a U node, parent=A0) → A1 (the run head A). The current leaf
//!      is now A1.
//!   3. `delete` the run (A1, DeleteMode::Single) → the runs route deletes
//!      just the run (A1 + its subtree), leaving U1 in the tree as a
//!      CHILDLESS U (0 children). The viewed path retracts to end at U1. This
//!      is the bug state.
//!   4. `chat` under U1 → the parent resolves to the childless U1, which is a
//!      leaf (passes the is_leaf check) but is NOT a valid generation point
//!      (not a leaf assistant, not a new-conversation null) → must 400.
//!
//! Consequence of the fix: the rejected chat creates no node, so the childless
//! U keeps zero children — no U→U pair ever arises, and the persisted dense
//! bvcv stays correct (only the root U is keyed).

use crate::testkit::{ChatOp, DeleteMode, Forest, ForestAssert, ForestGrow, TreeSpec};

#[tokio::test]
async fn test_chat_under_childless_u_rejected() {
    let forest = Forest::fresh()
        .await
        .grow(
            TreeSpec::new("Chat Under Childless U")
                // Root chat: one POST that creates R (the root U) and its
                // head-A child A0. R now has a child, so it is NOT a leaf and
                // is not a valid chat parent.
                .root_user("What is the plan for this project?")
                .root_assy("Here is the plan: first scope the MVP, then pick the data source, then build the scraper.")
                // Legitimate second chat under the head A (a leaf assistant):
                // creates a run under A0 — U1 (a U node) → A1 (the run head).
                .chat(ChatOp {
                    target: "$root_assistant",
                    message: "Can you elaborate on the first step?",
                    user: "$run_u",
                    assy: "$run_a",
                    tools: Vec::new(),
                })
                // Delete the run (the head A, A1) so U1 becomes a CHILDLESS U:
                // the runs route removes just the run (A1 + its subtree) and
                // leaves U1 in the tree with 0 children. The viewed path
                // retracts to end at the childless U1 — the bug state.
                .delete("$run_a", DeleteMode::Single)
                // Attempt to chat again: the parent resolves to the childless
                // U1, which is a leaf (passes is_leaf) but is NOT a valid
                // generation point → must 400.
                .expect_chat_rejected(
                    "$run_u",
                    "Any other details?",
                    "not a valid generation point",
                ),
        )
        .await;

    let tree = forest.first_tree();

    // The rejected chat created nothing: only the 3 setup nodes remain
    // (R, A0, and the childless U1).
    assert_eq!(
        tree.message_count(),
        3,
        "only $root_user, $root_assistant, and the childless $run_u should remain after the rejected chat"
    );
    // The childless U has no children: the rejected chat added no node, so no
    // U→U pair arose under $run_u.
    tree.assert_child_count("$run_u", 0);

    // Post-op persisted dense bvcv: only R (a U with ≥1 child) is keyed at 1.
    // A0 is a non-U row (never keyed); the childless U1's entry is dropped.
    // Exact equality pins the complete dense key set.
    forest.assert_persisted_bvcv(&[("$root_user", 1)]);
}
