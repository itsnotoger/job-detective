//! Grow steps for the RUN family: `Branch`, `Chat`, `Continue`
//! (happy and rejection arms), `Navigate`, and the
//! `ExpectChatRejected` / `ExpectBranchRejected` / `ExpectBranchRejectedRun`
//! rejected-attempt steps.
//!
//! Each function is one `grow()` match arm's body, moved here (extended
//! with per-op response capture — each op function records its op's
//! response and returns its op auto-label); the locals the arm used
//! (`tree`, `ctx`, `conv_id`, `chat_counts`, `branch_counts`,
//! `op_counts`, `nav_op_idx`, `active_path`) are passed as parameters named
//! exactly as those locals.
//!
//! The expect_*_rejected arms check only the error substring — the
//! 400 status is a trailing TreeStep::ExpectStatus the builder pushes.

use std::collections::HashMap;

use serde_json::json;

use super::super::tree_spec::{BranchCtx, ChatCtx, ContinueAnswer, ConvTarget, CreatedTree, TreeNode, TreeSpec};
use super::super::Forest;
use super::{
    assert_dense_keyset, chain_labels, dense_bvcv_payload, is_on_active_path, require_on_active_path, require_visible,
    run_anchor, run_labels, sync_bvcv_to_labels,
};

impl Forest {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn grow_branch(
        &mut self,
        target_label: &String,
        nodes: &[TreeNode],
        tools: &[String],
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        branch_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_on_active_path("branch", target_label, &active_path);

        let branch_n = *branch_counts.entry(target_label.clone()).or_insert(0);
        branch_counts.insert(target_label.clone(), branch_n + 1);
        let op_label = format!("{}_branch_{branch_n}", target_label);

        // Resolve the source run: any member walks up to the run's U node
        // (the branch point) and its head (the member directly below the U).
        // The run_id is "r_" + the head's id (the namespacing invariant,
        // pinned in the DB). No DB read: the head id is a registered label,
        // so the run_id is minted from the label here.
        let (_u_label, head_label) = run_anchor(tree, target_label);
        let head_id = ctx.require_id(&head_label);
        let source_run_id = format!("r_{head_id}");

        for (i, node) in nodes.iter().enumerate() {
            if !matches!(node, TreeNode::Assy { .. }) {
                panic!("branch node {} must be assy", i);
            }

            let branch_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);

            let branch_body = json!({
                "run_id": source_run_id,
                "tools": tools.to_vec(),
                "branch_viewed_child_variant": branch_bvcv,
            });

            let (status, final_line, raw_text) = super::http::post_run_value(
                &self.client,
                &format!("{}/conversations/{}/branch", self.base_url, conv_id),
                &branch_body,
            )
            .await;
            if !status.is_success() {
                panic!(
                    "POST {}/conversations/{}/branch failed with status {status}: body={raw_text}",
                    self.base_url, conv_id
                );
            }
            let branch_resp: serde_json::Value = final_line
                .unwrap_or_else(|| panic!("no final (type-less) line in the NDJSON run response: {raw_text}"));
            self.record_op_response(op_label.clone(), status, branch_resp.clone());

            let new_messages =
                branch_resp["new_messages"].as_array().expect("branch response missing the new_messages array");
            // The role IS the node kind: it discriminates the branch-flow
            // staleness notice (DD5) from the tool nodes. Collected before
            // run_labels so the notice node gets its `_notice` label; reused
            // below for mark_synthetic.
            let roles: Vec<String> = new_messages
                .iter()
                .map(|nm| nm["role"].as_str().expect("new_messages[].role is string").to_string())
                .collect();

            let assy_label = match node {
                TreeNode::Assy { label: Some(ref name), .. } => name.clone(),
                _ => op_label.clone(),
            };

            let run_node_labels = run_labels(&roles, &assy_label, target_label, branch_n);

            let last_id = new_messages[new_messages.len() - 1]["id"]
                .as_str()
                .expect("new_messages.last().id is string")
                .to_string();
            assert_eq!(
                last_id,
                branch_resp["assistant_message_id"].as_str().expect("assistant_message_id"),
                "branch run's last node must be the final assistant reply"
            );

            for (label, nm) in run_node_labels.iter().zip(new_messages.iter()) {
                ctx.register(label, nm["id"].as_str().expect("new_messages[].id is string"));
            }

            // Record the new run in the structure tree: the run's first node
            // hangs off the BRANCH POINT — the U node for a chat-kind
            // conversation, the user-run-member kind notice N for an insight
            // conversation (the branch point moved from U to N). The branch
            // point is the first node's literal parent in the response
            // (`new_messages[0].parent_message_id`); each subsequent node
            // hangs off the previous (a linear run tail). Must run BEFORE the
            // sync: the key-set assert below compares the response against
            // this post-op mirror.
            let branch_point_label = ctx
                .id_to_label
                .get(
                    new_messages[0]["parent_message_id"].as_str().expect("new_messages[0].parent_message_id is string"),
                )
                .cloned()
                .unwrap_or_else(|| {
                    panic!(
                        "branch of '{target_label}': the new run's first node's parent \
                         (the branch point) is an unregistered UUID — testkit bug"
                    )
                });
            tree.add(&run_node_labels[0], &branch_point_label);
            for j in 1..run_node_labels.len() {
                tree.add(&run_node_labels[j], &run_node_labels[j - 1]);
            }
            // Mark a branch-flow notice (stale branch — role `synthetic`): a
            // run MEMBER of the new assistant run (carries the new run id),
            // NOT a user-run-member, so it is never a branching point.
            // `run_anchor` skips it to resolve the real head.
            for (i, role) in roles.iter().enumerate() {
                if role == "synthetic" {
                    tree.mark_synthetic(&run_node_labels[i]);
                }
            }
            // Record run membership: a branch run's members are ALL its new
            // nodes (head + tail) — the branch-flow notice, once modeled, IS a
            // run member (carries the new run id, unlike the root/chat
            // run-boundary notices), so it is included. `run_id = r_{head_id}`
            // (head = the run's first node; the same id the testkit mints for
            // the delete URL, modify.rs). Must run BEFORE the sync: the
            // key-set assert below compares the response against this post-op
            // mirror.
            let run_id = format!("r_{}", ctx.require_id(&run_node_labels[0]));
            tree.record_run_members(&run_node_labels, &run_id);

            if !branch_resp["branch_viewed_child_variant"].is_object() {
                panic!(
                    "branch of '{target_label}': response is missing the \
                                 branch_viewed_child_variant field — raw body: {}",
                    serde_json::to_string(&branch_resp).expect("serialize branch response")
                );
            }
            let resp_bvcv: HashMap<String, i64> =
                serde_json::from_value(branch_resp["branch_viewed_child_variant"].clone())
                    .expect("bvcv in branch response");
            self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
            assert_dense_keyset("branch", target_label, &self.branch_viewed_child_variant, tree);
        }
        op_label
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn grow_chat(
        &mut self,
        target_label: &String,
        chat_ctx: &ChatCtx,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        chat_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_on_active_path("chat", target_label, &active_path);

        let parent_id = ctx.require_id(target_label);

        let chat_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);

