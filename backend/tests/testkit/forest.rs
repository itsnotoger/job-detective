use std::collections::HashMap;
use std::str::FromStr;

use reqwest::{Client, StatusCode};
use serde_json::Value;

use super::app::AppSeed;
use super::forest_grow::ForestGrow;
use super::tree_spec::BranchCtx;
use super::tree_state::{Message, Tree};

pub struct Forest {
    pub client: Client,
    pub base_url: String,
    pub trees: HashMap<String, Tree>,
    pub branches: HashMap<String, BranchCtx>,
    pub name_to_id: HashMap<String, String>,
    cleanup_ids: Vec<String>,
    /// Application IDs to clean up on drop.
    cleanup_app_ids: Vec<String>,
    pub first_conv_id: Option<String>,
    pub branch_viewed_child_variant: std::collections::HashMap<String, i64>,
    op_responses: HashMap<String, (StatusCode, Value)>,
}

impl Forest {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .expect("build the testkit shared reqwest client"),
            base_url: String::new(),
            trees: HashMap::new(),
            branches: HashMap::new(),
            name_to_id: HashMap::new(),
            cleanup_ids: Vec::new(),
            cleanup_app_ids: Vec::new(),
            first_conv_id: None,
            branch_viewed_child_variant: std::collections::HashMap::new(),
            op_responses: HashMap::new(),
        }
    }

    pub async fn fresh() -> Self {
        Self::new().check_backend().await.assert_clean().await
    }

    pub fn first_tree(&self) -> &Tree {
        let conv_id = self.first_conv_id();
        self.trees.get(&conv_id).unwrap_or_else(|| panic!("no tree found for first conversation {conv_id}"))
    }

    pub fn first_conv_id(&self) -> String {
        self.first_conv_id.clone().expect("no conversations grown")
    }

    pub(super) fn push_cleanup(&mut self, id: String) {
        self.cleanup_ids.push(id);
    }

    pub fn push_cleanup_app(&mut self, id: String) {
        self.cleanup_app_ids.push(id);
    }

    pub async fn seed_app(&mut self, seed: AppSeed) -> String {
        let id = super::app::seed_app(&self.client, &self.base_url, seed).await;
        self.push_cleanup_app(id.clone());
        id
    }

    pub async fn delete_app(&mut self, app_id: &str) -> &mut Self {
        super::app::delete_app(&self.client, &self.base_url, app_id).await;
        self
    }

    pub async fn linked_apps(&self, conv_label: &str) -> Vec<String> {
        let conv_id = self.name_to_id.get(conv_label).unwrap_or_else(|| {
            let known: Vec<&String> = self.name_to_id.keys().collect();
            panic!("no conversation registered under the label '{conv_label}' — known labels: {known:?}")
        });
        super::app::linked_app_ids(&self.client, &self.base_url, conv_id).await
    }

    pub async fn unseen_in_list(&self, conv_label: &str) -> Option<bool> {
        let conv_id = self.name_to_id.get(conv_label).unwrap_or_else(|| {
            let known: Vec<&String> = self.name_to_id.keys().collect();
            panic!("no conversation registered under the label '{conv_label}' — known labels: {known:?}")
        });
        let (_status, list) = super::http::get_parsed(&self.client, &format!("{}/conversations", self.base_url)).await;
        list.as_array()
            .expect("the conversation list is an array")
            .iter()
            .find(|item| item["id"].as_str() == Some(conv_id.as_str()))
            .map(|item| item["unseen"].as_bool().expect("the list item's unseen field is a bool"))
    }

    pub async fn validate(&mut self, conv_label: &str) -> (StatusCode, Value) {
        let conv_id = self.name_to_id.get(conv_label).unwrap_or_else(|| {
            let known: Vec<&String> = self.name_to_id.keys().collect();
            panic!("no conversation registered under the label '{conv_label}' — known labels: {known:?}")
        });
        let k = self.op_responses.keys().filter(|label| label.starts_with("validate_")).count();
        let (status, body) = super::http::validate(&self.client, &self.base_url, conv_id).await;
        self.record_op_response(format!("validate_{k}"), status, body.clone());
        (status, body)
    }

    pub async fn flush_bvcv(&mut self) -> (StatusCode, Value) {
        self.persist_view(&self.first_conv_id()).await
    }

    pub async fn switch_sibling(&mut self, label: &str) -> &mut Self {
        let conv_id = self.first_conv_id();
        let (parent_id, variant, parent_label, active_path, siblings) = {
            let tree = self.trees.get(&conv_id).unwrap_or_else(|| panic!("no tree for conversation {conv_id}"));
            let ctx =
                self.branches.get(&conv_id).unwrap_or_else(|| panic!("no branch context for conversation {conv_id}"));
            let node_id = ctx.require_id(label);
            let node = tree.messages.get(&node_id).unwrap_or_else(|| {
                panic!("switch_sibling: label '{label}' resolves to id {node_id} which is absent from the grown tree (stale label)")
            });
            let parent_id = node.parent_message_id.clone().unwrap_or_else(|| {
                panic!("switch_sibling: label '{label}' (id {node_id}) is the root — it has no branching-point parent to switch under")
            });
            let variant = node.variant;
            let parent_label = ctx.id_to_label.get(&parent_id).cloned().unwrap_or_else(|| {
                panic!(
                    "switch_sibling: the parent of '{label}' (id {parent_id}) is not a registered label — \
                     it must be a tracked branching point (a U node or user-run-member kind notice)"
                )
            });
            let active_path = post_grow_active_path(tree, &self.branch_viewed_child_variant, ctx);
            let siblings: Vec<i64> = tree
                .messages
                .values()
                .filter(|m| m.parent_message_id.as_deref() == Some(parent_id.as_str()))
                .map(|m| m.variant)
                .collect();
            (parent_id, variant, parent_label, active_path, siblings)
        };

        if !active_path.contains(&parent_id) {
            panic!(
                "switch_sibling: the branching point under '{label}' (parent {parent_label}, id {parent_id}) \
                 is not on the active path {active_path:?} — navigate to a sibling of it first"
            );
        }
        if !siblings.contains(&variant) {
            panic!(
                "switch_sibling: variant {variant} for '{label}' does not match a child of the \
                 branching point {parent_label} (available: {siblings:?})"
            );
        }

        match self.branch_viewed_child_variant.get_mut(&parent_label) {
            Some(entry) => *entry = variant,
            None => panic!(
                "switch_sibling: parent '{parent_label}' has no entry in the tracked dense map \
                 {:?} — every branching point with children must already be a key, and navigation \
                 never creates entries (testkit desync)",
                self.branch_viewed_child_variant
            ),
        }

        self
    }

    pub(super) fn next_view_op_index(&self) -> usize {
        self.op_responses.keys().filter(|label| label.starts_with("view_")).count()
    }

    /// The executed step's parsed response (final NDJSON line / JSON body).
    ///
    /// Op auto-labels (k = the same per-target counter the node auto-labels
    /// `{T}_chat_{k}_user` / `{T}_chat_{k}_assy` / `{T}_branch_{k}` use,
    /// i.e. the count before this op, 0-based):
    ///
    /// - the root chat (the conversation-creating `POST /`): `root_chat`
    /// - per target T (0-based): `{T}_chat_{k}`, `{T}_branch_{k}`,
    ///   `{T}_edit_{k}`, `{T}_delete_{k}`, `{T}_fork_{k}`
    /// - rejected attempts on T (0-based per kind): `{T}_chat_rejected_{k}`,
    ///   `{T}_branch_rejected_{k}`, `{T}_branch_rejected_run_{k}`,
    ///   `{T}_edit_rejected_{k}`, `{T}_delete_rejected_{k}`,
    ///   `{T}_fork_rejected_{k}`
    /// - global (not per-target, 0-based): `view_{k}`, `validate_{k}`
    ///
    /// Lifecycle: cleared at the start of each `grow()` — the map reflects
    /// the most recently grown conversation's ops only.
    pub fn op_response(&self, op_label: &str) -> Option<&Value> {
        self.op_responses.get(op_label).map(|(_, body)| body)
    }

    pub(super) fn op_response_entry(&self, label: &str) -> Option<&(StatusCode, Value)> {
        self.op_responses.get(label)
    }

    pub(super) fn clear_op_responses(&mut self) {
        self.op_responses.clear();
    }

    pub(super) fn record_op_response(&mut self, label: String, status: StatusCode, body: Value) {
        if self.op_responses.contains_key(&label) {
            panic!(
                "record_op_response: op label '{label}' is already recorded — \
                 deterministic op auto-labels are unique within one grow, so a \
                 duplicate is a testkit bug"
            );
        }
        self.op_responses.insert(label, (status, body));
    }
}

