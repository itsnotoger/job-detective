/** Model from backend /models endpoint */
interface JDModel {
	id: string;
	name: string;
}

/** Mutable shared state object assigned to window.state */
interface JDState {
	models: Array<JDModel>;
	activePath: Array<[string, number]>;
	messageById: Record<string, JDMessage>;
	childrenByParent: Map<string, Array<JDMessage>>;
	bvcv: JDBvcv;
	/**
	 * Stale-child tracking (per-view session state, never synced to the
	 * backend): edited non-leaf user message id → the max variant among its
	 * children at edit time. Assistant children at or below that variant are
	 * stale (written to the old text); later Branch variants (higher) are
	 * fresh. Cleared on any conversation (re)fetch.
	 */
	staleChildren: Record<string, number>;
	sidebarVisible: { value: boolean };
	isSending: { value: boolean };
	isFetchingConversation: { value: boolean };
	/** Insights view request lifecycle (0034); see JDInsightsState. */
	insights: JDInsightsState;
	/** Data explorer view request lifecycle (0034); see JDDataExplorerState. */
	dataExplorer: JDDataExplorerState;
}

/**
 * Status of a per-view backend request lifecycle (0034). Held in a per-view
 * state slot so a view switch never loses state: `pending` keeps spinning,
 * `done`/`error` render on return, and the in-flight request is never cancelled.
 */
type JDViewStatus = "idle" | "pending" | "done" | "error";

/** Insights view (POST /analyze) request/response lifecycle slot. */
interface JDInsightsState {
	status: JDViewStatus;
	/** The mined insight text (meaningful when status === "done"). */
	result: string;
	/** Raw error detail (meaningful when status === "error"). */
	error: string;
}

/** Data explorer view (POST /query) request/response lifecycle slot. */
interface JDDataExplorerState {
	status: JDViewStatus;
	/** Result rows: union-of-keys objects (a key may be absent or null per row). */
	rows: Array<Record<string, unknown>>;
	/** True when the 1000-row cap was reached (meaningful when done). */
	truncated: boolean;
	/** Raw error detail (meaningful when status === "error"). */
	error: string;
	/** The query that produced the current result ("" when idle). */
	query: string;
}

/** POST /analyze request body. `model_id` is REQUIRED (400 if missing). */
interface JDAnalyzeRequest {
	prompt: string;
	model_id: string;
}

/** POST /analyze response. */
interface JDAnalyzeResponse {
	insight: string;
}

/** POST /query request body. */
interface JDQueryRequest {
	query: string;
}

/**
 * POST /query response. `data` is an array of row objects; the column set is
 * the UNION of keys across rows (a key may be absent or null in a given row).
 */
interface JDQueryResponse {
	data: Array<Record<string, unknown>>;
	truncated: boolean;
}

/** Message shape stored in messageById */
interface JDMessage {
	id: string;
	role: string;
	content: string;
	variant: number;
	parent_id: string | null;
}

/**
 * Dense `branch_viewed_child_variant` (bvcv) map: every node with ≥1 child
 * → the viewed child's variant, **including `=1` entries**; leaves carry NO
 * entry. Keys are node UUIDs, role-agnostic (user and assistant alike — the
 * backend stores assistant-keyed entries via delete's repoint).
 *
 * **Dense in, dense out.** Every edit op (chat, branch, edit, delete, fork)
 * sends the COMPLETE pre-op map as `branch_viewed_child_variant`; every
 * response returns the post-op dense map. Per-op response rules:
 * - chat: payload + {target → 1} + {new user → 1} (conversation-creating
 *   chat: payload + {new root user → 1})
 * - branch: payload + {parent(target) → max variant + 1}
 * - edit: payload verbatim
 * - delete: (payload − the deleted node's sibling set under its parent) +
 *   {deleted node's parent → repointed child's new variant, when the
 *   repoint fired}
 * - fork: the clone's dense all-1s map (every clone node except the last → 1)
 * - GET: {n → stored bvcv[n] : n has children}
 *
 * The frontend MUST **wholesale-replace** its bvcv from each response:
 * never merge, never partial-update, never fill in defaults (`unwrap_or(1)`
 * style). Sparsity hides errors — a missing entry is a contract violation.
 * Size invariant, valid at all times: `bvcv.size == #(nodes with children)`.
 * After client-only navigation (switch_sibling) the stored *values* lag the
 * navigation until the next edit op, but the *key set* stays complete.
 */
interface JDBvcv {
	[messageId: string]: number;
}

/** Backend config injected by .jd-config.js */
interface JDConfig {
	port: number;
}

// Aliases — .js files use these short names via `@type {X}` annotations.
type State = JDState;
type Message = JDMessage;
type Model = JDModel;