        let body = json!({
            "conversation_id": conv_id.clone(),
            "message": chat_ctx.message,
            "model_id": "mock-chat-v1",
            "parent_id": parent_id,
            "tools": chat_ctx.tools.clone(),
            "branch_viewed_child_variant": chat_bvcv,
        });
        let (status, final_line, raw_text) =
            super::http::post_run_value(&self.client, &format!("{}/", self.base_url), &body).await;
        if !status.is_success() {
            panic!("POST {} failed with status {status}: body={raw_text}", self.base_url);
        }
        let resp: serde_json::Value =
            final_line.unwrap_or_else(|| panic!("no final (type-less) line in the NDJSON run response: {raw_text}"));

        let new_messages = resp["new_messages"].as_array().expect("chat response missing the new_messages array");
        // The role IS the node kind: it discriminates the synthetic
        // staleness notice from the tool nodes.
        let roles: Vec<String> = new_messages
            .iter()
            .map(|nm| nm["role"].as_str().expect("new_messages[].role is string").to_string())
            .collect();

        let n = *chat_counts.entry(target_label.clone()).or_insert(0);
        chat_counts.insert(target_label.clone(), n + 1);
        let op_label = format!("{}_chat_{n}", target_label);
        self.record_op_response(op_label.clone(), status, resp.clone());
        let user_label = match &chat_ctx.user_label {
            Some(label) => label.clone(),
            None => format!("{}_chat_{}_user", target_label, n),
        };
        let assy_label = match &chat_ctx.assy_label {
            Some(label) => label.clone(),
            None => format!("{}_chat_{}_assy", target_label, n),
        };

