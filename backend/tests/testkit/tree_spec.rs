//! In-memory tree declaration for branching conversation tests.
//!
//! Provides [`TreeSpec`] for declaratively describing a conversation tree,
//! [`TreeNode`] for node types, and [`BranchCtx`] for per-conversation
//! label-to-UUID tracking.

use std::collections::HashMap;

use reqwest::StatusCode;
use serde_json::Value;

/// Implicit root user node (no parent, top of tree).
pub const ROOT_USER: &str = "$root_user";
/// Implicit root assistant node (child of root_user, variant=1).
pub const ROOT_ASSISTANT: &str = "$root_assistant";
/// Implicit root synthetic node (the run-boundary notice, child of root_user):
/// registered during grow ONLY in the pre-seeded root mode (plan 0136 I1),
/// where the spec adopts a pre-seeded childless-U conversation that carries
/// the synthetic notice (run_id NULL) between the root U and the first run
/// head.
pub const ROOT_NOTICE: &str = "$root_notice";

pub use super::tree_model::CreatedTree;

/// Require the `$` prefix on a label and return it unchanged.
///
/// The `$` prefix signals that this string is a node reference, not
/// arbitrary text. It is required — bare labels are rejected with a
/// panic, so node references are always visible at call sites. The label
/// is returned as-is (the prefix is never stripped).
pub fn require_label_prefix(label: &str) -> &str {
    if !label.starts_with('$') {
        panic!("label '{}' must start with '$' to signal a node reference (e.g. '$root_assistant')", label)
    }
    label
}

/// Require that message content does NOT start with `$`.
///
/// A leading `$` signals a node label, so content that starts with one is
/// ambiguous between "label" and "text" and is rejected with a panic.
/// Content is returned unchanged.
pub fn require_content_not_label(content: &str) -> &str {
    if content.starts_with('$') {
        panic!("message content '{}' must not start with '$' (that signals a node label, not text)", content)
    }
    content
}

/// Delete semantics for the `.delete` spec step.
#[derive(Clone, Copy, Debug)]
pub enum DeleteMode {
    /// Delete the target and its entire descendant subtree. The parent's
    /// surviving children repack to dense 1..M and the view clamps to a
    /// survivor.
    Single,
    /// Delete the target's whole sibling set (every child of the target's
    /// parent) and all of their descendant subtrees. The parent's (empty)
    /// survivor set means the parent becomes a leaf.
    SiblingSet,
    /// Delete the SINGLE target node (target + its descendant subtree) via
    /// the MESSAGES route (`DELETE /messages/{id}`) (plan 0136 I3): valid for
    /// U and non-U targets alike; for a non-U (run-member) target this
    /// bypasses the whole-run runs-route delete that [`Single`] selects —
    /// exactly one node (plus its descendant subtree) is removed. Carries
    /// single-node extent — `delete_sibling_set` is always `false` for it.
    #[allow(dead_code)] // plan 0136 I3 surface — no test constructs it yet (I3-B consumes it)
    Message,
}

/// Arguments for the `.branch` spec step.
#[derive(Clone, Debug)]
pub struct BranchOp<'a> {
    /// The run to branch from (plan 0050): a label of ANY member of the run —
    /// grow resolves it to the node, then to that node's `run_id` from the last
    /// GET (every run member carries the same `run_id`). The new run is a
    /// sibling under the run's U node.
    pub target: &'a str,
    /// Label for the new assistant sibling; `""` auto-labels at grow time.
    pub assy: &'a str,
    /// The enabled tool NAMES sent with this branch request (plan 0050 —
    /// mirrors `ChatRequest.tools`). Empty `[]` (the default) → the new run is
    /// a single text `A` node (no tool loop); non-empty → the run is a fresh
    /// `C → R → A` tool turn. The branch target is the run, so `tools` governs
    /// what the NEW run offers the model.
    pub tools: Vec<String>,
}

/// Arguments for the `.chat` spec step.
#[derive(Clone, Debug)]
pub struct ChatOp<'a> {
    /// Node to chat with (must be on the active path at this step).
    pub target: &'a str,
    /// Content of the user message.
    pub message: &'a str,
    /// Label for the created user message; `""` auto-labels at grow time.
    pub user: &'a str,
    /// Label for the assistant auto-reply; `""` auto-labels at grow time.
    pub assy: &'a str,
    /// The enabled tool NAMES sent with this chat request. The frontend
    /// ALWAYS sends the list (empty when none — it is a global enabled set,
    /// sent "dense in" like bvcv), so the testkit mirrors that: this field is
    /// sent on every chat POST, empty `[]` by default (byte-identical
    /// observable behavior to the no-tool path — the backend treats `[]` and
    /// absent as "no tools").
    pub tools: Vec<String>,
}

// ── TreeNode ───────────────────────────────────────────────────────────

/// A single node in a conversation tree.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum TreeNode {
    User { content: String, label: Option<String> },
    Assy { content: String, label: Option<String> },
}

// ── BranchCtx ──────────────────────────────────────────────────────────

/// Per-conversation label-to-UUID tracking.
///
/// Created when [`TreeSpec`] is grown, populated as HTTP calls return IDs.
#[allow(dead_code)]
#[derive(Clone, Default)]
pub struct BranchCtx {
    pub conversation_id: String,
    /// Label → actual UUID returned by the backend.
    pub label_to_id: HashMap<String, String>,
    /// Reverse index: UUID → label (for error messages).
    pub id_to_label: HashMap<String, String>,
}

impl BranchCtx {
    pub fn new(conversation_id: String) -> Self {
        Self { conversation_id, label_to_id: HashMap::new(), id_to_label: HashMap::new() }
    }