// --- Global declarations (visible via `/// <reference path="./global.d.ts" />`) ---

// App
declare function api(path: string): string;
declare function createNewConversation(): void;
declare function switchView(
	viewId: "conversation" | "background" | "insights" | "data-explorer",
): void;
declare function setConversationId(id: string): void;

// Sidebar
declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

// Settings
declare function loadBackground(): void;
declare function saveBackground(): void;

// Insights / Data explorer (0034)
/** Render the Insights view from its held state slot (JD.state.insights). */
declare function renderInsightsView(): void;
/** Send the Insights prompt via POST /analyze (never cancelled on view switch). */
declare function handleInsightsSend(): Promise<void>;
/** Render the Data explorer view from its held state slot. */
declare function renderDataExplorerView(): void;
/** Run the Data explorer query via POST /query (never cancelled on view switch). */
declare function handleDataExplorerRun(): Promise<void>;

// Conversation
declare function showConversation(
	conversationId: string,
	modelId: string,
): Promise<void>;
declare function syncConversation(conversationId: string): Promise<boolean>;
declare function sendMessage(text: string): Promise<boolean>;
declare function deleteMessage(messageId: string): Promise<void>;
declare function editMessage(messageId: string): Promise<void>;
declare function updateConversationModelDisplay(modelId: string): void;

// Render
declare function appendMessage(
	role: string,
	text: string,
	messageId: string,
	variant: number,
	depth?: number,
	onPath?: boolean,
): string;
declare function appendError(text: string): void;
declare function showError(
	messageId: string,
	text: string,
	branchFn?: (() => void) | null,
): void;
declare function hideError(messageId: string): void;
declare function clearMessages(): void;

// Tree
declare function buildTree(): void;
declare function renderTree(): void;

// Branching
declare function branchMessage(messageId: string): Promise<void>;
declare function forkConversation(messageId: string): Promise<void>;
declare function navigateBranch(messageId: string, direction: number): void;
/**
 * Cancel any pending navigation view-flush and invalidate any in-flight one.
 * Called by edit ops and conversation switches the moment an authoritative
 * sync begins, so a stale navigation write can't race the op's sync.
 */
declare function cancelViewFlush(): void;

// Tree helpers (used by conversation.js and branching.js)
declare function extendToLeaf(
	path: Array<[string, number]>,
): Array<[string, number]>;

// Utils
declare function extractErrorMessage(response: Response): Promise<string>;

// --- JD namespace (shared global object) ---

/** Shared namespace for app functions and state */
interface JDNamespace {
	state: JDState;
}

declare const JD: JDNamespace;

// --- Window augmentation ---

declare interface Window {
	// Shared state
	state: JDState;

	// Backend API helper
	api(path: string): string;
	BACKEND_URL: string;

	// Config injected by .jd-config.js
	__JD_CONFIG__: JDConfig | undefined;

	// Sidebar
	toggleSidebar(): void;
	fetchConversations(): Promise<void>;
	setOnConversationSelected(
		fn: ((convId: string, modelId: string) => void) | null,
	): void;

	// Settings
	loadBackground(): void;
	saveBackground(): void;

	// App
	createNewConversation(): void;
	switchView(
		viewId: "conversation" | "background" | "insights" | "data-explorer",
	): void;

	// Insights / Data explorer (0034)
	renderInsightsView(): void;
	handleInsightsSend(): Promise<void>;
	renderDataExplorerView(): void;
	handleDataExplorerRun(): Promise<void>;

	// Conversation
	showConversation(conversationId: string, modelId: string): Promise<void>;
	syncConversation(conversationId: string): Promise<boolean>;
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	editMessage(messageId: string): Promise<void>;
	updateConversationModelDisplay(modelId: string): void;

	// Render
	appendMessage(
		role: string,
		text: string,
		messageId: string,
		variant: number,
		depth?: number,
		onPath?: boolean,
	): string;
	appendError(text: string): void;
	showError(
		messageId: string,
		text: string,
		branchFn?: (() => void) | null,
	): void;
	hideError(messageId: string): void;
	clearMessages(): void;

	// Tree
	buildTree(): void;
	renderTree(): void;
	extendToLeaf(path: Array<[string, number]>): Array<[string, number]>;

	// Branching
	setConversationId(id: string): void;
	branchMessage(messageId: string): Promise<void>;
	forkConversation(messageId: string): Promise<void>;
	navigateBranch(messageId: string, direction: number): void;
	cancelViewFlush(): void;

	// JD namespace
	JD: JDNamespace;

	// Utils
	extractErrorMessage(response: Response): Promise<string>;
}
