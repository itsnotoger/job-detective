/**
 * sidebar.d.ts — sidebar (sidebar.js).
 *
 * Conversation list fetch + render + selection, the sidebar toggle, and the
 * plan 0111 Inc 3 list-entry patch / finally-block refetch.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

/**
 * A conversation's kind (plan 0046 D3): `'chat'` (the default) or `'insight'`
 * (an insight-first conversation — a regular chat with the query_sql tool on).
 * The backend enforces the two literals (CHECK constraint + creation
 * validation); set at creation only.
 */
type JDConversationKind = "chat" | "insight";

/**
 * `GET /conversations` list row (and the header fields of
 * `GET /conversations/:id`). Carries no job link (0044 dropped
 * `conversations.application_id` — a job's linked conversations come from the
 * `conversation_applications` m2m, `GET /applications/:id/conversations`).
 *
 * Plan 0111 Inc 3 (D4): the unseen-marker fields — `unseen` is computed
 * server-side (`revision > last_seen_revision`, no clock in the
 * determination); `last_seen_revision` + `updated_at` are carried for the
 * client list-cache patch (the open conversation's entry is patched from the
 * sync response instead of a full list refetch).
 */
interface JDConversationListItem {
	id: string;
	title: string;
	model_id: string | null;
	/** The conversation kind (plan 0046 D3); the sidebar tags `'insight'`. */
	kind: JDConversationKind;
	/**
	 * Server-computed unseen flag (plan 0111 D4, generalized per-node in plan
	 * 0124 Inc 1): true iff ANY node of the conversation is unseen
	 * (`node.revision > node.last_seen_revision`, an `EXISTS` over the
	 * conversation's nodes). The sidebar's dot renders from this flag alone —
	 * no client-side unseen state.
	 */
	unseen: boolean;
	/** Content-commit counter (bumped by every content commit, D4). */
	revision: number;
	/**
	 * The revision the last view-GET marked seen (set atomic with the
	 * snapshot it returned, D4). The unseen-content count is
	 * `revision - last_seen_revision`.
	 */
	last_seen_revision: number;
	/**
	 * Last content activity (wall clock, sorting only — D4). The list is
	 * ordered `updated_at DESC`; the client patches its list-cache entry's
	 * position from this on a sync.
	 */
	updated_at: string;
}

// Sidebar
declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
/**
 * Render the sidebar list from `JD.state.conversations` (server-ordered
 * `updated_at DESC`; a list-entry patch re-sorts stably). Row 1: the status
 * icon (D4 precedence spinner > dot > empty) + title + the reserved 2-slot
 * action bar; row 2: the kind pill (plan 0111 Inc 3).
 */
declare function renderConversationList(): void;
/**
 * Patch ONE sidebar list entry from an authoritative sync response (plan
 * 0111 D4): the view-GET set `last_seen_revision = revision` in the same
 * transaction as the snapshot it returned, so the entry's `unseen` is
 * exactly false for it; the entry is re-sorted stably by `updated_at DESC`.
 * No-op when the entry is missing (the list fetch never succeeded — the list
 * is in its error state, there is nothing rendered to patch).
 * @param convId the conversation the sync response belongs to
 * @param lastSeenRevision the sync response's `last_seen_revision`
 * @param updatedAt the sync response's `updated_at`
 */
declare function patchConversationListEntry(
	convId: string,
	lastSeenRevision: number,
	updatedAt: string,
): void;
/**
 * A generation just ended for `endedConvId` (its finally block): re-fetch
 * the conversation list iff the ended conversation is NOT the one open now —
 * the open conversation's entry was already patched by its final sync's
 * response (plan 0111 Inc 3). How the unseen dot appears for a background
 * conversation, before the Inc 4 poll exists.
 * @param endedConvId the conversation whose generation just ended
 */
declare function refetchConversationsIfClosed(endedConvId: string): void;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

// --- Window augmentation (sidebar) ---
declare interface Window {
	// Sidebar
	toggleSidebar(): void;
	fetchConversations(): Promise<void>;
	renderConversationList(): void;
	patchConversationListEntry(
		convId: string,
		lastSeenRevision: number,
		updatedAt: string,
	): void;
	refetchConversationsIfClosed(endedConvId: string): void;
	setOnConversationSelected(
		fn: ((convId: string, modelId: string) => void) | null,
	): void;
}
