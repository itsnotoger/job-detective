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
    /// The enabled tool NAMES sent with this chat request. The frontend
    /// ALWAYS sends the list (empty when none — it is a global enabled set,
    /// sent "dense in" like bvcv), so the testkit mirrors that: this field is
    /// sent on every chat POST, empty `[]` by default (byte-identical
    /// observable behavior to the no-tool path — the backend treats `[]` and
    /// absent as "no tools").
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

/// The conversation named in the `/continue` URL's path.
///
/// A `/continue` targets a run by `run_id`, but the URL still names a
/// conversation — and the two need not agree: a cross-conversation `run_id`
/// (a run head that lives in a DIFFERENT conversation) is exactly what
/// naming the URL's conversation explicitly makes reachable.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum ConvTarget {
    Tree(String),
    RawId(String),
}

#[derive(Clone, Debug)]
pub enum TreeStep {
    /// Branch off the run identified by `target_label` (any member of the run;
    /// grow resolves it to the run's `run_id`). The new run is a sibling under
    /// the run's U node; `tools` names the enabled tool set offered to the new
    /// run.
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
    /// Delete the node identified by `target_label` (DELETE, public API) —
    /// see [`TreeSpec::delete`] for the delete semantics.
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
    /// `run_id: Some(..)` = form A (resume a started run, with or without
    /// answers); `run_id: None` = form B (start a run off a childless U /
    /// the viewed head). The `run_id` value is either a `$`-label (e.g.
    /// `$root_assistant` — resolved to `r_{db_id}` at grow time) or a raw
    /// run id used VERBATIM. `tools` is the offered tool set — sent dense
    /// in, `[]` for bare/form B, and it MUST include the run's continuation
    /// tool for an answer to be accepted. `answers` are the continuation
    /// answers (empty for bare/form B; N for the batched case). `conv: None`
    /// = this tree's own conversation; `Some(..)` names a (possibly
    /// different) conversation in the URL. `expected_error: Some(..)` marks
    /// the rejection arm.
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
    /// Assert that the immediately preceding op's response carried the
    /// value `expected` at RFC 6901 JSON pointer `pointer`.
    ///
    /// "The preceding op" is the last executed op step — the root chat, a
    /// `chat`, `branch`, `edit`, `delete`, `fork`, or a *rejected* attempt;
    /// navigation does not count.
    ///
    /// Field-VALUE only: structural asserts (length, type) are not field
    /// values and stay hand-rolled in the test.
    ExpectField {
        pointer: String,
        expected: Value,
    },
    Navigate,
}

/// Declarative conversation tree specification.
///
/// Steps are executed in declaration order, enabling branches that depend
/// on chat-created labels and vice versa. Every operation a frontend user
/// performs — edit, delete, fork, navigation, *rejected* attempts — is a
/// step, so the spec is the complete operation history of the conversation.
///
/// # Example
/// ```ignore
/// let spec = TreeSpec::new("MyConversation")
///     .application_id("app-001")
///     .root_user("hello")
///     .root_assy("mock: hello")
///     .edit("$root_user", "edited hello")
///     .branch(BranchOp {
///         target: "$root_assistant",
///         assy: "$alt",
///         tools: vec![],
///     });
/// ```
#[derive(Clone)]
pub struct TreeSpec {
    pub name: String,
    pub root_messages: Vec<TreeNode>,
    pub steps: Vec<TreeStep>,
    pub application_id: Option<String>,
    /// Grow-time app setup: the id of an EXISTING application to LINK to the
    /// conversation after it is created and BEFORE the root chat (a staleness
    /// scan during the root run then sees the link). The app must already
    /// exist (seed it via `Forest::seed_app` or the free `testkit::seed_app`
    /// first). Mutually exclusive with `application_id` (Mode A pre-creates
    /// its own FK link) and with `root_kind` (Mode B has no conversation id
    /// before the root chat) — the grow-time assert enforces both.
    pub link_application: Option<String>,
    /// Grow-time app setup: the id of an EXISTING application to BUMP (PUT
    /// with `{"company": "BumpedCo-<app_id>"}`) after the conversation is
    /// created and BEFORE the root chat, so a staleness scan during the root
    /// run sees the bumped revision. When both this and `link_application`
    /// are set, the grow order is link → bump → root chat. Same mutual
    /// exclusions as `link_application`.
    pub bump_application: Option<String>,
    /// The enabled tool NAMES for the conversation-creating (root) chat.
    /// The mock native branch is driven by a `[MOCK_NATIVE_TOOL]` marker in
    /// the conversation's FIRST (root) user message plus a non-empty enabled
    /// set (see `testkit::mock`).
    pub root_tools: Vec<String>,
    /// The reasoning-generation toggle for the conversation-creating (root)
    /// chat: `None` (the default) → the key is OMITTED from the root chat
    /// POST (the backend applies its documented default `true`); `Some(b)` →
    /// the key is sent explicitly. The knob controls GENERATION only (the
    /// testkit's seam for the `[MOCK_REASONING]` mock hook) — persistence
    /// and re-feed are unconditional.
    pub root_generate_reasoning: Option<bool>,
    /// The conversation `kind` for the conversation-creating (root) chat:
    /// `None` (the default) → the testkit
    /// pre-creates the row (schema default `'chat'`) and the root POST takes
    /// the backend's EXISTING-conversation path; `Some(k)` → the testkit does
    /// NOT pre-create the row, omits `conversation_id` from the root POST, and
    /// sends `kind: k` so the backend's CREATION path assigns it (persisting
    /// the kind, and for `k == 'insight'` the kind-notice row between the root
    /// user and the first assistant head). Mirrors the frontend's Insights
    /// launcher, which starts conversations with `kind: "insight"`. Mutually
    /// exclusive with `application_id` (the public creation flow carries no
    /// app link — an app-linked conversation must be pre-created). The backend
    /// rejects any value other than 'chat'/'insight' with a 400 naming both
    /// literals.
    pub root_kind: Option<String>,
    /// Pre-seeded root mode: the id of a pre-seeded childless-U conversation
    /// this spec ADOPTS instead of running the conversation-creating root
    /// chat. The test that seeded the conversation (via
    /// `testkit::seed_conversation` + `seed_childless_u`) owns the row and
    /// its cleanup (`ConvGuard`); grow GETs the conversation, validates the
    /// expected shape (a childless `U`, optionally followed by the synthetic
    /// run-boundary notice `N` (run_id NULL)), registers `$root_user` (and
    /// `$root_notice` when the N is present), mirrors the structure, and
    /// syncs the tracked dense bvcv from the GET — no HTTP edit op fires, so
    /// no op label is minted. Mutually exclusive with the root-chat surface
    /// (non-empty `root_messages`, `application_id`, `root_kind`,
    /// `link_application`, `bump_application`, non-empty `root_tools`,
    /// `root_generate_reasoning`) — the grow-time assert enforces it.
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

