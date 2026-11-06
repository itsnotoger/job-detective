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
	/** The last view call's just-seen node ids; see state.js justSeenNodeIds. */
	justSeenNodeIds: string[];
	/** Stale-child tracking per edited user message; see state.js staleChildren. */
	staleChildren: Record<string, number>;
	sidebarVisible: { value: boolean };
	/** Per-conversation generation in-flight set; see state.js inflightGenerations. */
	inflightGenerations: Record<string, true>;
	/** Per-conversation write-op in-flight set; see state.js inflightOps. */
	inflightOps: Record<string, true>;
	/** The server's per-conversation active-generation set; see state.js activeGenerations. */
	activeGenerations: Record<string, boolean>;
	/** The in-progress generation's run identity; see state.js activeGenerationRun. */
	activeGenerationRun: Record<string, { runId: string }>;
	/**
	 * The single view-attached relay stream. Follows the viewport: set on
	 * attach, dropped on navigation away / a fresh attach / a terminal. null
	 * when none attached; see JDActiveStream.
	 */
	activeStream: JDActiveStream | null;
	/** The in-flight guard bubble's conversation (at most one); see state.js guardBubbleFor. */
	guardBubbleFor: string | null;
	isFetchingConversation: { value: boolean };
	/** Data explorer view request lifecycle; see JDDataExplorerState. */
	dataExplorer: JDDataExplorerState;
	/** Applications view lifecycle; see JDApplicationsState. */
	applications: JDApplicationsState;
	/** User background page; see JDBackgroundState. */
	background: JDBackgroundState;
	/** Calibration questions subpage; see state.js calibrationQuestions and JDQuestionsState. */
	calibrationQuestions: JDQuestionsState;
	/** The open conversation's linked job ids — empty when unlinked / none open. */
	currentConversationApplicationIds: string[];
	/** The conversation list (GET /conversations); see state.js conversations. */
	conversations: Array<JDConversationListItem>;
	/** The kind for the next created conversation; see state.js pendingConversationKind. */
	pendingConversationKind?: JDConversationKind;
	/** The tool registry — one entry per bag, tools in-bag in registry order. */
	toolBags: Array<JDToolBag>;
	/** The globally enabled tool names; see state.js enabledTools. */
	enabledTools: Array<string>;
	/** Whether the model may generate reasoning on the next turn; see state.js generateReasoning. */
	generateReasoning: boolean;
	/** Developer mode — full rendering of synthetic staleness notices; see state.js developerMode. */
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
 * Message role (specific roles): the role alone identifies the node kind —
 * compound role+content_type checks are redundant: `user` ⟺ the U (user
 * text) node, `assistant` ⟺ the final A (assistant text) node,
 * `tool_use`/`tool_result` ⟺ the run-internal C/R nodes (activity entries —
 * never cards; a tool node carries the provider's block array VERBATIM, and
 * an assistant tool_use node may ALSO carry a text block — real providers
 * often emit an empty one — rendered per block: tool blocks → activity
 * entries, non-empty text blocks → a line, empty text blocks → nothing),
 * `synthetic` ⟺ a backend-injected staleness notice, with two placements
 * (both at run span index 1 — child of the run's U node, parent of the run
 * head): a CHAT-flow notice — NOT a run member (run_id NULL), a standalone
 * amber block BETWEEN the user card and the assistant card, rendered by
 * `appendNotice` — or a BRANCH-flow notice — a RUN MEMBER (it carries the
 * run's run_id), rendered by `appendTurn` INSIDE the assistant card as its
 * first member. Both are fully visible (preamble + raw @@jd-app marker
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
	 * The backend's provisional flag: `true` while this node is an in-flight
	 * BRANCH generation's run-start placeholder — persisted with final
	 * identity (id, run_id, parent, variant, role, content) but NO final
	 * content yet (the promotion rewrites role/content/stop_reason and
	 * clears the flag). The frontend's chrome for a provisional node: the
	 * variant switcher (◀/▶) and the Delete action stay (sibling navigation
	 * must work during the provisional window; delete is the escape hatch —
	 * backend-legal on a provisional row, mid-flight 409 mirrored by the
	 * generating gate, and in the orphan state (a faulty-sweep leftover with
	 * no live generation) the clean remedy for a permanently-flagged empty
	 * node), while edit/fork/continue/branch and the stale indicator are
	 * hidden (a branch from a provisional node 400s and would leave exactly
	 * such an orphan; a provisional node is always the max variant at its
	 * branch point — never stale), and the in-pane "…" is the only activity
	 * shown. Carried on the GET payload and every relayed row.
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