    /// Record a node ID under a label.
    ///
    /// Labels are stored as-is: callers pass `$`-prefixed labels (e.g.
    /// `"$root_user"`), and both maps are keyed by the same prefixed form —
    /// `label_to_id` maps the prefixed label to the UUID, `id_to_label`
    /// maps the UUID back to the prefixed label. There is no auto-prepend
    /// and no bare-key duplicate.
    ///
    /// A duplicate registration is a testkit bug, not a recoverable state: a
    /// label already registered under a different node id means an
    /// auto-label collision in `grow()` (two distinct nodes sharing a
    /// generated label) or a spec authoring error (the same explicit label
    /// on two nodes) — a silent overwrite would corrupt the label→id
    /// mapping, and a later step would resolve the label to the WRONG node
    /// without erroring. Likewise registering the same node id under a
    /// second label would corrupt the reverse index. Both panic loudly,
    /// naming the colliding label and both node ids.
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

    /// Look up a node ID by label.
    pub fn node_id(&self, label: &str) -> Option<&String> {
        self.label_to_id.get(label)
    }

    /// Resolve a label to its ID, or panic with a helpful message.
    ///
    /// Requires `$` prefix (e.g. `$root_assistant`) to signal a node
    /// reference — a missing prefix is an authoring error and panics. The
    /// `$`-prefixed label is used directly as the lookup key — [`register`]
    /// stores labels as-is.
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

// ── TreeSpec ───────────────────────────────────────────────────────────

/// A single navigation operation captured from switch_sibling.
///
/// Captured during spec construction so that navigation state can be
/// replayed during grow() instead of relying on the final spec_bvcv.
#[derive(Clone, Debug)]
pub struct NavOp {
    /// The target label (with $ prefix, e.g. `$root_assistant`) that was switched to.
    pub target: String,
    /// The variant index that was set.
    pub variant: i64,
}

/// A single continuation answer, mirroring the wire shape of
/// `ToolResultPayload` (`{ tool_use_id, content }`). `tool_use_id` is the id
/// of the run's pending continuation `tool_use` (e.g. `mock_tu_1`); `content`
/// is the tool-result text the continuation tool receives (e.g. the
/// calibration answer).
#[derive(Clone, Debug)]
pub struct ContinueAnswer {
    pub tool_use_id: String,
    pub content: String,
}

/// The conversation named in the `/continue` URL's path (plan 0136 I1).
///
/// A `/continue` targets a run by `run_id`, but the URL still names a
/// conversation — and the two need not agree: a cross-conversation `run_id`
/// (a run head that lives in a DIFFERENT conversation) is exactly the
/// `continue_rejection_set` d3 case. Naming the URL's conversation explicitly
/// is what makes that reachable (census §6.3 reading (a)).
///
/// `#[allow(dead_code)]`: plan 0136 I1 surface — no test constructs the
/// variants yet (Batch B consumes them), and the test crate compiles with
/// `-D warnings`.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum ConvTarget {
    /// Resolve a previously-grown tree's name via `name_to_id` to its
    /// conversation id. The named tree must already be grown (`Forest::grow`
    /// inserts into `name_to_id` at the end of each grow).
    Tree(String),
    /// Use a raw conversation id verbatim in the URL path.
    RawId(String),
}

