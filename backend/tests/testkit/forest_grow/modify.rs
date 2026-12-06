use std::collections::HashMap;

use serde_json::json;

use super::super::tree_spec::{BranchCtx, CreatedTree};
use super::super::tree_state::Tree;
use super::super::Forest;
use super::{
    assert_dense_keyset, dense_bvcv_payload, require_on_active_path, require_visible, run_anchor, sync_bvcv_to_labels,
};

impl Forest {
    #[allow(clippy::too_many_arguments)]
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
        require_on_active_path("edit", target_label, &active_path);

        let k = op_counts.entry(format!("{target_label}|edit")).or_insert(0);
        let op_label = format!("{target_label}_edit_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        let edit_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "content": new_content,
            "branch_viewed_child_variant": edit_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize edit body");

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
        self.record_op_response(op_label.clone(), status, resp.clone());

        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "edit of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {resp_text}"
            );
        }

        let resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in edit response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
        assert_dense_keyset("edit", target_label, &self.branch_viewed_child_variant, tree);
        op_label
    }

    #[allow(clippy::too_many_arguments)]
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
        require_visible("delete", target_label, &active_path, tree);

        let k = op_counts.entry(format!("{target_label}|delete")).or_insert(0);
        let op_label = format!("{target_label}_delete_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        let (delete_url, run_member) = if tree.is_user(target_label) || *message_route {
            (format!("{}/conversations/{}/messages/{}", self.base_url, conv_id, target_id), false)
        } else {
            let (_, head_label) = run_anchor(tree, target_label);
            let head_id = ctx.require_id(&head_label);
            (format!("{}/conversations/{}/runs/r_{head_id}", self.base_url, conv_id), true)
        };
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
        self.record_op_response(op_label.clone(), status, resp.clone());

        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "delete{} of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {resp_text}",
                if *sibling_set { " (sibling set)" } else { "" }
            );
        }

        tree.restructure_after_delete(target_label, *sibling_set, run_member);

        let resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in delete response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
        assert_dense_keyset("delete", target_label, &self.branch_viewed_child_variant, tree);
        op_label
    }

    #[allow(clippy::too_many_arguments)]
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

        let k = op_counts.entry(format!("{target_label}|fork")).or_insert(0);
        let op_label = format!("{target_label}_fork_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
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

        // Grow continues against the first conversation; the forked one
        // is registered for assertion by name only. The first
        // conversation's tracked map is untouched.
        op_label
    }

    #[allow(clippy::too_many_arguments)]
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

        let k = op_counts.entry(format!("{target_label}|edit_rejected")).or_insert(0);
        let op_label = format!("{target_label}_edit_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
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
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_edit_rejected('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_edit_rejected('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        op_label
    }

    #[allow(clippy::too_many_arguments)]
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

        let k = op_counts.entry(format!("{target_label}|delete_rejected")).or_insert(0);
        let op_label = format!("{target_label}_delete_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        let delete_url = if tree.is_user(target_label) || *message_route {
            format!("{}/conversations/{}/messages/{}", self.base_url, conv_id, target_id)
        } else {
            let (_, head_label) = run_anchor(tree, target_label);
            let head_id = ctx.require_id(&head_label);
            format!("{}/conversations/{}/runs/r_{head_id}", self.base_url, conv_id)
        };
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
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_delete_rejected{}('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}",
                if *sibling_set { " (sibling set)" } else { "" }
            )
        });
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_delete_rejected{}('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}",
                if *sibling_set { " (sibling set)" } else { "" }
            );
        }
        op_label
    }

    #[allow(clippy::too_many_arguments)]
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

        let k = op_counts.entry(format!("{target_label}|fork_rejected")).or_insert(0);
        let op_label = format!("{target_label}_fork_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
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
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_fork_rejected('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_fork_rejected('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        op_label
    }
}
