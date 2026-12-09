use std::collections::HashMap;

use reqwest::StatusCode;
use serde_json::Value;

pub const ROOT_USER: &str = "$root_user";
pub const ROOT_ASSISTANT: &str = "$root_assistant";
pub const ROOT_NOTICE: &str = "$root_notice";

pub use super::tree_model::CreatedTree;

pub fn require_label_prefix(label: &str) -> &str {
    if !label.starts_with('$') {
        panic!("label '{}' must start with '$' to signal a node reference (e.g. '$root_assistant')", label)
    }
    label
}

pub fn require_content_not_label(content: &str) -> &str {
    if content.starts_with('$') {
        panic!("message content '{}' must not start with '$' (that signals a node label, not text)", content)
    }
    content
}

#[derive(Clone, Copy, Debug)]
pub enum DeleteMode {
    Single,
    SiblingSet,
    Message,
}

#[derive(Clone, Debug)]
pub struct BranchOp<'a> {
    pub target: &'a str,
    pub assy: &'a str,
    pub tools: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ChatOp<'a> {
    pub target: &'a str,
    pub message: &'a str,
    pub user: &'a str,
    pub assy: &'a str,
    pub tools: Vec<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum TreeNode {
    User { content: String, label: Option<String> },
    Assy { content: String, label: Option<String> },
}

#[allow(dead_code)]
#[derive(Clone, Default)]
pub struct BranchCtx {
    pub conversation_id: String,
    pub label_to_id: HashMap<String, String>,
    pub id_to_label: HashMap<String, String>,
}

impl BranchCtx {
    pub fn new(conversation_id: String) -> Self {
        Self { conversation_id, label_to_id: HashMap::new(), id_to_label: HashMap::new() }
    }

    pub fn register(&mut self, label: impl Into<String>, id: impl Into<String>) {
        let label = label.into();
        let id = id.into();
        if let Some(existing) = self.label_to_id.get(&label) {
            panic!(
                "register: label '{label}' is already registered to node id '{existing}' — \
                 a second registration (node id '{id}') would silently overwrite it and \
                 corrupt the label→id mapping. Two distinct nodes must not share a label \
                 (auto-label collision in grow(), or the same explicit label on two spec \
                 nodes)"
            );
        }
        if let Some(existing_label) = self.id_to_label.get(&id) {
            panic!(
                "register: node id '{id}' is already registered under label \
                 '{existing_label}' — registering it under label '{label}' would corrupt \
                 the id→label reverse index (the same backend node id was reported under \
                 two labels)"
            );
        }
        self.label_to_id.insert(label.clone(), id.clone());
        self.id_to_label.insert(id, label);
    }

    pub fn node_id(&self, label: &str) -> Option<&String> {
        self.label_to_id.get(label)
    }

    pub fn require_id(&self, label: &str) -> String {
        require_label_prefix(label);
        self.label_to_id.get(label).cloned().unwrap_or_else(|| {
            panic!(
                "label '{}' not found in tree (available: {:?}) — the label was \
                     never registered during grow(). Declare it in the TreeSpec \
                     and grow it instead",
                label,
                self.label_to_id.keys().collect::<Vec<_>>()
            )
        })
    }
}

#[derive(Clone, Debug)]
pub struct NavOp {
    pub sibling_label: String,
    pub variant: i64,
}

#[derive(Clone, Debug)]
pub struct ContinueAnswer {
    pub tool_use_id: String,
    pub content: String,
}

/// Cross-conv `run_id` in the URL makes cross-conv continue reachable — see the continue endpoint's conv resolution.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum ConvTarget {
    Tree(String),
    RawId(String),
}

#[derive(Clone, Debug)]
pub enum TreeStep {
    Branch {
        target_label: String,
        nodes: Vec<TreeNode>,
        tools: Vec<String>,
    },
    Chat {
        target_label: String,
        ctx: ChatCtx,
    },
    Edit {
        target_label: String,
        new_content: String,
    },
    Delete {
        target_label: String,
        sibling_set: bool,
        message_route: bool,
    },
    Fork {
        target_label: String,
        name: String,
    },
    /// Resume (or start) a run via `POST /conversations/{conv}/continue`.
    /// `run_id: Some(..)` = form A (resume a started run); `run_id: None` =
    /// form B (start a run off a childless U / the viewed head). The `run_id`
    /// value is either a `$`-label (resolved to `r_{db_id}` at grow time) or
    /// a raw run id used VERBATIM. `tools` MUST include the run's continuation
    /// tool for an answer to be accepted.
    Continue {
        run_id: Option<String>,
        tools: Vec<String>,
        answers: Vec<ContinueAnswer>,
        conv: Option<ConvTarget>,
        expected_error: Option<String>,
    },
    BumpApp {
        app_id: String,
        patch: Value,
    },
    DeleteApp {
        app_id: String,
    },
    ExpectEditRejected {
        target_label: String,
        new_content: String,
        expected_error: String,
    },
    ExpectDeleteRejected {
        target_label: String,
        sibling_set: bool,
        message_route: bool,
        expected_error: String,
    },
    ExpectForkRejected {
        target_label: String,
        expected_error: String,
    },
    ExpectChatRejected {
        target_label: String,
        message: String,
        tools: Vec<String>,
        expected_error: String,
    },
    ExpectBranchRejected {
        target_label: String,
        expected_error: String,
    },
    ExpectBranchRejectedRun {
        target_label: String,
        expected_error: String,
    },
    ExpectStatus {
        code: StatusCode,
    },
    /// Assert that the last executed op step's response body carried
    /// `expected` at RFC 6901 JSON pointer `pointer` (navigation steps are
    /// excluded). Field values only — structural asserts stay hand-rolled
    /// in the test.
    ExpectField {
        pointer: String,
        expected: Value,
    },
    Navigate,
}