/// A single step in a tree specification.
///
/// Steps are executed in declaration order, so a branch can reference
/// a label created by a preceding chat (and vice versa). An
/// [`TreeStep::ExpectStatus`] step asserts the status code the immediately
/// preceding op's response carried (plan 0134 I1 / D3).
#[derive(Clone, Debug)]
pub enum TreeStep {
    /// Branch off the run identified by `target_label` (any member of the run;
    /// grow resolves it to the run's `run_id`). The new run is a sibling under
    /// the run's U node; `tools` names the enabled tool set offered to the new
    /// run (plan 0050).
    Branch { target_label: String, nodes: Vec<TreeNode>, tools: Vec<String> },
    /// Send a chat message rooted at the node identified by `target_label`.
    Chat { target_label: String, ctx: ChatCtx },
    /// Edit the content of the node identified by `target_label` (PUT, public API).
    Edit { target_label: String, new_content: String },
    /// Delete the node identified by `target_label` (DELETE, public API).
    /// `sibling_set = true` deletes the target's whole sibling set (every child
    /// of the target's parent) and each member's descendant subtree
    /// (subtree delete); `false` deletes only the target and its descendant
    /// subtree. In both cases the parent's surviving children repack to dense
    /// 1..M and the view clamps to a survivor. `message_route = true`
    /// ([`DeleteMode::Message`], plan 0136 I3) routes the delete through the
    /// single-node MESSAGES route (`DELETE /messages/{id}`) even for a non-U
    /// (run-member) target — bypassing the whole-run runs-route delete the
    /// role-based selection would pick.
    Delete { target_label: String, sibling_set: bool, message_route: bool },
    /// Fork the visible conversation path at the node identified by
    /// `target_label` into a new conversation named `name` (POST /fork,
    /// public API). The forked conversation is an assertion target only;
    /// grow continues against the original conversation.
    Fork { target_label: String, name: String },
    /// Resume (or start) a run via `POST /conversations/{conv}/continue`
    /// (plan 0136 I1). `run_id: Some(..)` = form A (resume a started run,
    /// with or without answers); `run_id: None` = form B (start a run off a
    /// childless U / the viewed head). The `run_id` value is either a
    /// `$`-label (e.g. `$root_assistant` — resolved to `r_{db_id}` at grow
    /// time, the run head being a spec-time node; a chain of continues
    /// reuses the SAME head label, since the run head is invariant while
    /// only the run's leaf advances) or a raw run id used VERBATIM
    /// (malformed literals and cross-conv run heads — the
    /// `continue_rejection_set` cases). `tools` is the offered tool set —
    /// sent dense in, `[]` for bare/form B, and it MUST include the run's
    /// continuation tool for an answer to be accepted. `answers` are the
    /// continuation answers (empty for bare/form B; N for the batched case).
    /// `conv: None` = this tree's own conversation; `Some(..)` names a
    /// (possibly different) conversation in the URL. `expected_error: None` =
    /// the happy arm (grow reuses `post_continue`); `Some(..)` marks the
    /// REJECTION arm — grow sends the request via a raw POST, records the
    /// response under the op label, and asserts the body contains
    /// `expected_error` (the status assertion is a trailing
    /// [`TreeStep::ExpectStatus`] the builder pushes); the attempt leaves no
    /// trace.
    Continue {
        run_id: Option<String>,
        tools: Vec<String>,
        answers: Vec<ContinueAnswer>,
        conv: Option<ConvTarget>,
        expected_error: Option<String>,
    },
    /// Mid-run application mutation (plan 0136 I2): update the application
    /// `app_id` via the public `PUT /applications/{app_id}` API, sending
    /// `patch` VERBATIM as the request body (a partial update on the wire —
    /// a single-field body like `{"company": "Diverged Co"}` is the
    /// staleness-divergence case; the free fn's raw-`&Value` design keeps
    /// partial/full bodies wire-faithful). `app_id` is a CONCRETE UUID: the
    /// app is seeded by the test via the `testkit::seed_app` free fn — it is
    /// NOT a tree node, so there is no `$` label and no `$`-resolution. The
    /// grow arm reuses the `bump_app` free fn verbatim and records the
    /// response under the op auto-label `app_bump_{k}` (a per-kind uniform
    /// counter, mirroring `continue_{k}`); it touches no other state — no
    /// bvcv sync (app mutations don't touch bvcv), no tree-state update
    /// (they create no tree nodes). The consuming test asserts on the
    /// response via `Forest::op_response("app_bump_0")`.
    BumpApp { app_id: String, patch: Value },
    /// Mid-run application mutation (plan 0136 I2): delete the application
    /// `app_id` via the public `DELETE /applications/{app_id}` API (the
    /// free fn asserts 200 and `/status == "deleted"`). `app_id` is a
    /// CONCRETE UUID (as [`TreeStep::BumpApp`]: seeded via
    /// `testkit::seed_app`, not a tree node). The grow arm reuses the
    /// `delete_app` free fn verbatim, records the response under the op
    /// auto-label `app_del_{k}`, and touches no other state (no bvcv sync,
    /// no tree-state update).
    #[allow(dead_code)]
    DeleteApp { app_id: String },
    /// A *rejected* edit attempt: grow sends the same PUT a positive
    /// `Edit` step would (same payload), records the attempt's response,
    /// and asserts the body contains `expected_error` (the 400 assertion is
    /// a trailing [`TreeStep::ExpectStatus`] the builder pushes). The
    /// attempt leaves no trace (no bvcv sync, no restructure, no refetch)
    /// and grow continues.
    ExpectEditRejected { target_label: String, new_content: String, expected_error: String },
    /// A *rejected* delete attempt: grow sends the same DELETE a positive
    /// `Delete` step would (same payload, `sibling_set` and `message_route`
    /// included — the route selection is identical to the positive arm),
    /// records the attempt's response, and asserts the body contains
    /// `expected_error` (the 400 assertion is a trailing
    /// [`TreeStep::ExpectStatus`] the builder pushes). No trace, grow
    /// continues.
    ExpectDeleteRejected { target_label: String, sibling_set: bool, message_route: bool, expected_error: String },
    /// A *rejected* fork attempt: grow sends the same POST /fork a positive
    /// `Fork` step would (same payload), records the attempt's response,
    /// and asserts the body contains `expected_error` (the 400 assertion is
    /// a trailing [`TreeStep::ExpectStatus`] the builder pushes). No
    /// conversation is created on rejection; no trace, grow continues.
    ExpectForkRejected { target_label: String, expected_error: String },
    /// A *rejected* chat attempt: grow sends the same POST / a positive
    /// `Chat` step would (same payload), records the attempt's response,
    /// and asserts the body contains `expected_error` (the 400 assertion is
    /// a trailing [`TreeStep::ExpectStatus`] the builder pushes). No
    /// trace, grow continues.
    /// `tools` is the enabled tool set carried in the rejection payload —
    /// the frontend ALWAYS sends the enabled list on a chat POST, so the
    /// rejection attempt mirrors that (plan 0136 I1: the chat-rejected arm
    /// body gains `tools`).
    ExpectChatRejected { target_label: String, message: String, tools: Vec<String>, expected_error: String },
    /// A *rejected* branch attempt: grow sends the same
    /// POST /conversations/{id}/branch a positive `Branch` step would
    /// (same payload), records the attempt's response, and asserts the
    /// body contains `expected_error` (the 400 assertion is a trailing
    /// [`TreeStep::ExpectStatus`] the builder pushes). No trace, grow
    /// continues.
    ExpectBranchRejected { target_label: String, expected_error: String },
    /// A *rejected* branch attempt with a WELL-FORMED run id: grow sends
    /// the same POST /conversations/{id}/branch a positive `Branch` step
    /// would (same payload), with `run_id` namespaced as `r_{target}` —
    /// past the prefix guard, so the post-prefix validations (head lookup,
    /// bvcv up-walk, …) are what must reject — records the attempt's
    /// response and asserts the body contains `expected_error` (the 400
    /// assertion is a trailing [`TreeStep::ExpectStatus`] the builder
    /// pushes). No trace, grow continues.
    ExpectBranchRejectedRun { target_label: String, expected_error: String },
    /// Assert that the immediately preceding op's response carried status
    /// `code` (plan 0134 I1 / D3).
    ///
    /// Evaluated during grow against that op's captured response (see
    /// `Forest::op_response`); on mismatch the test fails with the op
    /// label, the expected and actual status, and the response body.
    /// "The preceding op" is the last executed op step — the root chat, a
    /// `chat`, `branch`, `edit`, `delete`, `fork`, or a *rejected* attempt;
    /// navigation does not count.
    ExpectStatus { code: StatusCode },
    /// Assert that the immediately preceding op's response carried the
    /// value `expected` at RFC 6901 JSON pointer `pointer` (plan 0134 I2
    /// / D2).
    ///
    /// Evaluated during grow against that op's captured response (see
    /// `Forest::op_response`), resolved with the shared pointer helper
    /// `testkit::asserts::resolve_pointer`; on mismatch the test fails
    /// with the op label, the pointer, the expected and actual values,
    /// and the response body. A pointer that does not resolve is itself
    /// a failure (the expected field is absent). "The preceding op" is
    /// the last executed op step — the root chat, a `chat`, `branch`,
    /// `edit`, `delete`, `fork`, or a *rejected* attempt; navigation
    /// does not count.
    ///
    /// Field-VALUE only: structural asserts (length, type) are not field
    /// values and stay hand-rolled in the test.
    ExpectField { pointer: String, expected: Value },
    /// Client-side navigation to a sibling (emitted by `switch_sibling`).
    /// No HTTP call: during grow it updates exactly one entry of the tracked
    /// dense bvcv (the target's parent → the new variant).
    Navigate,
}

