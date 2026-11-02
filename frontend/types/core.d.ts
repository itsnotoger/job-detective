/**
 * core.d.ts — shared core data model (state.js, config.js, app.js).
 *
 * The canonical message/content types and the shared `window.state` shape.
 * Pulled into the program by `global.d.ts` via a triple-slash reference; all
 * declarations live in the global program scope and are order-independent.
 */

/** Model from backend /models endpoint */
interface JDModel {
	id: string;
	name: string;
}

/**
 * Tool from the backend /tools endpoint (the canonical registry, plan 0041
 * Phase 3). Mirrors the backend's `ToolSpec` — name + description + the
 * JSON-schema `input_schema` object (the same shape `call_llm` embeds in the
 * per-provider `tools` array), plus `continues` (plan 0099 D6): whether the
 * tool is a continuation tool (its `tool_use` pauses the run awaiting a
 * user-supplied answer, resumed via `/continue`), and `records_calibration`
 * (plan 0048 D3): whether the `continue` path records a durable calibration
 * Q&A row when the tool's answer is processed.
 */
interface JDTool {
	name: string;
	description: string;
	input_schema: Record<string, unknown>;
	/** True when this tool is a continuation tool (plan 0099 D6). */
	continues: boolean;
	/** True when the continue path records a calibration Q&A row when this tool's answer is processed (plan 0048 D3). */
	records_calibration: boolean;
}

/**
 * A bag of related tools (plan 0047) — the frontend's per-category toggle
 * unit. `name` + `description` are user-facing (the bag identity never
 * appears in the provider-facing `JDTool` — D1); `tools` are the bag's
 * member specs in registry order. Mirrors the backend's `ToolBagSpec`
 * (the `GET /tools` bag tree, D2).
 */
interface JDToolBag {
	name: string;
	description: string;
	tools: Array<JDTool>;
}

/** Backend config injected by .jd-config.js */
interface JDConfig {
	port: number;
}

/**
 * Status of a per-view backend request lifecycle (0034). Held in a per-view
 * state slot so a view switch never loses state: `pending` keeps spinning,
 * `done`/`error` render on return, and the in-flight request is never cancelled.
 */
type JDViewStatus = "idle" | "pending" | "done" | "error";