impl Drop for Forest {
    fn drop(&mut self) {
        let ids = std::mem::take(&mut self.cleanup_ids);
        let app_ids = std::mem::take(&mut self.cleanup_app_ids);
        if ids.is_empty() && app_ids.is_empty() {
            return;
        }
        let database_url = super::load_db_url();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().build() {
                rt.block_on(async {
                    let options = sqlx::sqlite::SqliteConnectOptions::from_str(&database_url)
                        .expect("invalid database URL")
                        .foreign_keys(true);
                    match sqlx::SqlitePool::connect_with(options).await {
                        Ok(pool) => {
                            for id in &ids {
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversation_messages WHERE conversation_id = ?", id)
                                        .execute(&pool)
                                        .await
                                {
                                    eprintln!(
                                        "Forest::drop: failed to delete messages \
                                         for {id}: {err}"
                                    );
                                }
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM conversations WHERE id = ?", id).execute(&pool).await
                                {
                                    eprintln!(
                                        "Forest::drop: failed to delete \
                                         conversation {id}: {err}"
                                    );
                                }
                            }
                            // Applications go last: their conversations (above)
                            // and the messages those conversations cascade to
                            // are gone, so the delete cannot hit an FK.
                            for id in &app_ids {
                                if let Err(err) =
                                    sqlx::query!("DELETE FROM applications WHERE id = ?", id).execute(&pool).await
                                {
                                    eprintln!(
                                        "Forest::drop: failed to delete \
                                         application {id}: {err}"
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("Forest::drop: failed to connect for cleanup: {err}");
                        }
                    }
                });
            }
            let _ = tx.send(());
        });
        let _ = rx.recv();
    }
}

#[allow(dead_code)]
fn post_grow_active_path(tree: &Tree, tracked: &HashMap<String, i64>, ctx: &BranchCtx) -> Vec<String> {
    let bvcv: HashMap<String, i64> = tracked
        .iter()
        .filter_map(|(label, variant)| ctx.label_to_id.get(label).map(|id| (id.clone(), *variant)))
        .collect();
    let root = tree
        .messages
        .values()
        .find(|m| m.parent_message_id.is_none())
        .map(|m| m.id.clone())
        .unwrap_or_else(|| panic!("post_grow_active_path: the grown tree has no root (a node with no parent)"));
    let mut children: HashMap<&String, Vec<&Message>> = HashMap::new();
    for m in tree.messages.values() {
        if let Some(p) = &m.parent_message_id {
            children.entry(p).or_default().push(m);
        }
    }
    let mut path = vec![root.clone()];
    let mut current = root;
    while let Some(kids) = children.get(&current) {
        if kids.is_empty() {
            break;
        }
        let current_msg = &tree.messages[&current];
        if is_branching_point_msg(current_msg, tree) {
            let Some(&v) = bvcv.get(&current) else {
                let variants: Vec<i64> = kids.iter().map(|m| m.variant).collect();
                panic!(
                    "post_grow_active_path: branching point (id {current}) has children \
                     (variants: {variants:?}) but no tracked bvcv entry — the tracked map is \
                     dense over branching points, so a missing entry is a contract violation"
                );
            };
            match kids.iter().find(|m| m.variant == v) {
                Some(child) => {
                    current = child.id.clone();
                    path.push(current.clone());
                }
                None => {
                    let available: Vec<i64> = kids.iter().map(|m| m.variant).collect();
                    panic!(
                        "post_grow_active_path: bvcv entry (id {current}) = {v} matches no child \
                         (available variants: {available:?}) — stale navigation after a delete"
                    );
                }
            }
        } else {
            if kids.len() != 1 {
                let variants: Vec<i64> = kids.iter().map(|m| m.variant).collect();
                panic!(
                    "post_grow_active_path: non-branching-point node (id {current}) has {} children \
                     (variants: {variants:?}); a run-internal node must have exactly one child",
                    kids.len()
                );
            }
            current = kids[0].id.clone();
            path.push(current.clone());
        }
    }
    path
}

#[allow(dead_code)]
fn is_branching_point_msg(msg: &Message, tree: &Tree) -> bool {
    if msg.role == "user" {
        return true;
    }
    if msg.role == "synthetic" {
        let Some(parent_id) = &msg.parent_message_id else { return false };
        let Some(parent) = tree.messages.get(parent_id) else { return false };
        let is_user_run_member = msg.run_id.as_deref() == Some(format!("r_{parent_id}").as_str());
        return is_user_run_member && parent.role == "user";
    }
    false
}