        let labels = chain_labels(&roles, &user_label, &assy_label, target_label);

        let first_id = new_messages[0]["id"].as_str().expect("new_messages[0].id is string").to_string();
        let last_id =
            new_messages[new_messages.len() - 1]["id"].as_str().expect("new_messages.last().id is string").to_string();
        assert_eq!(
            first_id,
            resp["user_message_id"].as_str().expect("user_message_id"),
            "chat chain's first node must be the user message"
        );
        assert_eq!(
            last_id,
            resp["assistant_message_id"].as_str().expect("assistant_message_id"),
            "chat chain's last node must be the final assistant reply"
        );

        for (label, nm) in labels.iter().zip(new_messages.iter()) {
            ctx.register(label, nm["id"].as_str().expect("new_messages[].id is string"));
        }

        for i in 0..labels.len() {
            let parent = if i == 0 { target_label } else { &labels[i - 1] };
            tree.add(&labels[i], parent);
        }
        // The chain's first node is the turn user (U) node — the ONLY
        // node that carries a dense bvcv entry. Marking it narrows the
        // U-key oracles (nodes_with_children / derive_active_path) to the
        // turn anchor; the run-internal (non-U) nodes are never bvcv keys
        // even though they have a forced linear child.
        tree.mark_user(&labels[0]);
        // Mark synthetic run-boundary notices (the staleness notice — role
        // `synthetic`, `run_id NULL`, a run-boundary node the run head
        // hangs off). `run_anchor` skips these to resolve the real head
        // (the first non-synthetic node below the U).
        for (i, role) in roles.iter().enumerate() {
            if role == "synthetic" {
                tree.mark_synthetic(&labels[i]);
            }
        }
        // Record run membership: the run's members are the chain's
        // non-synthetic, non-user nodes (head + internals); the chat-flow
        // staleness notice (role `synthetic`, run_id NULL) is NOT a member
        // and is excluded, so it survives a run delete by construction.
        // `run_id = r_{head_id}` — the same id the testkit mints for the
        // delete URL (modify.rs). Must run BEFORE the sync: the key-set
        // assert below compares the response against this post-op mirror.
        let members: Vec<String> =
            labels.iter().filter(|l| !tree.is_synthetic(l) && !tree.is_user(l)).cloned().collect();
        let head = members.first().expect("chat run must have a head (the first run member)");
        let run_id = format!("r_{}", ctx.require_id(head));
        tree.record_run_members(&members, &run_id);

        if !resp["branch_viewed_child_variant"].is_object() {
            panic!(
                "chat of '{target_label}': response is missing the \
                             branch_viewed_child_variant field — raw body: {}",
                serde_json::to_string(&resp).expect("serialize chat response")
            );
        }
        let resp_bvcv: HashMap<String, i64> =
            serde_json::from_value(resp["branch_viewed_child_variant"].clone()).expect("bvcv in chat response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
        assert_dense_keyset("chat", target_label, &self.branch_viewed_child_variant, tree);
        op_label
    }