/// Declarative conversation tree specification.
///
/// Built via builder methods (`root_user`, `root_assy`, `edit`, `branch`,
/// `chat`, `delete`, `fork`, `continue_with`, `continue_bare`,
/// `continue_off_head`, `continue_multi`, `expect_edit_rejected`,
/// `expect_delete_rejected`, `expect_fork_rejected`, `expect_chat_rejected`,
/// `expect_chat_rejected_with_tools`, `expect_continue_rejected`,
/// `expect_branch_rejected`, `expect_branch_rejected_run`, `pre_seeded_conv`,
/// `switch_sibling`, `view`, `expect_status`, `expect_field`), then
/// grown into a [`BranchCtx`] via [`Forest::grow`].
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
    /// Root messages: [user_node, assistant_node]
    pub root_messages: Vec<TreeNode>,
    /// Ordered steps: branches, chats, edits, deletes, forks, and navigations
    /// interleaved in declaration order.
    pub steps: Vec<TreeStep>,
    /// Application ID for this conversation.
    ///
    /// Mutually exclusive with `link_application` / `bump_application`
    /// (grow-time assert): Mode A pre-creates this conversation's FK link
    /// itself, so a grow-time link of another app (or a link of the same one)
    /// is an authoring error.
    pub application_id: Option<String>,
    /// Grow-time app setup (plan 0134 I7): the id of an EXISTING application
    /// to LINK to the conversation after it is created and BEFORE the root
    /// chat (a staleness scan during the root run then sees the link). The
    /// app must already exist (seed it via `Forest::seed_app` or the free
    /// `testkit::seed_app` first). Mutually exclusive with `application_id`
    /// (Mode A pre-creates its own FK link) and with `root_kind` (Mode B has
    /// no conversation id before the root chat) — the grow-time assert
    /// enforces both.
    pub link_application: Option<String>,
    /// Grow-time app setup (plan 0134 I7): the id of an EXISTING application
    /// to BUMP (PUT with `{"company": "BumpedCo-<app_id>"}`) after the
    /// conversation is created and BEFORE the root chat, so a staleness scan
    /// during the root run sees the bumped revision. When both this and
    /// `link_application` are set, the grow order is link → bump → root chat.
    /// Same mutual exclusions as `link_application`.
    pub bump_application: Option<String>,
    /// The enabled tool NAMES for the conversation-creating (root) chat.
    /// Sent "dense in" on the root chat POST — the frontend ALWAYS sends the
    /// enabled list, empty `[]` when none, so default empty is byte-identical
    /// to the no-tool path. The mock native branch is driven by a
    /// `[MOCK_NATIVE_TOOL]` marker in the conversation's FIRST (root) user
    /// message plus a non-empty enabled set.
    pub root_tools: Vec<String>,
    /// The reasoning-generation toggle (plan 0052) for the conversation-
    /// creating (root) chat: `None` (the default) → the key is OMITTED from
    /// the root chat POST (the backend applies its documented default `true`);
    /// `Some(b)` → the key is sent explicitly. The knob controls GENERATION
    /// only (the testkit's seam for the `[MOCK_REASONING]` mock hook) —
    /// persistence and re-feed are unconditional.
    pub root_generate_reasoning: Option<bool>,
    /// The conversation `kind` (plan 0046 D3 / 0089 rework) for the
    /// conversation-creating (root) chat: `None` (the default) → the testkit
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
    /// Pre-seeded root mode (plan 0136 I1): the id of a pre-seeded
    /// childless-U conversation this spec ADOPTS instead of running the
    /// conversation-creating root chat. The test that seeded the
    /// conversation (via `testkit::seed_conversation` + `seed_childless_u`)
    /// owns the row and its cleanup (`ConvGuard`); grow GETs the
    /// conversation, validates the expected shape (a childless `U`,
    /// optionally followed by the synthetic run-boundary notice `N`
    /// (run_id NULL)), registers
    /// `$root_user` (and `$root_notice` when the N is present), mirrors the
    /// structure, and syncs the tracked dense bvcv from the GET — no HTTP
    /// edit op fires, so no op label is minted. Mutually exclusive with the
    /// root-chat surface (non-empty `root_messages`, `application_id`,
    /// `root_kind`, `link_application`, `bump_application`, non-empty
    /// `root_tools`, `root_generate_reasoning`) — the grow-time assert
    /// enforces it.
    pub pre_seeded_conv: Option<String>,
    /// Captured navigation operations from switch_sibling calls during spec
    /// construction. Replayed during grow() to rebuild navigation state incrementally.
    pub navigation_ops: Vec<NavOp>,
}