/** Mutable shared state object assigned to window.state */
interface JDState {
	models: Array<JDModel>;
	activePath: Array<[string, number]>;
	messageById: Record<string, JDMessage>;
	childrenByParent: Map<string, Array<JDMessage>>;
	bvcv: JDBvcv;
	/**
	 * The message ids the LAST view call just marked seen (plan 0124 Inc 2):
	 * from the open conversation's GET detail `just_seen` (the viewed-path
	 * nodes unseen before that GET's same-transaction seen-mark, in path
	 * order) and from the navigation PUT /view response's `just_seen`. The
	 * S3 just-revealed border renders from this via `justSeenCardIds` (NEW
	 * ASSISTANT CONTENT only, re-scoped by 0124 Inc 4) and lasts for the
	 * current view only — a re-render re-derives from the latest response
	 * (an unchanged-path re-sync returns an empty `just_seen`), and a
	 * navigation clears it (the new view's `just_seen` arrives with the
	 * debounced PUT). Cleared on a conversation reset.
	 */
	justSeenNodeIds: string[];
	/**
	 * Stale-child tracking (per-view session state, never synced to the
	 * backend): edited non-leaf user message id → the max variant among its
	 * children at edit time. Assistant children at or below that variant are
	 * stale (written to the old text); later Branch variants (higher) are
	 * fresh. Cleared on any conversation (re)fetch.
	 */
	staleChildren: Record<string, number>;
	sidebarVisible: { value: boolean };
	/**
	 * Per-conversation GENERATION in-flight set (plan 0111 D2, NARROWED by
	 * plan 0126 to generation-starting ops, FORK REMOVED by plan 0113 R6):
	 * convId → true while a generation (send / continue / branch) for that
	 * conversation is running. Fork is a pure write op (the backend never
	 * registers a generation for it) — it sets inflightOps only. Replaces the
	 * old global `isSending` — generations belong to conversations, not the
	 * viewport, so two conversations can generate in parallel. Gate sites
	 * check the CURRENT conversation (the #current-conversation-id input);
	 * set/clear sites key on the conversation CAPTURED at the op's start.
	 * SOLE deleter: the OWNING op's finally (plan 0113 R1 — the terminal no
	 * longer deletes it; a reload-resume terminal never set the bit).
	 * Non-generation ops (edit / delete / fork) set inflightOps only.
	 */
	inflightGenerations: Record<string, true>;
	/**
	 * Per-conversation write-OP in-flight set (plan 0126, split from
	 * inflightGenerations): convId → true while ANY write op (send / continue
	 * / branch / fork / edit / delete) for that conversation is running. Pure
	 * concurrency control — the per-op guards + the Send-button disable read
	 * it; nothing generation-shaped reads it (the ellipsis gate, the
	 * Send→Stop morph, and the stream-ownership checks read
	 * inflightGenerations).
	 */
	inflightOps: Record<string, true>;
	/**
	 * The SERVER's per-conversation active-generation set (plan 0111 Inc 4,
	 * D6/D7): convId → true, sourced from the `GET /generations` status poll.
	 * Survives a reload (a generation outlives a client disconnect). OR-ed with
	 * `inflightGenerations` in `isConversationGenerating`. Owners (plan 0113
	 * R1/R7): the poll's wholesale replace (no merge), the terminal's
	 * AUTHORITATIVE delete (the stream's terminal line IS the end signal), and
	 * the sync seed (a syncConversation seeds it from its OWN response's
	 * active_generation_seq, before its render). Op finallys NEVER delete it.
	 */
	activeGenerations: Record<string, boolean>;
	/**
	 * The in-progress generation's RUN IDENTITY (plan 0131 DD1): convId → the
	 * generating run's runId. Set at the op's adoption (branch: the
	 * provisional node; chat / continue: the first relayed row carrying a run
	 * id — the head at promotion) and re-seeded by the attach-replay after a
	 * reload (the ring's message / node-carrying status lines). The runId is
	 * stable across promotion (the backend reuses the node id at
	 * persist_head). Sole reader: reapplyInProgressEllipsis (the run
	 * discriminator — WHICH run is generating, not just whether the
	 * conversation is). Deleters (plan 0113 R1 discipline): the generation
	 * terminal and the owning op's finally (disjoint paths — reload-resume
	 * vs in-session); the poll never touches it.
	 */
	activeGenerationRun: Record<string, { runId: string }>;
	/**
	 * The single view-attached relay stream (plan 0111 Inc 4, D7). Follows the
	 * viewport: set on attach, dropped on navigation away / a fresh attach / a
	 * terminal. null when none attached; see JDActiveStream.
	 */
	activeStream: JDActiveStream | null;
	/**
	 * The conversation the in-flight guard bubble (plan 0111 D3) refers to —
	 * at most one such bubble exists; null when none is shown. The bubble's
	 * lifetime is the OPS BIT's (plan 0113 R1): cleared where the ops bit is
	 * deleted — every op finally (clearInflightGuard).
	 */
	guardBubbleFor: string | null;
	isFetchingConversation: { value: boolean };
	/** Data explorer view request lifecycle (0034); see JDDataExplorerState. */
	dataExplorer: JDDataExplorerState;
	/** Applications view lifecycle (0035); see JDApplicationsState. */
	applications: JDApplicationsState;
	/** User background page (0042 Inc 6; 0048 inc 2 D8); see JDBackgroundState. */
	background: JDBackgroundState;
	/**
	 * Calibration questions subpage (0036; 0048 inc 2 D7/D8): the global Q&A
	 * library, an in-view pane of the user background page (no sidebar entry);
	 * see JDQuestionsState.
	 */
	calibrationQuestions: JDQuestionsState;
	/**
	 * The open conversation's linked job ids (0044 m2m, from the
	 * authoritative GET /conversations/:id/applications); empty when
	 * unlinked / no conversation open. M:N — a conversation can link several
	 * jobs (the common case is one, linked at creation).
	 */
	currentConversationApplicationIds: string[];
	/**
	 * The conversation LIST (`GET /conversations`), held in shared state so the
	 * sidebar renders from it and the Insights view filters it client-side on
	 * `kind` (plan 0046 D4). Replaced wholesale on every fetchConversations.
	 */
	conversations: Array<JDConversationListItem>;
	/**
	 * The kind to tag the NEXT created conversation with (plan 0046 D3): set by
	 * the Insights launcher (`'insight'`), consumed (cleared) by the creation
	 * POST in sendMessage. Absent → the backend defaults to `'chat'`.
	 */
	pendingConversationKind?: JDConversationKind;
	/**
	 * The tool registry (GET /tools) — the bag tree (plan 0047 D2): one
	 * entry per bag, tools in-bag in registry order (flattened order
	 * deterministic). The top-bar renders one checkbox per bag.
	 */
	toolBags: Array<JDToolBag>;
	/**
	 * The globally enabled tool NAMES (plan 0041 Phase 3), managed by the
	 * top-bar bag toggle (plan 0047 D6; initialized to ALL tools on load,
	 * default-on). Sent dense-in as `tools` on every POST /; an empty set
	 * offers the model no tools.
	 */
	enabledTools: Array<string>;
	/**
	 * Whether the model may GENERATE reasoning on the next turn (plan 0052),
	 * managed by the top-bar toggle. Sent dense-in as `generate_reasoning`
	 * on POST / and branch bodies. Controls generation only — reasoning
	 * blocks are persisted and re-fed regardless of this flag.
	 */
	generateReasoning: boolean;
	/**
	 * Developer mode (plan 0043): when true, synthetic staleness notices are
	 * rendered fully (preamble + raw @@jd-app marker lines); when false they
	 * are hidden. Mirrors the generateReasoning toggle.
	 */
	developerMode: boolean;
}

