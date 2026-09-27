/**
 * sidebar.d.ts — sidebar (sidebar.js).
 *
 * Conversation list fetch + selection, and the sidebar toggle.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

/**
 * A conversation's kind (plan 0046 D3): `'chat'` (the default) or `'insight'`
 * (an insight-first conversation — a regular chat with the execute_sql tool on).
 * The backend enforces the two literals (CHECK constraint + creation
 * validation); set at creation only.
 */
type JDConversationKind = "chat" | "insight";

/**
 * `GET /conversations` list row (and the header fields of
 * `GET /conversations/:id`). Carries no job link (0044 dropped
 * `conversations.application_id` — a job's linked conversations come from the
 * `conversation_applications` m2m, `GET /applications/:id/conversations`).
 */
interface JDConversationListItem {
	id: string;
	title: string;
	model_id: string | null;
	/** The conversation kind (plan 0046 D3); the sidebar tags `'insight'`. */
	kind: JDConversationKind;
}

// Sidebar
declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

// --- Window augmentation (sidebar) ---
declare interface Window {
	// Sidebar
	toggleSidebar(): void;
	fetchConversations(): Promise<void>;
	setOnConversationSelected(
		fn: ((convId: string, modelId: string) => void) | null,
	): void;
}