impl TreeSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            root_messages: Vec::new(),
            steps: Vec::new(),
            application_id: None,
            // Grow-time app setup — None (no grow-time link/bump) by default.
            link_application: None,
            bump_application: None,
            // Enabled tool set for the root chat — empty (no tools) by default.
            root_tools: Vec::new(),
            // Reasoning toggle for the root chat — omitted (backend default).
            root_generate_reasoning: None,
            // Conversation kind — None means the schema default 'chat'.
            root_kind: None,
            // Pre-seeded root mode — None means the spec runs its own root chat.
            pre_seeded_conv: None,
            // Captured navigation operations — empty until switch_sibling is called.
            navigation_ops: Vec::new(),
        }
    }

    /// Set the application ID for this conversation.
    pub fn application_id(mut self, id: impl Into<String>) -> Self {
        self.application_id = Some(id.into());
        self
    }

    /// Link an EXISTING application to the conversation this spec grows,
    /// after conversation creation and BEFORE the root chat — so a staleness
    /// scan during the root run sees the link (plan 0134 I7). The app must
    /// already exist (`Forest::seed_app` or the free `testkit::seed_app`).
    /// Incompatible with `application_id` (Mode A pre-creates its own FK
    /// link) and with `root_kind` (no conversation id exists before the root
    /// chat) — the grow-time assert enforces both.
    ///
    /// `#[allow(dead_code)]`: planned surface for a later plan 0134
    /// increment — no test uses it yet, and the test crate compiles
    /// with `-D warnings`.
    #[allow(dead_code)]
    pub fn link_application(mut self, app_id: impl Into<String>) -> Self {
        self.link_application = Some(app_id.into());
        self
    }

    /// Bump an EXISTING application (PUT with
    /// `{"company": "BumpedCo-<app_id>"}`) after the conversation this spec
    /// grows is created and BEFORE the root chat, so a staleness scan during
    /// the root run sees the bumped revision (plan 0134 I7). When combined
    /// with [`Self::link_application`], the grow order is link → bump → root
    /// chat. Same mutual exclusions as [`Self::link_application`].
    ///
    /// `#[allow(dead_code)]`: planned surface for a later plan 0134
    /// increment — no test uses it yet, and the test crate compiles
    /// with `-D warnings`.
    #[allow(dead_code)]
    pub fn bump_application(mut self, app_id: impl Into<String>) -> Self {
        self.bump_application = Some(app_id.into());
        self
    }

    /// Set the enabled tool NAMES for the conversation-creating (root) chat.
    ///
    /// Mirrors the frontend's global enabled set, which is ALWAYS sent on a
    /// chat request (empty list when none). Passing an empty iterator is
    /// equivalent to omitting it (byte-identical observable behavior). The
    /// mock provider's native tool-calling branch fires when the conversation's
    /// FIRST (root) user message contains `[MOCK_NATIVE_TOOL]` AND the enabled
    /// set is non-empty — so this is the testkit's seam for exercising the
    /// native tool loop (plan 0041).
    ///
    /// For a PAUSED root run (plan 0136 I1): the root user message carries
    /// the mock continuation marker (`testkit::mock::ask_calibration`) AND
    /// this enabled set includes `ask_calibration` — the conversation-
    /// creating root run pauses at a resumable C-leaf, resumed via the
    /// `continue_*` builders (see [`Self::root_user`]).
    pub fn root_tools(mut self, tools: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.root_tools = tools.into_iter().map(|t| t.into()).collect();
        self
    }

    /// Set the reasoning-generation toggle (plan 0052) for the
    /// conversation-creating (root) chat. `Some(b)` sends the key explicitly
    /// on the root chat POST; `None` (the default) omits it — the backend
    /// applies its documented default `true`.
    pub fn root_generate_reasoning(mut self, enabled: bool) -> Self {
        self.root_generate_reasoning = Some(enabled);
        self
    }

    /// Set the conversation `kind` (plan 0046 D3 / 0089 rework) for the
    /// conversation the spec creates. `Some(k)` routes the root POST through
    /// the PUBLIC creation flow: the testkit does NOT pre-create the row,
    /// omits `conversation_id`, and sends `kind: k` so the backend's creation
    /// path assigns it (persisting the kind, and for `k == 'insight'` the
    /// kind-notice row between the root user and the first assistant head).
    /// The default `None` keeps the historical behavior — the testkit
    /// pre-creates the row (schema default `'chat'`) and the root POST takes
    /// the EXISTING-conversation path. Mirrors the frontend's Insights
    /// launcher (`kind: "insight"`); no public API is bypassed — the root
    /// message is still created through the public chat POST. The backend
    /// rejects any value other than 'chat'/'insight' with a 400 naming both
    /// literals. Mutually exclusive with `application_id` (see the field doc).
    pub fn root_kind(mut self, kind: impl Into<String>) -> Self {
        self.root_kind = Some(kind.into());
        self
    }

    /// Adopt a pre-seeded childless-U conversation as this spec's root
    /// instead of running the conversation-creating root chat (plan 0136
    /// I1, pre-seeded root mode). `id` is the conversation id a test
    /// created via `testkit::seed_conversation` (+ `seed_childless_u` for
    /// the U row); the test owns the row's cleanup (`ConvGuard`). During
    /// grow the testkit GETs the conversation, validates the shape
    /// (a childless `U`, optionally followed by the synthetic run-boundary
    /// notice `N` (run_id NULL)), registers `$root_user` (and
    /// `$root_notice` for the N), mirrors
    /// the structure, and syncs the tracked dense bvcv from the GET — no
    /// HTTP edit op fires, so the first OP label belongs to the spec's
    /// first step. Mutually exclusive with the root-chat surface
    /// (non-empty `root_messages`, `application_id`, `root_kind`,
    /// `link_application`, `bump_application`, non-empty `root_tools`,
    /// `root_generate_reasoning`) — the grow-time assert enforces it.
    ///
    pub fn pre_seeded_conv(mut self, id: impl Into<String>) -> Self {
        self.pre_seeded_conv = Some(id.into());
        self
    }

    // ── Spec lifecycle ─────────────────────────────────────────────────

    /// Edit the content of the node labeled `label` (replayed as a public-API
    /// PUT during grow).
    ///
    /// `label` must reference a node created by an earlier spec step (e.g.
    /// `"$root_user"`). The target must be on the active (viewed) path at
    /// that point — grow panics pre-HTTP otherwise; navigate with
    /// `.switch_sibling` first if it is not.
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
    ///   subtree. The route is chosen by the target's role (plan 0050): a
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
    /// - [`DeleteMode::Message`] (plan 0136 I3) — delete the SINGLE target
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
    /// during grow).
    ///
    /// The forking point must be on the viewed path (not necessarily the
    /// leaf) — else the backend 400s. The forked conversation is a linear
    /// clone of root→forking point with fresh UUIDs (all variant 1) whose
    /// dense bvcv is the clone's all-1s map (every clone node except the
    /// last → 1), and is registered under `name` for assertions; grow
    /// continues against the original conversation (the fork persists the
    /// sent dense bvcv onto the source).
    pub fn fork(mut self, label: impl Into<String>, name: impl Into<String>) -> Self {
        self.steps
            .push(TreeStep::Fork { target_label: require_label_prefix(&label.into()).to_string(), name: name.into() });
        self
    }

    /// Record a *rejected* edit attempt on the node labeled `label`.
    ///
    /// During grow the testkit sends the exact PUT a positive `.edit` step
    /// would (same bvcv payload), records the attempt's response, and
    /// asserts the body contains `expected_error`. The attempt is what a
    /// frontend user could make (visibility-gated, like `.delete`) but it
    /// leaves no trace: no bvcv sync, no restructure, no refetch, no label
    /// registration — grow continues against the unchanged tree.
    ///
    /// Sugar (plan 0134 I1): this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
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

    /// Record a *rejected* delete attempt on the node labeled `label` with
    /// the given [`DeleteMode`] semantics.
    ///
    /// During grow the testkit sends the exact DELETE a positive `.delete`
    /// step would (same bvcv payload, `delete_sibling_set` field included),
    /// records the attempt's response, and asserts the body contains
    /// `expected_error`. No trace; grow continues.
    ///
    /// Sugar (plan 0134 I1): this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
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

    /// Record a *rejected* fork attempt at the node labeled `label`.
    ///
    /// During grow the testkit sends the exact POST /fork a positive `.fork`
    /// step would (same bvcv payload), records the attempt's response, and
    /// asserts the body contains `expected_error`. No conversation is
    /// created on rejection; no trace; grow continues.
    ///
    /// Sugar (plan 0134 I1): this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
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
    /// Sugar (plan 0134 I1): this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
    /// Sends the rejection payload with an empty enabled tool set (the
    /// no-tools path — the backend treats `[]` and absent identically).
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

    /// Record a *rejected* chat attempt carrying an explicit enabled tool
    /// set (plan 0136 I1): the rejection payload is the exact POST / a
    /// positive `.chat` step would send, `tools` included. During grow the
    /// testkit records the attempt's response and asserts the body contains
    /// `expected_error`; no trace; grow continues.
    ///
    /// Sugar (as with [`Self::expect_chat_rejected`]): this builder pushes
    /// the rejected op step plus a trailing `expect_status(BAD_REQUEST)`.
    ///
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

    /// Record a *rejected* branch attempt on the node labeled `label`.
    ///
    /// During grow the testkit sends the exact POST /conversations/{id}/branch
    /// a positive `.branch` step would (same bvcv payload), records the
    /// attempt's response, and asserts the body contains
    /// `expected_error`. The attempt leaves no trace: no bvcv sync, no
    /// label registration, no tree add — grow continues against the
    /// unchanged tree.
    ///
    /// Sugar (plan 0134 I1): this builder pushes the rejected op step plus
    /// a trailing `expect_status(BAD_REQUEST)` — the 400 assertion is made
    /// by that step, the rejected arm itself checks only the error
    /// substring.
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
    /// `expected_error`. The attempt leaves no trace: no bvcv sync, no
    /// label registration, no tree add — grow continues against the
    /// unchanged tree.
    ///
    /// Sugar (plan 0134 I1): this builder pushes the rejected op step plus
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

    /// Resume a STARTED run with a single continuation answer (form A, N=1)
    /// via `POST /continue` (plan 0136 I1). `run_id` is the run head — a
    /// `$`-label (e.g. `$root_assistant`, resolved to `r_{db_id}` at grow
    /// time) or a raw run id (`r_{head}`) used verbatim; `answer` is the
    /// tool-result for the run's pending continuation `tool_use`; `tools` is
    /// the offered tool set and MUST include the run's continuation tool
    /// (e.g. `ask_calibration`) for the answer to be accepted. Targets this
    /// tree's own conversation.
    ///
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

    /// Resume a STARTED run with NO answers (bare continue) via
    /// `POST /continue` (plan 0136 I1): the crash-resume / truncated-leaf
    /// resume / next-LLM-round case. `run_id` is the run head — a `$`-label
    /// (e.g. `$root_assistant`, resolved to `r_{db_id}` at grow time) or a
    /// raw run id (`r_{head}`) used verbatim; `tools` is the offered tool
    /// set — the crash-resume wire carries the run's tool set (no answers
    /// are possible: the run has a pending tool to execute or a next LLM
    /// round to do), so pass the run's tools (e.g. `["query_sql"]`); `vec![]`
    /// only when the run genuinely offers none. Targets this tree's own
    /// conversation.
    ///
    /// `#[allow(dead_code)]`: plan 0136 I3 surface — no test uses it yet
    /// (I3-B consumes it), and the test crate compiles with `-D warnings`.
    #[allow(dead_code)]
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
    /// (plan 0136 I1, form B): `run_id` is absent (the key is OMITTED from
    /// the payload — wire-faithful), so the backend starts a run off the
    /// viewed leaf (a childless U or a run_id-less notice). `tools` is the
    /// offered tool set for the NEW run — the pause-aware pre-seeded-root
    /// case (a spec that adopted a pre-seeded childless-U conversation whose
    /// U carries the mock continuation marker, combined with
    /// `tools = ["ask_calibration"]`) starts a run that pauses at a
    /// resumable C-leaf. No answers are possible (the run has not started).
    /// Targets this tree's own conversation.
    ///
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

    /// Resume a STARTED run carrying N continuation answers in ONE continue
    /// (plan 0136 I1, the batched-calibration case). `run_id` is the run head
    /// — a `$`-label (e.g. `$root_assistant`, resolved to `r_{db_id}` at grow
    /// time) or a raw run id (`r_{head}`) used verbatim; `answers` is the N
    /// tool-results; `tools` MUST include the run's continuation tool.
    /// Targets this tree's own conversation.
    ///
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

    /// Mid-run application mutation (plan 0136 I2): bump the application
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

    /// Mid-run application mutation (plan 0136 I2): delete the application
    /// `app_id` via `DELETE /applications/{app_id}` (asserts 200 and
    /// `/status == "deleted"`). `app_id` is a CONCRETE UUID — the app is
    /// seeded by the test via the `testkit::seed_app` free fn (not a tree
    /// node). The step interleaves between chat/continue steps in
    /// declaration order; the response is captured under the op auto-label
    /// `app_del_{k}` (assert on it via `Forest::op_response`). No bvcv sync,
    /// no tree-state update.
    ///
    /// `#[allow(dead_code)]`: plan 0136 I2 Batch A surface — unconsumed by
    /// this plan (plan 0135 I1 consumes it); no test uses it yet, and the
    /// test crate compiles with `-D warnings`.
    #[allow(dead_code)]
    pub fn delete_app(mut self, app_id: impl Into<String>) -> Self {
        self.steps.push(TreeStep::DeleteApp { app_id: app_id.into() });
        self
    }

    /// Record a *rejected* `POST /continue` attempt (plan 0136 I1).
    ///
    /// `run_id` is the raw run id — including malformed literals
    /// (`"bad_id"`) and cross-conversation ids (a run head that lives in a
    /// DIFFERENT conversation), the `continue_rejection_set` d1–d3 cases — or
    /// a `$`-label naming a same-conv run head (resolved to `r_{db_id}` at
    /// grow time), the d5–d6 cases.
    /// `conv: None` names this tree's own conversation in the URL; `Some(..)`
    /// names a different conversation (the d3 cross-conv case). `tools` is
    /// carried in the payload for wire fidelity (the d5/d6 answers-validation
    /// cases need the continuation tool present to reach their error). During
    /// grow the testkit sends the request via a raw POST, records the response
    /// under the op label, and asserts the body contains `expected_error`; the
    /// attempt leaves no trace.
    ///
    /// Unlike the `expect_*_rejected` builders (which hard-append
    /// `expect_status(BAD_REQUEST)`), this one appends
    /// `expect_status(expected_status)` — the continue endpoint rejects with
    /// either 400 (validation) or 404 (head not found / cross-conversation),
    /// so the expected status is a parameter.
    ///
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

    /// Rejection-arm `continue` that CARRIES `answers` (plan 0136 I1 B1) — the
    /// `d6` case: an answer whose `tool_use_id` does not match a pending
    /// continuation tool_use is rejected 400
    /// (`answers[0].tool_use_id {id} does not match a pending continuation
    /// tool_use (pending: {ids})`). The grow arm sends the `answers` on the
    /// rejection POST (run.rs:806,815-844) and records the body under the op
    /// label, so the full dynamic error is checkable post-grow via
    /// `op_response`. Unlike [`Self::expect_continue_rejected`] (no answers),
    /// this one passes `answers` through to the payload.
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
    /// `code` (plan 0134 I1 / D3).
    ///
    /// "The preceding op" is the last executed op step — the root chat, a
    /// `chat`, `branch`, `edit`, `delete`, `fork`, or a *rejected* attempt
    /// (`expect_*_rejected`). Navigation (`switch_sibling`) is not an op
    /// and does not count. Evaluated during `grow()` against the op's
    /// captured response; on mismatch the test fails with the op label,
    /// the expected and actual status, and the response body.
    pub fn expect_status(mut self, code: StatusCode) -> Self {
        self.steps.push(TreeStep::ExpectStatus { code });
        self
    }

    /// Assert that the immediately preceding op's response carried the
    /// value `expected` at RFC 6901 JSON pointer `pointer` (plan 0134 I2
    /// / D2).
    ///
    /// "The preceding op" is the last executed op step — the root chat, a
    /// `chat`, `branch`, `edit`, `delete`, `fork`, or a *rejected* attempt
    /// (`expect_*_rejected`). Navigation (`switch_sibling`) is not an op
    /// and does not count. Evaluated during `grow()` against the op's
    /// captured response; on mismatch the test fails with the op label,
    /// the pointer, the expected and actual values, and the response body.
    ///
    /// Pointer convention: RFC 6901 JSON pointer (root `""`, arrays by
    /// numeric index — `/bags/0/name`; `~0`/`~1` escapes). Field-VALUE
    /// only: structural asserts (length/type) stay hand-rolled.
    // Public testkit surface (plan 0134 I2 / D2) consumed by later plan
    // 0134 increments — no test uses it yet, and the test crate compiles
    // with `-D warnings`.
    #[allow(dead_code)]
    pub fn expect_field(mut self, pointer: &str, expected: Value) -> Self {
        self.steps.push(TreeStep::ExpectField { pointer: pointer.to_string(), expected });
        self
    }

    /// Set the root user message.
    ///
    /// Auto-registers the label `"$root_user"` when the tree is grown.
    ///
    /// Pause-aware root chat (plan 0136 I1) is expressible via the existing
    /// DSL — there is no dedicated surface: a root user message carrying the
    /// mock continuation marker (`testkit::mock::ask_calibration`) combined
    /// with a non-empty `.root_tools` set that includes `ask_calibration`
    /// makes the conversation-creating root run PAUSE at a resumable C-leaf
    /// (a legal paused state — the run carries no terminal A). The paused
    /// run's `run_id` is `r_{head}` (the head node's id, namespaced) and is
    /// resumed via the `continue_*` builders.
    pub fn root_user(mut self, content: impl Into<String>) -> Self {
        let content = content.into();
        require_content_not_label(&content);
        self.root_messages.push(TreeNode::User { content, label: None });
        self
    }

    /// Set the root assistant message.
    ///
    /// Auto-registers the label `"$root_assistant"` when the tree is grown.
    pub fn root_assy(mut self, content: impl Into<String>) -> Self {
        let content = content.into();
        require_content_not_label(&content);
        self.root_messages.push(TreeNode::Assy { content, label: None });
        self
    }

    /// Add a branch off the node labeled `op.target`.
    ///
    /// A branch declares exactly ONE assistant sibling of the target
    /// (the branch API creates only an assistant message, not a user+assy
    /// pair). `op.assy` names the new assistant node for later steps —
    /// pass `""` to auto-label it at grow time (`{target}_branch_{n}`,
    /// where `n` is this target's 0-based branch count — distinct per
    /// branch from the same target). Multiple separate `.branch()` calls
    /// with the same target (with a `switch_sibling()` between them to
    /// re-view the target) produce siblings.
    pub fn branch(mut self, op: BranchOp<'_>) -> Self {
        // The new assistant node's content is a RESPONSE artifact, not a spec
        // declaration: the branch endpoint re-derives a fresh run via the LLM
        // (there is no `content` field in the branch body anymore), so the
        // declared value would be a dead wire. The mirror node therefore
        // carries a placeholder here; the actual content is sourced from the
        // backend's `BranchResponse` at grow time — consistent with chat,
        // whose assistant content is likewise response-sourced, never declared.
        let node = TreeNode::Assy {
            content: String::new(),
            label: if op.assy.is_empty() { None } else { Some(require_label_prefix(op.assy).to_string()) },
        };
        let resolved_target = require_label_prefix(op.target).to_string();
        self.steps.push(TreeStep::Branch {
            target_label: resolved_target,
            nodes: vec![node],
            // The enabled tool set offered to the NEW run (plan 0050).
            tools: op.tools.clone(),
        });
        self
    }

    /// Send a chat message rooted at the node labeled `op.target`.
    ///
    /// Useful for testing navigation divergence: the caller sets
    /// `branch_viewed_child_variant` to a stale sibling, then calls `.chat()`
    /// with the *intended* target.
    /// Without the `parent_id` fix the message will go to the wrong parent.
    ///
    /// `op.user` names the created user message (for later `.edit()` lookup)
    /// and `op.assy` names the assistant auto-reply (for later `.branch()`
    /// lookup); pass `""` for either to auto-label at grow time
    /// (`{target}_chat_{n}_user` / `{target}_chat_{n}_assy`).
    pub fn chat(mut self, op: ChatOp<'_>) -> Self {
        require_content_not_label(op.message);
        let ctx = ChatCtx {
            message: op.message.to_string(),
            user_label: if op.user.is_empty() { None } else { Some(require_label_prefix(op.user).to_string()) },
            assy_label: if op.assy.is_empty() { None } else { Some(require_label_prefix(op.assy).to_string()) },
            // Always sent (empty `[]` when none) — mirrors the frontend's
            // global enabled set, which is dense-in on every chat request.
            tools: op.tools.clone(),
        };
        let resolved_target = require_label_prefix(op.target).to_string();
        self.steps.push(TreeStep::Chat { target_label: resolved_target, ctx });
        self
    }

    /// Clone the spec with a new name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    // ── Navigation ─────────────────────────────────────────────────────

    /// Navigate to a sibling at the given variant index.
    ///
    /// `message_label` names a member of a sibling group (the message whose
    /// visibility you are toggling); its parent is the branching point.
    /// `variant` is the 1-indexed sibling to view within that group.
    ///
    /// Captures a `NavOp` for replay during [`ForestGrow::grow`], which sets
    /// `bvcv[parent] = variant`. Navigation state only — does not touch the
    /// structural [`CreatedTree`] and, per P1, is never written to the DB.
    ///
    /// Returns `Self` (by value) for chaining.
    ///
    /// Panics at spec time only if `message_label` lacks the `$` prefix
    /// ([`require_label_prefix`]); the visibility and variant gates run at
    /// replay time in `grow()`.
    pub fn switch_sibling(mut self, message_label: impl Into<String>, variant: i64) -> Self {
        let target = require_label_prefix(&message_label.into()).to_string();

        // Capture this navigation operation for replay during grow(). The bvcv key
        // (parent of the target) is derived at replay from the live CreatedTree.
        self.navigation_ops.push(NavOp { target, variant });

        // Emit Navigate step so grow() can process visibility gate.
        self.steps.push(TreeStep::Navigate);

        self
    }
}