#[derive(Clone)]
pub struct TreeSpec {
    pub name: String,
    pub root_messages: Vec<TreeNode>,
    pub steps: Vec<TreeStep>,
    pub application_id: Option<String>,
    pub link_application: Option<String>,
    pub bump_application: Option<String>,
    /// The enabled tool NAMES for the conversation-creating (root) chat. The
    /// mock's native-tool branch fires only when this set is non-empty AND the
    /// message carries a mock marker (backend/src/llm/mock.rs).
    pub root_tools: Vec<String>,
    pub root_generate_reasoning: Option<bool>,
    pub root_kind: Option<String>,
    pub pre_seeded_conv: Option<String>,
    pub navigation_ops: Vec<NavOp>,
}

impl TreeSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root_messages: Vec::new(),
            steps: Vec::new(),
            application_id: None,
            link_application: None,
            bump_application: None,
            root_tools: Vec::new(),
            root_generate_reasoning: None,
            root_kind: None,
            pre_seeded_conv: None,
            navigation_ops: Vec::new(),
        }
    }

    pub fn application_id(mut self, id: impl Into<String>) -> Self {
        self.application_id = Some(id.into());
        self
    }

    #[allow(dead_code)]
    pub fn link_application(mut self, app_id: impl Into<String>) -> Self {
        self.link_application = Some(app_id.into());
        self
    }

    #[allow(dead_code)]
    pub fn bump_application(mut self, app_id: impl Into<String>) -> Self {
        self.bump_application = Some(app_id.into());
        self
    }

    /// Set the enabled tool NAMES for the conversation-creating (root) chat.
    /// Pausing the root run requires BOTH: the root user message carries the
    /// mock continuation marker (`testkit::mock::ask_calibration`) AND this
    /// enabled set includes that tool — the root run then pauses at a
    /// resumable C-leaf, resumed via the `continue_*` builders.
    pub fn root_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.root_tools = tools.into_iter().map(|t| t.into()).collect();
        self
    }

    pub fn root_generate_reasoning(mut self, enabled: bool) -> Self {
        self.root_generate_reasoning = Some(enabled);
        self
    }

    pub fn root_kind(mut self, kind: impl Into<String>) -> Self {
        self.root_kind = Some(kind.into());
        self
    }

    pub fn pre_seeded_conv(mut self, id: impl Into<String>) -> Self {
        self.pre_seeded_conv = Some(id.into());
        self
    }

    pub fn edit(mut self, label: impl Into<String>, new_content: impl Into<String>) -> Self {
        let new_content = new_content.into();
        require_content_not_label(&new_content);
        self.steps.push(TreeStep::Edit { target_label: require_label_prefix(&label.into()).to_string(), new_content });
        self
    }

    /// Delete the node labeled `label` (replayed as a public-API DELETE
    /// during grow). The target must be VISIBLE at that point — on the
    /// active path, or a sibling of an on-path node (the backend imposes no
    /// path check on delete targets; a frontend user can delete any visible
    /// message). grow panics pre-HTTP otherwise.
    ///
    /// `mode` selects the delete semantics — and, for
    /// [`DeleteMode::Message`], the route:
    /// - [`DeleteMode::Single`] — delete the target and its entire descendant
    ///   subtree. The route is chosen by the target's role: a
    ///   **run member** (a non-U node — any run node, including a lone-head
    ///   text assistant) is deleted via the runs route
    ///   (`DELETE /runs/{run_id}`), which deletes the WHOLE run; a **U node**
    ///   is deleted via the messages route (`DELETE /messages/{id}`), whose
    ///   semantics are unchanged. For a text-only tree the two routes are
    ///   behaviorally identical (a lone-head text assistant is a run of one
    ///   node), so existing text-target delete tests are unaffected by the
    ///   route switch.
    /// - [`DeleteMode::SiblingSet`] — delete the target's whole sibling set:
    ///   for a run member, all of the run's U node's children (every sibling
    ///   run); for a U node, all of its parent's children.
    /// - [`DeleteMode::Message`] — delete the SINGLE target
    ///   node (target + its descendant subtree) via the messages route
    ///   (`DELETE /messages/{id}`) regardless of role: valid for U and non-U
    ///   targets alike; for a non-U (run-member) target this bypasses the
    ///   whole-run runs-route delete — exactly one node (plus its descendant
    ///   subtree) is removed.
    ///
    /// In every mode the target does NOT have to be the viewed sibling.
    pub fn delete(mut self, label: impl Into<String>, mode: DeleteMode) -> Self {
        self.steps.push(TreeStep::Delete {
            target_label: require_label_prefix(&label.into()).to_string(),
            sibling_set: matches!(mode, DeleteMode::SiblingSet),
            message_route: matches!(mode, DeleteMode::Message),
        });
        self
    }

    pub fn fork(mut self, label: impl Into<String>, name: impl Into<String>) -> Self {
        self.steps
            .push(TreeStep::Fork { target_label: require_label_prefix(&label.into()).to_string(), name: name.into() });
        self
    }

    pub fn expect_edit_rejected(
        mut self,
        label: impl Into<String>,
        new_content: impl Into<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        let new_content = new_content.into();
        require_content_not_label(&new_content);
        self.steps.push(TreeStep::ExpectEditRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            new_content,
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn expect_delete_rejected(
        mut self,
        label: impl Into<String>,
        mode: DeleteMode,
        expected_error: impl Into<String>,
    ) -> Self {
        self.steps.push(TreeStep::ExpectDeleteRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            sibling_set: matches!(mode, DeleteMode::SiblingSet),
            message_route: matches!(mode, DeleteMode::Message),
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn expect_fork_rejected(mut self, label: impl Into<String>, expected_error: impl Into<String>) -> Self {
        self.steps.push(TreeStep::ExpectForkRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn expect_chat_rejected(
        mut self,
        label: impl Into<String>,
        message: impl Into<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        let message = message.into();
        require_content_not_label(&message);
        self.steps.push(TreeStep::ExpectChatRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            message,
            tools: Vec::new(),
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn expect_chat_rejected_with_tools(
        mut self,
        label: impl Into<String>,
        message: impl Into<String>,
        tools: Vec<String>,
        expected_error: impl Into<String>,
    ) -> Self {
        let message = message.into();
        require_content_not_label(&message);
        self.steps.push(TreeStep::ExpectChatRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            message,
            tools,
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn expect_branch_rejected(mut self, label: impl Into<String>, expected_error: impl Into<String>) -> Self {
        self.steps.push(TreeStep::ExpectBranchRejected {
            target_label: require_label_prefix(&label.into()).to_string(),
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn expect_branch_rejected_run(mut self, label: impl Into<String>, expected_error: impl Into<String>) -> Self {
        self.steps.push(TreeStep::ExpectBranchRejectedRun {
            target_label: require_label_prefix(&label.into()).to_string(),
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    pub fn continue_with(mut self, run_id: impl Into<String>, answer: ContinueAnswer, tools: Vec<String>) -> Self {
        self.steps.push(TreeStep::Continue {
            run_id: Some(run_id.into()),
            tools,
            answers: vec![answer],
            conv: None,
            expected_error: None,
        });
        self
    }

    pub fn continue_bare(mut self, run_id: impl Into<String>, tools: Vec<String>) -> Self {
        self.steps.push(TreeStep::Continue {
            run_id: Some(run_id.into()),
            tools,
            answers: Vec::new(),
            conv: None,
            expected_error: None,
        });
        self
    }

    pub fn continue_off_head(mut self, tools: Vec<String>) -> Self {
        self.steps.push(TreeStep::Continue {
            run_id: None,
            tools,
            answers: Vec::new(),
            conv: None,
            expected_error: None,
        });
        self
    }

    pub fn continue_multi(
        mut self,
        run_id: impl Into<String>,
        answers: Vec<ContinueAnswer>,
        tools: Vec<String>,
    ) -> Self {
        self.steps.push(TreeStep::Continue {
            run_id: Some(run_id.into()),
            tools,
            answers,
            conv: None,
            expected_error: None,
        });
        self
    }

    pub fn bump_app(mut self, app_id: impl Into<String>, patch: Value) -> Self {
        self.steps.push(TreeStep::BumpApp { app_id: app_id.into(), patch });
        self
    }

    pub fn delete_app(mut self, app_id: impl Into<String>) -> Self {
        self.steps.push(TreeStep::DeleteApp { app_id: app_id.into() });
        self
    }

    /// Record a *rejected* `POST /continue` attempt.
    ///
    /// Unlike the `expect_*_rejected` builders (which hard-append
    /// `expect_status(BAD_REQUEST)`), this one appends
    /// `expect_status(expected_status)` — the continue endpoint rejects with
    /// either 400 (validation) or 404 (head not found / cross-conversation),
    /// so the expected status is a parameter.
    pub fn expect_continue_rejected(
        mut self,
        run_id: impl Into<String>,
        conv: Option<ConvTarget>,
        tools: Vec<String>,
        expected_status: StatusCode,
        expected_error: impl Into<String>,
    ) -> Self {
        self.steps.push(TreeStep::Continue {
            run_id: Some(run_id.into()),
            tools,
            answers: Vec::new(),
            conv,
            expected_error: Some(expected_error.into()),
        });
        self.steps.push(TreeStep::ExpectStatus { code: expected_status });
        self
    }

    pub fn expect_continue_rejected_answered(
        mut self,
        run_id: impl Into<String>,
        conv: Option<ConvTarget>,
        tools: Vec<String>,
        answers: Vec<ContinueAnswer>,
        expected_status: StatusCode,
        expected_error: impl Into<String>,
    ) -> Self {
        self.steps.push(TreeStep::Continue {
            run_id: Some(run_id.into()),
            tools,
            answers,
            conv,
            expected_error: Some(expected_error.into()),
        });
        self.steps.push(TreeStep::ExpectStatus { code: expected_status });
        self
    }

    pub fn expect_status(mut self, code: StatusCode) -> Self {
        self.steps.push(TreeStep::ExpectStatus { code });
        self
    }

    #[allow(dead_code)]
    pub fn expect_field(mut self, pointer: &str, expected: Value) -> Self {
        self.steps.push(TreeStep::ExpectField { pointer: pointer.to_string(), expected });
        self
    }

    pub fn root_user(mut self, content: impl Into<String>) -> Self {
        let content = content.into();
        require_content_not_label(&content);
        self.root_messages.push(TreeNode::User { content, label: None });
        self
    }

    pub fn root_assy(mut self, content: impl Into<String>) -> Self {
        let content = content.into();
        require_content_not_label(&content);
        self.root_messages.push(TreeNode::Assy { content, label: None });
        self
    }

    pub fn branch(mut self, op: BranchOp<'_>) -> Self {
        let node = TreeNode::Assy {
            content: String::new(),
            label: if op.assy.is_empty() { None } else { Some(require_label_prefix(op.assy).to_string()) },
        };
        let resolved_target = require_label_prefix(op.target).to_string();
        self.steps.push(TreeStep::Branch { target_label: resolved_target, nodes: vec![node], tools: op.tools.clone() });
        self
    }

    pub fn chat(mut self, op: ChatOp<'_>) -> Self {
        require_content_not_label(op.message);
        let ctx = ChatCtx {
            message: op.message.to_string(),
            user_label: if op.user.is_empty() { None } else { Some(require_label_prefix(op.user).to_string()) },
            assy_label: if op.assy.is_empty() { None } else { Some(require_label_prefix(op.assy).to_string()) },
            tools: op.tools.clone(),
        };
        let resolved_target = require_label_prefix(op.target).to_string();
        self.steps.push(TreeStep::Chat { target_label: resolved_target, ctx });
        self
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn switch_sibling(mut self, sibling_label: impl Into<String>, variant: i64) -> Self {
        let sibling_label = require_label_prefix(&sibling_label.into()).to_string();

        self.navigation_ops.push(NavOp { sibling_label, variant });

        self.steps.push(TreeStep::Navigate);

        self
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct ChatCtx {
    pub message: String,
    pub user_label: Option<String>,
    pub assy_label: Option<String>,
    pub tools: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::BranchCtx;

    #[test]
    #[should_panic(expected = "is already registered to node id")]
    fn register_panics_on_duplicate_label() {
        let mut ctx = BranchCtx::new("conv-1".to_string());
        ctx.register("$node", "uuid-1");
        ctx.register("$node", "uuid-2");
    }

    #[test]
    #[should_panic(expected = "is already registered under label")]
    fn register_panics_on_duplicate_id() {
        let mut ctx = BranchCtx::new("conv-1".to_string());
        ctx.register("$first", "uuid-1");
        ctx.register("$second", "uuid-1");
    }

    #[test]
    fn register_records_distinct_labels() {
        let mut ctx = BranchCtx::new("conv-1".to_string());
        ctx.register("$a", "uuid-1");
        ctx.register("$b", "uuid-2");
        assert_eq!(ctx.require_id("$a"), "uuid-1");
        assert_eq!(ctx.require_id("$b"), "uuid-2");
        assert_eq!(ctx.id_to_label.get("uuid-2").map(String::as_str), Some("$b"));
    }
}
