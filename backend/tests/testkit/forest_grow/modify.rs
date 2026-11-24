//! Grow steps for the MODIFY family: `Edit`, `Delete`, `Fork`, and the
//! `ExpectEditRejected` / `ExpectDeleteRejected` / `ExpectForkRejected`
//! rejected-attempt steps.
//!
//! Each function is one `grow()` match arm's body, moved here (extended
//! with per-op response capture, plan 0134 I1 — each op function records
//! its op's response and returns its op auto-label); the locals the arm
//! used (`tree`, `ctx`, `conv_id`, `active_path`, `op_counts`) are passed
//! as parameters named exactly as those locals.

use std::collections::HashMap;

use serde_json::json;

use super::super::tree_spec::{BranchCtx, CreatedTree};
use super::super::tree_state::Tree;
use super::super::Forest;
use super::{
    assert_dense_keyset, dense_bvcv_payload, require_on_active_path, require_visible, run_anchor, sync_bvcv_to_labels,
};

impl Forest {
    /// `TreeStep::Edit` arm body (moved from `grow()`, extended with
    /// per-op response capture, plan 0134 I1): records the edit op's
    /// response and returns its op auto-label.
    #[allow(clippy::too_many_arguments)] // signature mirrors grow()'s arm locals verbatim (module doc)
    pub(super) async fn grow_edit(
        &mut self,
        target_label: &String,
        new_content: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        // Spec-level edit: gated like every other edit op — the
        // backend's up-walk rejects off-path targets, and the gate
        // keeps the spec honest pre-HTTP. Rejected attempts are
        // modeled as Expect*Rejected steps, which gate on
        // visibility and assert the backend's 400.
        require_on_active_path("edit", target_label, &active_path);

        // Op auto-label (plan 0134 I1): the k-th edit on this target
        // (0-based) — the op's response is recorded under it (see
        // Forest::op_response).
        let k = op_counts.entry(format!("{target_label}|edit")).or_insert(0);
        let op_label = format!("{target_label}_edit_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        // The complete tracked dense map, translated to UUIDs.
        let edit_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "content": new_content,
            "branch_viewed_child_variant": edit_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize edit body");

        // Raw client: a non-2xx here is a spec bug (the gate already
        // proved the target on-path) — surface status + body verbatim,
        // no obfuscation.
        let res = self
            .client
            .put(format!("{}/conversations/{}/messages/{}", self.base_url, conv_id, target_id))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("PUT /conversations/{id}/messages/{msg_id} failed");
        let status = res.status();
        if !status.is_success() {
            let error_body = res.text().await.expect("failed to read error response body");
            panic!("edit of '{target_label}' failed with status {status}: {error_body}");
        }

        let resp_text = res.text().await.expect("failed to read response body");
        let resp: serde_json::Value = serde_json::from_str(&resp_text).expect("response body is valid JSON");
        // Per-op response capture (plan 0134 I1).
        self.record_op_response(op_label.clone(), status, resp.clone());

        // The backend's edit contract always returns the dense
        // stored bvcv — an absent field is a contract violation,
        // not an empty map. Panic with the raw body, no silent
        // skip (a divergent response would silently desync the
        // tracked navigation state).
        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "edit of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {resp_text}"
            );
        }