/// Context for a chat step: labeled user message + labeled auto-reply.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ChatCtx {
    pub message: String,
    pub user_label: Option<String>,
    pub assy_label: Option<String>,
    /// Enabled tool names sent with the chat request (always sent, `[]` when
    /// none — mirrors the frontend's global enabled set).
    pub tools: Vec<String>,
}

// ── Unit tests ─────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::BranchCtx;

    /// A duplicate label must FAIL LOUDLY (naming the colliding label and
    /// both node ids) rather than silently overwriting the first mapping —
    /// the pre-G2 behavior let a colliding auto-label clobber the first
    /// branch's node id (plan 0072 G2).
    #[test]
    #[should_panic(expected = "is already registered to node id")]
    fn register_panics_on_duplicate_label() {
        let mut ctx = BranchCtx::new("conv-1".to_string());
        ctx.register("$node", "uuid-1");
        ctx.register("$node", "uuid-2");
    }

    /// The same node id under a second label would corrupt the id→label
    /// reverse index — loud failure, no silent overwrite.
    #[test]
    #[should_panic(expected = "is already registered under label")]
    fn register_panics_on_duplicate_id() {
        let mut ctx = BranchCtx::new("conv-1".to_string());
        ctx.register("$first", "uuid-1");
        ctx.register("$second", "uuid-1");
    }

    /// Distinct labels with distinct ids register cleanly (the normal path).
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
