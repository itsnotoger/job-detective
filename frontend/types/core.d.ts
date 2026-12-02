interface JDModel {
	id: string;
	name: string;
}

interface JDTool {
	name: string;
	description: string;
	input_schema: Record<string, unknown>;
	continues: boolean;
	records_calibration: boolean;
}

interface JDToolBag {
	name: string;
	description: string;
	tools: Array<JDTool>;
}

interface JDConfig {
	port: number;
	/** LLM HTTP request timeout in seconds (jdFetch wall-clock / idle limit). */
	requestTimeout: number;
}

type JDViewStatus = "idle" | "pending" | "done" | "error";

/**
 * Prompt-cache marker TTL (the top-bar `#cache-ttl-select`): sent dense-in as
 * `cache_ttl` on chat/branch/continue/derive bodies. off = no cache fields on
 * the wire at all; short = provider default (Anthropic 5 min, OpenAI 30 min);
 * long = extended (Anthropic 1 h, OpenAI 12 h).
 */
type JDCacheTtl = "off" | "short" | "long";

/**
 * U11 (live-only, in-memory): one recorded generation error. `text` is the
 * raw error text (never a generic fallback). `viewed` follows unseen-dot
 * semantics: the sidebar error status is shown only while the conversation
 * has not yet been viewed (an error arriving while the conversation is the
 * open one counts as viewed immediately; opening it marks it viewed).
 */
interface JDConversationError {
	text: string;
	viewed: boolean;
}

interface JDState {
	models: Array<JDModel>;
	activePath: Array<[string, number]>;
	messageById: Record<string, JDMessage>;
	childrenByParent: Map<string, Array<JDMessage>>;
	bvcv: JDBvcv;
	justSeenNodeIds: string[];
	staleChildren: Record<string, number>;
	sidebarVisible: { value: boolean };
	inflightGenerations: Record<string, true>;
	inflightOps: Record<string, true>;
	activeGenerations: Record<string, boolean>;
	activeGenerationRun: Record<string, { runId: string }>;
	/**
	 * The in-progress generation's ANCHOR NODE ID: convId to the node id the
	 * ellipsis gate's identity check compares against. Sourced from the
	 * `GET /generations` poll's anchor_node (the ONLY source); wholesale-
	 * replaced by the poll (a conversation that drops off the poll loses its
	 * anchor on the same pass). A missing anchor means no ellipsis (strict
	 * identity, no shape fallback).
	 */
	activeGenerationAnchor: Record<string, string>;
	activeStream: JDActiveStream | null;
	/**
	 * U11 (live-only, in-memory, NO persistence): convId → the recorded
	 * generation error. The record persists across navigation — opening the
	 * conversation re-renders the bubble (rerenderRunFailure) and marks
	 * it viewed for the sidebar, WITHOUT deleting it — and is deleted by the
	 * next edit operation in that conversation (send/continue/branch/fork) or
	 * a sibling switch (navigateBranch). No persistence — gone on reload.
	 */
	conversationErrors: Record<string, JDConversationError>;
	guardBubbleFor: string | null;
	isFetchingConversation: { value: boolean };
	dataExplorer: JDDataExplorerState;
	applications: JDApplicationsState;
	background: JDBackgroundState;
	calibrationQuestions: JDQuestionsState;
	currentConversationApplicationIds: string[];
	conversations: Array<JDConversationListItem>;
	pendingConversationKind?: JDConversationKind;
	toolBags: Array<JDToolBag>;
	enabledTools: Array<string>;
	generateReasoning: boolean;
	cacheTtl: JDCacheTtl;
	developerMode: boolean;
}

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
			signature: string | null;
	  };

type JDRole = "user" | "assistant" | "tool_use" | "tool_result" | "synthetic";

interface JDMessage {
	id: string;
	role: JDRole;
	content: JDContentBlock[];
	run_id: string | null;
	stop_reason: string | null;
	variant: number;
	parent_id: string | null;
	/**
	 * The provisional flag: `true` while the node is an in-flight branch
	 * generation's run-start placeholder (see the glossary for the promotion
	 * lifecycle). Chrome rules: the variant switcher (◀/▶) and Delete stay —
	 * delete is the escape hatch (branching from a provisional node 400s and
	 * would leave an orphan, a permanently-flagged empty node, that only
	 * delete clears) — while edit/fork/continue/branch and the stale
	 * indicator are hidden (a provisional node is always the max variant at
	 * its branch point — never stale).
	 */
	provisional: boolean;
	unseen: boolean;
}

/**
 * The dense `branch_viewed_child_variant` (bvcv) map: wholesale-replace
 * from every edit-op response (never merge, never fill defaults — sparsity
 * hides errors). Full contract (dense in / dense out, key-set rule, size
 * invariant): the bvcv module doc (backend/src/handlers/bvcv.rs).
 */
interface JDBvcv {
	[messageId: string]: number;
}

type State = JDState;
type Message = JDMessage;
type Model = JDModel;
type Tool = JDTool;

interface JDNamespace {
	state: JDState;
}

declare const JD: JDNamespace;

declare interface Window {
	state: JDState;
	JD: JDNamespace;
}