/**
 * Canonical content block (plan 0041 keystone) — mirrors the backend's
 * `ContentBlock` wire shape (serde tag `type`, snake_case). A message's
 * `content` is ALWAYS an array of these; `content_type` names the node's kind.
 */
type JDContentBlock =
	| { type: "text"; text: string }
	| {
			type: "tool_use";
			id: string;
			name: string;
			input: Record<string, unknown>;
	  }
	| {
			type: "tool_result";
			tool_use_id: string;
			content: string;
			is_error: boolean;
	  }
	| {
			type: "reasoning";
			text: string;
			/** Provider signature (plan 0052); null on the OpenAI path. */
			signature: string | null;
	  };

/**
 * Message role (plan 0050: specific roles). The role alone identifies the
 * node kind — compound role+content_type checks are redundant: `user` ⟺ the
 * U (user text) node, `assistant` ⟺ the final A (assistant text) node,
 * `tool_use`/`tool_result` ⟺ the run-internal C/R nodes (activity entries —
 * never cards), `synthetic` ⟺ a backend-injected staleness notice, with two
 * placements (both at run span index 1 — child of the run's U node, parent
 * of the run head): a CHAT-flow notice (0081 follow-up) — NOT a run member
 * (run_id NULL), a standalone amber block BETWEEN the user card and the
 * assistant card, rendered by `appendNotice` — or a BRANCH-flow notice
 * (plan 0078 B) — a RUN MEMBER (it carries the run's run_id, plan 0078 F4),
 * rendered by `appendTurn` INSIDE the assistant card as its first member
 * (plan 0078 F2). Both are fully visible (preamble + raw @@jd-app marker
 * lines) in developer mode, hidden in normal mode (no DOM emitted). Never a
 * card: no chrome, no actions (the backend does not let you
 * edit/branch/delete it).
 */
type JDRole = "user" | "assistant" | "tool_use" | "tool_result" | "synthetic";

