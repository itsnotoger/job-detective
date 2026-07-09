/** Model from backend /models endpoint */
interface JDModel {
	id: string;
	name: string;
}

/** Mutable shared state object assigned to window.state */
interface JDState {
	models: Array<JDModel>;
	activePath: Array<string>;
	messageById: Record<string, JDMessage>;
	childrenByParent: Map<string, Array<JDMessage>>;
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
declare function sendMessage(text: string): Promise<boolean>;
declare function deleteMessage(messageId: string): Promise<void>;
declare function editMessage(messageId: string): void;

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
declare function countBranches(msgId: string): number;
declare function extendToLeaf(path: Array<string>): Array<string>;

// Utils
declare function extractErrorMessage(response: Response): Promise<string>;

// Shared state globals (declared in multiple files via destructuring)
declare let activePath: Array<string>;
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
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	editMessage(messageId: string): void;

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
	extendToLeaf(path: Array<string>): Array<string>;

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