        // Sync the backend's dense stored bvcv into the tracked
        // state — a wholesale replacement: the response IS the
        // complete post-op map (no merge-insert, no auto-heal).
        // Edit changes no structure, so the mirror is already the
        // post-op one — the key-set assert needs no structural
        // step.
        let resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in edit response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
        assert_dense_keyset("edit", target_label, &self.branch_viewed_child_variant, tree);
        op_label
    }

    /// `TreeStep::Delete` arm body (moved from `grow()`, extended with
    /// per-op response capture, plan 0134 I1): records the delete op's
    /// response and returns its op auto-label.
    #[allow(clippy::too_many_arguments)] // signature mirrors grow()'s arm locals verbatim (module doc)
    pub(super) async fn grow_delete(
        &mut self,
        target_label: &String,
        sibling_set: &bool,
        message_route: &bool,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        // Visibility gate (not on-path): the backend does no path
        // check on the delete target — a frontend user can delete
        // any visible message, including a sibling of a viewed
        // node that is not the viewed child itself (the
        // not-viewed-sibling case in
        // test_sibling_set_target_not_viewed).
        require_visible("delete", target_label, &active_path, tree);

        // Op auto-label (plan 0134 I1): the k-th delete on this target
        // (0-based) — the op's response is recorded under it (see
        // Forest::op_response).
        let k = op_counts.entry(format!("{target_label}|delete")).or_insert(0);
        let op_label = format!("{target_label}_delete_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        // Route selection (plan 0050): a run member (a non-U node)
        // is deleted via the runs route (DELETE /runs/{run_id}),
        // which deletes the whole run; a U node via the messages
        // route (DELETE /messages/{id}). `message_route`
        // (DeleteMode::Message, plan 0136 I3) forces the single-node
        // messages route for a non-U target. The run_id is "r_" +
        // the run head's id (namespacing invariant). No DB read:
        // the head id is a registered label.
        let (delete_url, run_member) = if tree.is_user(target_label) || *message_route {
            (format!("{}/conversations/{}/messages/{}", self.base_url, conv_id, target_id), false)
        } else {
            let (_, head_label) = run_anchor(tree, target_label);
            let head_id = ctx.require_id(&head_label);
            (format!("{}/conversations/{}/runs/r_{head_id}", self.base_url, conv_id), true)
        };
        // The complete tracked dense map: the backend's repoint
        // rule reads the target's own entry (the child of T the
        // client was viewing), and under dense every node with
        // children is already a key — no include flag, no
        // fallback.
        let delete_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "branch_viewed_child_variant": delete_bvcv,
            "delete_sibling_set": *sibling_set,
        });
        let body_str = serde_json::to_string(&body).expect("serialize delete body");

        let res = self
            .client
            .delete(&delete_url)
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("delete (runs/messages route) failed");
        let status = res.status();
        if !status.is_success() {
            let error_body = res.text().await.expect("failed to read error response body");
            panic!(
                "delete{} of '{target_label}' failed with status {status}: {error_body}",
                if *sibling_set { " (sibling set)" } else { "" }
            );
        }

        let resp_text = res.text().await.expect("failed to read response body");
        let resp: serde_json::Value = serde_json::from_str(&resp_text).expect("response body is valid JSON");
        // Per-op response capture (plan 0134 I1).
        self.record_op_response(op_label.clone(), status, resp.clone());

        // The backend's delete contract always returns the dense
        // stored bvcv — an absent field is a contract violation,
        // not an empty map. Panic with the raw body, no silent
        // skip (a divergent response would silently desync the
        // tracked navigation state).
        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "delete{} of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {resp_text}",
                if *sibling_set { " (sibling set)" } else { "" }
            );
        }

        // Restructure the CreatedTree mirror to match the backend's
        // subtree delete (plan 0038). Deleted labels stay
        // registered in BranchCtx (assert_absent can resolve them).
        // Must run BEFORE the sync: the key-set assert below
        // compares the response against this post-op mirror.
        tree.restructure_after_delete(target_label, *sibling_set, run_member);

        // Sync the backend's dense stored bvcv into the tracked
        // state — a wholesale replacement: the response IS the
        // complete post-op map (no merge-insert, no auto-heal).
        let resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in delete response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
        assert_dense_keyset("delete", target_label, &self.branch_viewed_child_variant, tree);
        op_label
    }

    /// `TreeStep::Fork` arm body (moved from `grow()`, extended with
    /// per-op response capture, plan 0134 I1): records the fork op's
    /// response and returns its op auto-label.
    #[allow(clippy::too_many_arguments)] // signature mirrors grow()'s arm locals verbatim (module doc)
    pub(super) async fn grow_fork(
        &mut self,
        target_label: &String,
        name: &str,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_on_active_path("fork", target_label, &active_path);

        // Op auto-label (plan 0134 I1): the k-th fork on this target
        // (0-based) — the op's response is recorded under it (see
        // Forest::op_response).
        let k = op_counts.entry(format!("{target_label}|fork")).or_insert(0);
        let op_label = format!("{target_label}_fork_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        // The complete tracked dense map: the fork handler walks
        // root→down following it to select the clone path.
        let fork_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "forking_point_id": target_id,
            "branch_viewed_child_variant": fork_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize fork body");

        let res = self
            .client
            .post(format!("{}/conversations/{}/fork", self.base_url, conv_id))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST /conversations/{id}/fork failed");
        let status = res.status();
        if !status.is_success() {
            let error_body = res.text().await.expect("failed to read error response body");
            panic!("fork at '{target_label}' failed with status {status}: {error_body}");
        }

        let resp: serde_json::Value = serde_json::from_str(&res.text().await.expect("failed to read response body"))
            .expect("response body is valid JSON");
        // Per-op response capture (plan 0134 I1).
        self.record_op_response(op_label.clone(), status, resp.clone());

        let new_conv_id = resp["id"].as_str().expect("fork response missing 'id'").to_string();
        let clone_path: Vec<(String, i64)> = resp["selected_path_variants"]
            .as_array()
            .expect("selected_path_variants is array")
            .iter()
            .map(|pair| {
                (pair[0].as_str().expect("id is string").to_string(), pair[1].as_i64().expect("variant is integer"))
            })
            .collect();

        // Positional label registration: the clone is the linear
        // root→forking-point path, so the spec's active path up to
        // and including the forking point maps 1:1 onto the
        // response's selected_path_variants ids (fresh UUIDs).
        let target_idx =
            active_path.iter().position(|label| label == target_label).expect("fork target is on the active path");
        let forked_path: Vec<String> = active_path[..=target_idx].to_vec();
        assert_eq!(
            forked_path.len(),
            clone_path.len(),
            "fork clone path has {} nodes but the spec path to \
                         '{target_label}' has {} ({:?})",
            clone_path.len(),
            forked_path.len(),
            forked_path
        );

        // Dense contract assertion on the fork response: the
        // clone's bvcv keys are EXACTLY the branching-point clones
        // with ≥1 child (plan 0050 U nodes, extended by plan 0102/DD3
        // to user-run-member Ns). In a linear clone every branching
        // point except the last has ≥1 child, and the source label at
        // position i maps onto the clone node id at position i — so a
        // clone node is a bvcv key iff its source label is a branching
        // point (a U node, or a synthetic user-run-member N) and it is
        // not the last clone node. No all-1s fallback: the run-internal
        // non-branching nodes (staleness/branch-flow notices, assistant
        // nodes) are never keys.
        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "fork at '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {}",
                serde_json::to_string(&resp).expect("serialize fork response")
            );
        }
        let fork_resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in fork response");
        let mut expected_clone_bvcv: HashMap<String, i64> = HashMap::new();
        for (i, (clone_id, _variant)) in clone_path.iter().enumerate() {
            if i < clone_path.len() - 1 && tree.is_branching_point(&forked_path[i]) {
                expected_clone_bvcv.insert(clone_id.clone(), 1);
            }
        }
        if fork_resp_bvcv != expected_clone_bvcv {
            panic!(
                "fork at '{target_label}': response bvcv is not the dense \
                             U-keys-only map over the clone path — expected {:?}, got {:?}",
                expected_clone_bvcv, fork_resp_bvcv
            );
        }

        let mut fork_ctx = BranchCtx::new(new_conv_id.clone());
        for (label, (id, _variant)) in forked_path.iter().zip(clone_path.iter()) {
            fork_ctx.register(label, id);
        }
        let clone_tree = Tree::from_api(&self.client, &self.base_url, &new_conv_id, fork_ctx.clone()).await;
        self.trees.insert(new_conv_id.clone(), clone_tree);
        self.branches.insert(new_conv_id.clone(), fork_ctx);
        self.name_to_id.insert(name.to_string(), new_conv_id.clone());
        self.push_cleanup(new_conv_id.clone());

        // Grow continues against the first conversation; the
        // forked conversation is an assertion target. Its bvcv is
        // the dense all-1s map of the fresh linear clone; the
        // first conversation's tracked map is untouched.
        op_label
    }

    /// `TreeStep::ExpectEditRejected` arm body (moved from `grow()`,
    /// extended with per-op response capture, plan 0134 I1): records the
    /// attempt's response under its op auto-label and returns it. The 400
    /// assertion is a trailing `TreeStep::ExpectStatus` the builder pushes;
    /// this arm checks only the error substring.
    #[allow(clippy::too_many_arguments)] // signature mirrors grow()'s arm locals verbatim (module doc)
    pub(super) async fn expect_edit_rejected(
        &mut self,
        target_label: &String,
        new_content: &String,
        expected_error: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_visible("expect_edit_rejected", target_label, &active_path, tree);

        // Op auto-label (plan 0134 I1): the k-th rejected edit attempt on
        // this target (0-based per kind) — the attempt's response is
        // recorded under it (see Forest::op_response).
        let k = op_counts.entry(format!("{target_label}|edit_rejected")).or_insert(0);
        let op_label = format!("{target_label}_edit_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        // Identical payload to the positive edit arm: the complete
        // tracked dense map, translated to UUIDs.
        let edit_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "content": new_content,
            "branch_viewed_child_variant": edit_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize expect-edit-rejected body");

        let res = self
            .client
            .put(format!("{}/conversations/{}/messages/{}", self.base_url, conv_id, target_id))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("PUT /conversations/{id}/messages/{msg_id} failed");
        let status = res.status();
        let resp_body = res.text().await.expect("failed to read response body");
        // The rejection body is JSON (the backend's error shape) — parse it
        // so the response can be recorded for `expect_status` /
        // `op_response` consumers.
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_edit_rejected('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        // Per-op response capture (plan 0134 I1).
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_edit_rejected('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        // Rejected: nothing changed. No sync, no restructure, no
        // refetch, no registration — grow continues.
        op_label
    }

    /// `TreeStep::ExpectDeleteRejected` arm body (moved from `grow()`,
    /// extended with per-op response capture, plan 0134 I1): records the
    /// attempt's response under its op auto-label and returns it. The 400
    /// assertion is a trailing `TreeStep::ExpectStatus` the builder pushes;
    /// this arm checks only the error substring.
    #[allow(clippy::too_many_arguments)] // signature mirrors grow()'s arm locals verbatim (module doc)
    pub(super) async fn expect_delete_rejected(
        &mut self,
        target_label: &String,
        sibling_set: &bool,
        message_route: &bool,
        expected_error: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_visible("expect_delete_rejected", target_label, &active_path, tree);

        // Op auto-label (plan 0134 I1): the k-th rejected delete attempt on
        // this target (0-based per kind) — the attempt's response is
        // recorded under it (see Forest::op_response).
        let k = op_counts.entry(format!("{target_label}|delete_rejected")).or_insert(0);
        let op_label = format!("{target_label}_delete_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        // Route selection (plan 0050) — identical to the positive
        // delete arm: a run member (non-U) goes to the runs route
        // (DELETE /runs/{run_id}, run_id = "r_" + head id); a U
        // node to the messages route (DELETE /messages/{id});
        // `message_route` (DeleteMode::Message, plan 0136 I3)
        // forces the single-node messages route for a non-U
        // target — the rejected arm must build the SAME url/body
        // the positive arm would.
        let delete_url = if tree.is_user(target_label) || *message_route {
            format!("{}/conversations/{}/messages/{}", self.base_url, conv_id, target_id)
        } else {
            let (_, head_label) = run_anchor(tree, target_label);
            let head_id = ctx.require_id(&head_label);
            format!("{}/conversations/{}/runs/r_{head_id}", self.base_url, conv_id)
        };
        // Identical payload to the positive delete arm: the
        // complete tracked dense map (including the target's own
        // entry), plus the unconditional delete_sibling_set field.
        let delete_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "branch_viewed_child_variant": delete_bvcv,
            "delete_sibling_set": *sibling_set,
        });
        let body_str = serde_json::to_string(&body).expect("serialize expect-delete-rejected body");

        let res = self
            .client
            .delete(&delete_url)
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("delete (runs/messages route) failed");
        let status = res.status();
        let resp_body = res.text().await.expect("failed to read response body");
        // The rejection body is JSON (the backend's error shape) — parse it
        // so the response can be recorded for `expect_status` /
        // `op_response` consumers.
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_delete_rejected{}('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}",
                if *sibling_set { " (sibling set)" } else { "" }
            )
        });
        // Per-op response capture (plan 0134 I1).
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_delete_rejected{}('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}",
                if *sibling_set { " (sibling set)" } else { "" }
            );
        }
        // Rejected: nothing changed. No sync, no restructure, no
        // refetch, no registration — grow continues.
        op_label
    }

    /// `TreeStep::ExpectForkRejected` arm body (moved from `grow()`,
    /// extended with per-op response capture, plan 0134 I1): records the
    /// attempt's response under its op auto-label and returns it. The 400
    /// assertion is a trailing `TreeStep::ExpectStatus` the builder pushes;
    /// this arm checks only the error substring.
    #[allow(clippy::too_many_arguments)] // signature mirrors grow()'s arm locals verbatim (module doc)
    pub(super) async fn expect_fork_rejected(
        &mut self,
        target_label: &String,
        expected_error: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_visible("expect_fork_rejected", target_label, &active_path, tree);

        // Op auto-label (plan 0134 I1): the k-th rejected fork attempt on
        // this target (0-based per kind) — the attempt's response is
        // recorded under it (see Forest::op_response).
        let k = op_counts.entry(format!("{target_label}|fork_rejected")).or_insert(0);
        let op_label = format!("{target_label}_fork_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        // Identical payload to the positive fork arm: the complete
        // tracked dense map, translated to UUIDs.
        let fork_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "forking_point_id": target_id,
            "branch_viewed_child_variant": fork_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize expect-fork-rejected body");

        let res = self
            .client
            .post(format!("{}/conversations/{}/fork", self.base_url, conv_id))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST /conversations/{id}/fork failed");
        let status = res.status();
        let resp_body = res.text().await.expect("failed to read response body");
        // The rejection body is JSON (the backend's error shape) — parse it
        // so the response can be recorded for `expect_status` /
        // `op_response` consumers.
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_fork_rejected('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        // Per-op response capture (plan 0134 I1).
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_fork_rejected('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        // Rejected: no conversation was created. No sync, no
        // restructure, no refetch, no registration — grow
        // continues.
        op_label
    }
}