/** Message shape stored in messageById */
interface JDMessage {
	id: string;
	role: JDRole;
	/** Decoded canonical content-block array (plan 0041 Phase 3). */
	content: JDContentBlock[];
	/** Node kind: "text" | "tool_use" | "tool_result". */
	content_type: string;
	/**
	 * The run this node belongs to: `'r_'` + the head's id (plan 0050).
	 * `null` for U nodes and for chat-flow staleness notices (0081 follow-up:
	 * a separate run-boundary node, run_id NULL); a branch-flow staleness
	 * notice is a RUN MEMBER and carries the run's run_id (plan 0078 F4). The
	 * run is the card's identity — the badge, the
	 * ◀▶ arrows, and the delete endpoint all address it via this — and run
	 * membership is keyed on this (never on structural inference).
	 */
	run_id: string | null;
	/**
	 * Raw provider stop/finish reason (plan 0099 D13), carried through the
	 * wire→internal mapping (messageFromWireRow): non-null on assistant rows
	 * (the run's A / truncated-A leaf), null on every other role. `max_tokens`
	 * (Anthropic) / `length` (OpenAI) mark a token-limit-truncated (resumable)
	 * turn; every other reason is terminal. `null` stays `null` — no fallback.
	 */
	stop_reason: string | null;
	variant: number;
	parent_id: string | null;
	/**
	 * The backend's provisional flag (plan 0123 Inc 4, Option B): `true` while
	 * this node is an in-flight BRANCH generation's run-start placeholder —
	 * persisted with final identity (id, run_id, parent, variant, role,
	 * content) but NO final content yet (the promotion rewrites role/content/
	 * stop_reason and clears the flag). The frontend's chrome for a
	 * provisional node (re-review fix): the variant switcher (◀/▶) and the
	 * Delete action stay (sibling navigation must work during the provisional
	 * window; delete is the escape hatch — backend-legal on a provisional
	 * row, mid-flight 409 mirrored by the generating gate), while
	 * edit/fork/continue/branch and the stale indicator are hidden, and the
	 * in-pane "…" is the only activity shown. Carried on the GET payload and
	 * every relayed row.
	 */
	provisional: boolean;
	/**
	 * The node's unseen flag (plan 0124): mapped from the wire row's `unseen`
	 * (`revision > last_seen_revision` — content committed on this node after
	 * the last seen-mark on it). `false` on the viewed path's nodes after a
	 * sync (the GET marked them seen in the same response; their ids appear
	 * in the detail's `just_seen`).
	 */
	unseen: boolean;
}

/**
 * Dense `branch_viewed_child_variant` (bvcv) map: keyed on EXACTLY the
 * BRANCHING-POINT nodes (≥1 child) → the viewed CHILD's variant (a run head,
 * or a staleness notice above one — branch-flow: a run member; chat-flow:
 * run_id NULL, 0081 follow-up — all are the branch point's children, plan
 * 0078 B/F4). A BRANCHING POINT is every U node with children PLUS the
 * user-run N — the synthetic child of a U whose run_id is the head-reference
 * token `'r_' + U.id` (plan 0102 DD3); the frontend mirror of the backend's
 * `is_branching_point`. **Including `=1` entries**; nodes with no children
 * carry NO entry (plan 0050: only a branching point's children carry dense
 * variants — the heads and the notices; U nodes and run-internal members are
 * the 0 sentinel, so they can be neither keys nor values).
 *
 * **Dense in, dense out.** Every edit op (chat, branch, edit, delete, fork)
 * sends the COMPLETE pre-op map as `branch_viewed_child_variant`; every
 * response returns the COMPLETE post-op map. Per-op response rules:
 * - chat: payload + {new U → 1} — the only new key (the old parent is a
 *   non-U leaf, never keyed; conversation-creating chat: {new root U → 1})
 * - branch: payload + {U of the branched run → max child variant + 1}
 *   (the new child is a head, or a branch-flow notice above one)
 * - edit: payload verbatim
 * - delete: (payload − the deleted node's sibling set under its parent) +
 *   {deleted node's parent → repointed child's new variant, when the
 *   repoint fired}
 * - fork: the clone's dense all-1s map (every U in the clone → 1)
 * - GET: {u → stored bvcv[u] : u is a U node with children}
 *
 * The frontend MUST **wholesale-replace** its bvcv from each response:
 * never merge, never partial-update, never fill in defaults (`unwrap_or(1)`
 * style). Sparsity hides errors — a missing entry is a contract violation.
 * Size invariant, valid at all times:
 * `bvcv.size == #(branching points with children)`.
 * After client-only navigation (switch_sibling analog) the stored *values*
 * lag the navigation until the next edit op, but the *key set* stays complete.
 */
interface JDBvcv {
	[messageId: string]: number;
}

// Aliases — .js files use these short names via `@type {X}` annotations.
type State = JDState;
type Message = JDMessage;
type Model = JDModel;
type Tool = JDTool;

// --- JD namespace (shared global object) ---

/** Shared namespace for app functions and state */
interface JDNamespace {
	state: JDState;
}

declare const JD: JDNamespace;

// --- Window augmentation (core shared state) ---
declare interface Window {
	// Shared state
	state: JDState;

	// JD namespace
	JD: JDNamespace;
}