    pub(super) async fn navigate(
        &mut self,
        spec: &TreeSpec,
        active_path: Vec<String>,
        tree: &mut CreatedTree,
        mut nav_op_idx: usize,
    ) -> usize {
        if nav_op_idx < spec.navigation_ops.len() {
            let op = &spec.navigation_ops[nav_op_idx];

            if !is_on_active_path(&op.sibling_label, &active_path) {
                panic!(
                    "switch_sibling: source '{}' is not on the active path\n\
                                 \x20 (you can only switch among siblings of a node you are currently viewing)",
                    op.sibling_label,
                );
            }

            let target_parent = tree
                .parent_of(&op.sibling_label)
                .expect("switch_sibling target must have a parent in the created tree")
                .clone();
            let siblings = tree
                .children_of(&target_parent)
                .expect("switch_sibling target's parent must have children in the created tree");
            if !siblings.iter().any(|(_, v)| *v == op.variant) {
                let available: Vec<i64> = siblings.iter().map(|(_, v)| *v).collect();
                panic!(
                                "switch_sibling: variant {} for '{}' does not match child's variant (parent '{}' has variants {:?})",
                                op.variant, op.sibling_label, target_parent, available
                            );
            }

            match self.branch_viewed_child_variant.get_mut(&target_parent) {
                Some(entry) => *entry = op.variant,
                None => panic!(
                    "switch_sibling: parent '{}' has no entry in the tracked \
                                 dense map {:?} — every node with children must \
                                 already be a key, and navigation never creates \
                                 entries (testkit desync)",
                    target_parent, self.branch_viewed_child_variant
                ),
            }

            nav_op_idx += 1;
        }

        nav_op_idx
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn expect_chat_rejected(
        &mut self,
        target_label: &String,
        message: &String,
        tools: &[String],
        expected_error: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_visible("expect_chat_rejected", target_label, &active_path, tree);

        let k = op_counts.entry(format!("{target_label}|chat_rejected")).or_insert(0);
        let op_label = format!("{target_label}_chat_rejected_{k}");
        *k += 1;

        let parent_id = ctx.require_id(target_label);
        let chat_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "conversation_id": conv_id.clone(),
            "message": message,
            "model_id": "mock-chat-v1",
            "parent_id": parent_id,
            "tools": tools.to_vec(),
            "branch_viewed_child_variant": chat_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize expect-chat-rejected body");

        let res = self
            .client
            .post(format!("{}/", self.base_url))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST / failed");
        let status = res.status();
        let resp_body = res.text().await.expect("failed to read response body");
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_chat_rejected('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_chat_rejected('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        op_label
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn expect_branch_rejected(
        &mut self,
        target_label: &String,
        expected_error: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_visible("expect_branch_rejected", target_label, &active_path, tree);

        let k = op_counts.entry(format!("{target_label}|branch_rejected")).or_insert(0);
        let op_label = format!("{target_label}_branch_rejected_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        let branch_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "run_id": target_id,
            "tools": [],
            "branch_viewed_child_variant": branch_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize expect-branch-rejected body");

        let res = self
            .client
            .post(format!("{}/conversations/{}/branch", self.base_url, conv_id))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST /conversations/{id}/branch failed");
        let status = res.status();
        let resp_body = res.text().await.expect("failed to read response body");
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_branch_rejected('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_branch_rejected('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        op_label
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn expect_branch_rejected_run(
        &mut self,
        target_label: &String,
        expected_error: &String,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        require_visible("expect_branch_rejected_run", target_label, &active_path, tree);

        let k = op_counts.entry(format!("{target_label}|branch_rejected_run")).or_insert(0);
        let op_label = format!("{target_label}_branch_rejected_run_{k}");
        *k += 1;

        let target_id = ctx.require_id(target_label);
        let branch_bvcv = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let body = json!({
            "run_id": format!("r_{target_id}"),
            "tools": [],
            "branch_viewed_child_variant": branch_bvcv,
        });
        let body_str = serde_json::to_string(&body).expect("serialize expect-branch-rejected-run body");

        let res = self
            .client
            .post(format!("{}/conversations/{}/branch", self.base_url, conv_id))
            .header("content-type", "application/json")
            .body(body_str)
            .send()
            .await
            .expect("POST /conversations/{id}/branch failed");
        let status = res.status();
        let resp_body = res.text().await.expect("failed to read response body");
        let body: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
            panic!(
                "expect_branch_rejected_run('{target_label}'): rejection body is not \
                             valid JSON ({e}) — raw body: {resp_body}"
            )
        });
        self.record_op_response(op_label.clone(), status, body);
        if !resp_body.contains(expected_error) {
            panic!(
                "expect_branch_rejected_run('{target_label}'): rejection body does not \
                             contain expected error '{expected_error}' — raw body: {resp_body}"
            );
        }
        op_label
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn grow_continue(
        &mut self,
        run_id: Option<&str>,
        tools: &[String],
        answers: &[ContinueAnswer],
        conv: Option<&ConvTarget>,
        expected_error: Option<&str>,
        active_path: Vec<String>,
        conv_id: String,
        ctx: &mut BranchCtx,
        tree: &mut CreatedTree,
        op_counts: &mut HashMap<String, usize>,
    ) -> String {
        let k = op_counts.entry("continue".to_string()).or_insert(0);
        let op_label = format!("continue_{k}");
        *k += 1;

        let url_conv_id = match conv {
            None => conv_id.clone(),
            Some(ConvTarget::RawId(id)) => id.clone(),
            Some(ConvTarget::Tree(name)) => self.name_to_id.get(name).cloned().unwrap_or_else(|| {
                panic!("continue: tree '{name}' is not grown — grow it before naming it in a /continue URL")
            }),
        };
        if expected_error.is_none() && url_conv_id != conv_id {
            panic!(
                "continue: the URL names conversation {url_conv_id} but this tree is {conv_id} — \
                 a happy continue must target this tree's own conversation; cross-conversation \
                 targeting is the rejection arm's surface (expect_continue_rejected)"
            );
        }
        let run_id: Option<String> = match run_id {
            Some(rid) if rid.starts_with('$') => Some(format!("r_{}", ctx.require_id(rid))),
            Some(rid) => Some(rid.to_string()),
            None => None,
        };
        // Happy-arm gate: form A with a `run_id` that resolves to a head
        // registered in THIS tree — the run must be the viewed run: the
        // backend's TargetViewed check is on the run's derived leaf, which
        // is on the active path iff the run's head is (the run's spine is
        // linear and the active path is a contiguous root→leaf chain). A
        // frontend user only continues a run they are viewing. An
        // unresolvable `run_id` (a malformed / cross-conv raw literal) and
        // form B (the viewed head is implicit) are ungateable here — the
        // backend's own validation decides (404 / 400).
        if expected_error.is_none() {
            if let Some(rid) = run_id.as_deref() {
                if let Some(head_id) = rid.strip_prefix("r_") {
                    if let Some(head_label) = ctx.id_to_label.get(head_id).cloned() {
                        require_on_active_path("continue", &head_label, &active_path);
                    }
                }
            }
        }

        let bvcv_payload = dense_bvcv_payload(&self.branch_viewed_child_variant, &ctx.label_to_id);
        let mut body = json!({
            "tools": tools.to_vec(),
            "answers": answers.iter().map(|a| json!({ "tool_use_id": a.tool_use_id, "content": a.content })).collect::<Vec<_>>(),
            "branch_viewed_child_variant": bvcv_payload,
        });
        if let Some(rid) = run_id.as_deref() {
            body["run_id"] = json!(rid);
        }
        let url = format!("{}/conversations/{}/continue", self.base_url, url_conv_id);

        if let Some(expected_error) = expected_error {
            let body_str = serde_json::to_string(&body).expect("serialize continue body");
            let res = self
                .client
                .post(&url)
                .header("content-type", "application/json")
                .body(body_str)
                .send()
                .await
                .expect("POST /continue failed");
            let status = res.status();
            let resp_body = res.text().await.expect("failed to read response body");
            let parsed: serde_json::Value = serde_json::from_str(&resp_body).unwrap_or_else(|e| {
                panic!("continue('{op_label}'): rejection body is not valid JSON ({e}) — raw body: {resp_body}")
            });
            self.record_op_response(op_label.clone(), status, parsed);
            if !resp_body.contains(expected_error) {
                panic!(
                    "continue('{op_label}'): rejection body does not contain expected \
                     error '{expected_error}' — raw body: {resp_body}"
                );
            }
            return op_label;
        }

        let (status, final_line, raw_text) = super::http::post_run_value(&self.client, &url, &body).await;
        if !status.is_success() {
            panic!("POST {url} failed with status {status}: body={raw_text}");
        }
        let resp: serde_json::Value = final_line
            .unwrap_or_else(|| panic!("continue: no final (type-less) line in the NDJSON run response: {raw_text}"));
        self.record_op_response(op_label.clone(), status, resp.clone());

        let new_messages = resp["new_messages"].as_array().expect("continue response missing the new_messages array");
        if new_messages.is_empty() {
            panic!("continue: the response's new_messages is empty — a continue always creates at least one node");
        }
        let ids: Vec<String> = new_messages
            .iter()
            .map(|nm| nm["id"].as_str().expect("new_messages[].id is a string").to_string())
            .collect();
        let is_new: Vec<bool> = ids.iter().map(|id| !ctx.id_to_label.contains_key(id)).collect();
        let position_labels: Vec<String> = (0..ids.len())
            .map(|i| if is_new[i] { format!("${op_label}_{i}") } else { ctx.id_to_label[&ids[i]].clone() })
            .collect();
        for i in 0..ids.len() {
            if is_new[i] {
                ctx.register(&position_labels[i], &ids[i]);
            }
        }
        let first_parent_id =
            new_messages[0]["parent_message_id"].as_str().expect("new_messages[0].parent_message_id is a string");
        let first_parent_label = ctx.id_to_label.get(first_parent_id).cloned().unwrap_or_else(|| {
            panic!(
                "continue: the first new node's parent ({first_parent_id}) is not a \
                 registered node of this tree — testkit bug (a happy continue targets this conv)"
            )
        });
        if is_new[0] {
            tree.add(&position_labels[0], &first_parent_label);
        }
        for i in 1..position_labels.len() {
            if is_new[i] {
                tree.add(&position_labels[i], &position_labels[i - 1]);
            }
        }
        // Mark synthetic new nodes (a truncation notice in the [N, A]
        // resume shape, or a staleness notice) so run_anchor skips them.
        // Idempotent, so safe over all positions (a re-reported node is a
        // tool_result, never synthetic — the loop simply sees no synthetic
        // role for it).
        for i in 0..position_labels.len() {
            if new_messages[i]["role"].as_str() == Some("synthetic") {
                tree.mark_synthetic(&position_labels[i]);
            }
        }
        let resp_run_id = resp["run_id"].as_str().expect("continue response missing the run_id field").to_string();
        if let Some(rid) = run_id.as_deref() {
            if resp_run_id != rid {
                panic!(
                    "continue: the response's run_id ({resp_run_id}) differs from \
                     the requested run_id ({rid})"
                );
            }
        }
        let members: Vec<String> = position_labels
            .iter()
            .enumerate()
            .filter(|(i, _)| new_messages[*i]["run_id"].as_str() == Some(resp_run_id.as_str()))
            .map(|(_, l)| l.clone())
            .collect();
        if !members.is_empty() {
            tree.record_run_members(&members, &resp_run_id);
        }
        let (get_status, get_value) =
            super::http::get_parsed(&self.client, &format!("{}/conversations/{}", self.base_url, url_conv_id)).await;
        if !get_status.is_success() {
            panic!("continue: GET /conversations/{url_conv_id} failed with status {get_status}");
        }
        if !get_value["branch_viewed_child_variant"].is_object() {
            panic!("continue: GET response missing branch_viewed_child_variant — raw: {get_value}");
        }
        let resp_bvcv: HashMap<String, i64> = serde_json::from_value(get_value["branch_viewed_child_variant"].clone())
            .expect("branch_viewed_child_variant in the continue GET response");
        self.branch_viewed_child_variant = sync_bvcv_to_labels(&resp_bvcv, ctx);
        assert_dense_keyset("continue", &op_label, &self.branch_viewed_child_variant, tree);
        op_label
    }
}
