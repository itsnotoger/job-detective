/**
 * sidebar.d.ts — sidebar (sidebar.js).
 *
 * Conversation list fetch + selection, and the sidebar toggle.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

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
