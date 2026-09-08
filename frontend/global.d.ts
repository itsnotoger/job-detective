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
	sidebarVisible: { value: boolean };
	isSending: { value: boolean };
	isFetchingConversation: { value: boolean };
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
declare function setConversationId(id: string): void;

// Sidebar
declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

// Settings
declare function loadUserBackground(): void;
declare function saveUserBackground(url: string): void;

// Conversation
declare function showConversation(
	conversationId: string,
	modelId: string,
): Promise<void>;
declare function syncConversation(conversationId: string): Promise<boolean>;
declare function sendMessage(text: string): Promise<boolean>;
declare function deleteMessage(messageId: string): Promise<void>;
declare function editMessage(messageId: string): Promise<void>;

// Render
declare function appendMessage(
	role: string,
	text: string,
	messageId: string,
	variant: number,
	depth?: number,
	onPath?: boolean,
	branchCount?: number,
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
declare function isOnActivePath(msgId: string): boolean;
declare function renderTree(): void;

// Branching
declare function branchMessage(messageId: string): Promise<void>;
declare function forkConversation(messageId: string): Promise<void>;
declare function navigateBranch(messageId: string, direction: number): void;

// Tree helpers (used by conversation.js and branching.js)
declare function extendToLeaf(
	path: Array<[string, number]>,
): Array<[string, number]>;

// Utils
declare function extractErrorMessage(response: Response): Promise<string>;

// Shared state globals (declared in multiple files via destructuring)
declare let activePath: Array<[string, number]>;
declare let messageById: Record<string, JDMessage>;
declare let childrenByParent: Map<string, Array<JDMessage>>;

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
	loadUserBackground(): void;
	saveUserBackground(url: string): void;

	// App
	createNewConversation(): void;

	// Conversation
	showConversation(conversationId: string, modelId: string): Promise<void>;
	syncConversation(conversationId: string): Promise<boolean>;
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	editMessage(messageId: string): Promise<void>;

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
	isOnActivePath(msgId: string): boolean;
	renderTree(): void;
	extendToLeaf(path: Array<[string, number]>): Array<[string, number]>;

	// Branching
	setConversationId(id: string): void;
	branchMessage(messageId: string): Promise<void>;
	forkConversation(messageId: string): Promise<void>;
	navigateBranch(messageId: string, direction: number): void;

	// JD namespace
	JD: JDNamespace;

	// Utils
	extractErrorMessage(response: Response): Promise<string>;
}