    /// Grow-time app setup — see the `link_application` field doc.
    #[allow(dead_code)]
    pub fn link_application(mut self, app_id: impl Into<String>) -> Self {
        self.link_application = Some(app_id.into());
        self
    }

    /// Grow-time app setup — see the `bump_application` field doc.
    #[allow(dead_code)]
    pub fn bump_application(mut self, app_id: impl Into<String>) -> Self {
        self.bump_application = Some(app_id.into());
        self
    }

    /// Set the enabled tool NAMES for the conversation-creating (root) chat.
    ///
    /// For a PAUSED root run: the root user message carries the mock
    /// continuation marker (`testkit::mock::ask_calibration`) AND this
    /// enabled set includes `ask_calibration` — the conversation-creating
    /// root run pauses at a resumable C-leaf, resumed via the `continue_*`
    /// builders.
    pub fn root_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.root_tools = tools.into_iter().map(|t| t.into()).collect();
        self
    }

    /// Set the reasoning-generation toggle for the root chat — see the
    /// `root_generate_reasoning` field doc.
    pub fn root_generate_reasoning(mut self, enabled: bool) -> Self {
        self.root_generate_reasoning = Some(enabled);
        self
    }

    /// Set the conversation `kind` for the root chat — see the `root_kind`
    /// field doc.
    pub fn root_kind(mut self, kind: impl Into<String>) -> Self {
        self.root_kind = Some(kind.into());
        self
    }

    /// Adopt a pre-seeded childless-U conversation as this spec's root —
    /// see the `pre_seeded_conv` field doc.
    pub fn pre_seeded_conv(mut self, id: impl Into<String>) -> Self {
        self.pre_seeded_conv = Some(id.into());
        self
    }

    /// Edit the content of the node labeled `label` (replayed as a public-API
    /// PUT during grow).
    ///
    /// `label` must reference a node created by an earlier spec step (e.g.
    /// `"$root_user"`). The target must be on the active (viewed) path at
    /// that point; navigate with `.switch_sibling` first if it is not.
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
    /// In every mode the anchor's surviving children repack to dense 1..M and
    /// the view clamps to a survivor. The target does NOT have to be the
    /// viewed sibling in either mode.
    pub fn delete(mut self, label: impl Into<String>, mode: DeleteMode) -> Self {
        self.steps.push(TreeStep::Delete {
            target_label: require_label_prefix(&label.into()).to_string(),
            sibling_set: matches!(mode, DeleteMode::SiblingSet),
            message_route: matches!(mode, DeleteMode::Message),
        });
        self
    }

    /// Fork the visible conversation path at the node labeled `label` into a
    /// new conversation named `name` (replayed as a public-API POST /fork
    /// during grow) — see the fork grow arm for the clone/bvcv mechanics.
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

    /// Record a *rejected* chat attempt on the node labeled `label`.
    ///
    /// During grow the testkit sends the exact POST / a positive `.chat`
    /// step would (same bvcv payload, same `message`), records the
    /// attempt's response, and asserts the body contains
    /// `expected_error`. The attempt is what a frontend user could make
    /// (visibility-gated, like `.delete`) but it leaves no trace: no bvcv
    /// sync, no label registration, no tree add — grow continues against
    /// the unchanged tree.
    ///
    /// Sugar: this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
    /// For a rejection whose payload needs a non-empty enabled set (e.g. the
    /// generation gate under a paused run offering its continuation tool),
    /// use [`Self::expect_chat_rejected_with_tools`].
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

    /// Record a *rejected* branch attempt with a WELL-FORMED run id on the
    /// node labeled `label`.
    ///
    /// During grow the testkit sends the same POST /conversations/{id}/branch
    /// a positive `.branch` step would (same bvcv payload), with `run_id`
    /// namespaced as `r_{label-id}` — past the prefix guard, so the
    /// post-prefix validations (head lookup, bvcv up-walk, …) are what must
    /// reject. Records the attempt's response and asserts the body contains
    /// `expected_error`.
    ///
    /// Sugar: this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
    pub fn expect_branch_rejected_run(mut self, label: impl Into<String>, expected_error: impl Into<String>) -> Self {
        self.steps.push(TreeStep::ExpectBranchRejectedRun {
            target_label: require_label_prefix(&label.into()).to_string(),
            expected_error: expected_error.into(),
        });
        self.steps.push(TreeStep::ExpectStatus { code: StatusCode::BAD_REQUEST });
        self
    }

    /// Resume a STARTED run with one continuation answer (form A, N=1) — see the [`TreeStep::Continue`] doc.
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

    /// Start a run off a childless U / the viewed head via `POST /continue`
    /// (form B): `run_id` is absent (the key is OMITTED from the payload —
    /// wire-faithful), so the backend starts a run off the viewed leaf (a
    /// childless U or a run_id-less notice). `tools` is the offered tool set
    /// for the NEW run. No answers are possible (the run has not started).
    /// Targets this tree's own conversation.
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

    /// Resume a STARTED run with N continuation answers in one continue (batched) — see the [`TreeStep::Continue`] doc.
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

    /// Mid-run application mutation: bump the application
    /// `app_id` via `PUT /applications/{app_id}` with `patch` sent VERBATIM
    /// as the body (a partial update on the wire — a single-field body like
    /// `{"company": "Diverged Co"}` is the staleness-divergence case).
    /// `app_id` is a CONCRETE UUID — the app is seeded by the test via the
    /// `testkit::seed_app` free fn (it is NOT a tree node, so no `$` label).
    /// The step interleaves between chat/continue steps in declaration
    /// order; the response is captured under the op auto-label `app_bump_{k}`
    /// (assert on it via `Forest::op_response`). No bvcv sync, no
    /// tree-state update.
    pub fn bump_app(mut self, app_id: impl Into<String>, patch: Value) -> Self {
        self.steps.push(TreeStep::BumpApp { app_id: app_id.into(), patch });
        self
    }

    /// Mid-run application mutation: delete the application
    /// `app_id` via `DELETE /applications/{app_id}` (asserts 200 and
    /// `/status == "deleted"`). `app_id` is a CONCRETE UUID — the app is
    /// seeded by the test via the `testkit::seed_app` free fn (not a tree
    /// node). The step interleaves between chat/continue steps in
    /// declaration order; the response is captured under the op auto-label
    /// `app_del_{k}` (assert on it via `Forest::op_response`). No bvcv sync,
    /// no tree-state update.
    pub fn delete_app(mut self, app_id: impl Into<String>) -> Self {
        self.steps.push(TreeStep::DeleteApp { app_id: app_id.into() });
        self
    }

    /// Record a *rejected* `POST /continue` attempt.
    ///
    /// `run_id` is the raw run id — including malformed literals
    /// (`"bad_id"`) and cross-conversation ids (a run head that lives in a
    /// DIFFERENT conversation), the `continue_rejection_set` d1–d3 cases — or
    /// a `$`-label naming a same-conv run head (resolved to `r_{db_id}` at
    /// grow time), the d5–d6 cases.
    /// `conv: None` names this tree's own conversation in the URL; `Some(..)`
    /// names a different conversation (the d3 cross-conv case). `tools` is
    /// carried in the payload for wire fidelity (the d5/d6 answers-validation
    /// cases need the continuation tool present to reach their error).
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

    /// Assert that the immediately preceding op's response carried status
    /// `code`.
    pub fn expect_status(mut self, code: StatusCode) -> Self {
        self.steps.push(TreeStep::ExpectStatus { code });
        self
    }

    /// Assert that the immediately preceding op's response carried the
    /// value `expected` at RFC 6901 JSON pointer `pointer` — see the
    /// [`TreeStep::ExpectField`] doc.
    #[allow(dead_code)]
    pub fn expect_field(mut self, pointer: &str, expected: Value) -> Self {
        self.steps.push(TreeStep::ExpectField { pointer: pointer.to_string(), expected });
        self
    }

    /// Set the root user message. Auto-registers the label `"$root_user"`
    /// when the tree is grown. For the paused-root recipe, see the
    /// [`Self::root_tools`] doc.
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
