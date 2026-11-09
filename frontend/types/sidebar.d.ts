/**
 * sidebar.d.ts — sidebar (sidebar.js).
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

/**
 * A conversation's kind: `'chat'` (the default) or `'insight'` (a regular
 * chat with the query_sql tool on); set at creation only.
 */
type JDConversationKind = "chat" | "insight";

/**
 * The `GET /conversations` list row (and the header fields of
 * `GET /conversations/:id`); carries no job link (a job's linked
 * conversations come from the `conversation_applications` m2m).
 */
interface JDConversationListItem {
	id: string;
	title: string;
	model_id: string | null;
	kind: JDConversationKind;
	/**
	 * Server-computed: true iff any node of the conversation is unseen. The
	 * sidebar's dot renders from this flag alone — no client-side unseen
	 * state.
	 */
	unseen: boolean;
	revision: number;
	/**
	 * The revision the last view-GET marked seen (set in the same
	 * transaction as the snapshot it returned).
	 */
	last_seen_revision: number;
	/**
	 * Last content activity (wall clock, sorting only). The list is
	 * ordered `updated_at DESC`; the client patches its list-cache entry's
	 * position from this on a sync.
	 */
	updated_at: string;
}

declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
/**
 * Renders the sidebar list from `JD.state.conversations` (server-ordered;
 * a list-entry patch re-sorts stably); the row layout + status-icon
 * precedence live in `shell.css`.
 */
declare function renderConversationList(): void;
/**
 * Patch ONE sidebar list entry from an authoritative sync response: the
 * view-GET marked the viewed path's nodes seen in the same transaction as
 * the snapshot it returned, so the `unseen` argument (any node of the
 * conversation unseen? — derived by the caller from the snapshot's
 * per-node flags) is the entry's exact value: the dot clears for the viewed
 * path but persists while unseen nodes remain in non-viewed sibling
 * subtrees. The entry is re-sorted stably by `updated_at DESC`. No-op when
 * the entry is missing (the list fetch never succeeded — the list is in its
 * error state, there is nothing rendered to patch).
 * @param unseen the re-derived conversation-level unseen flag (any node
 *   unseen?), from the sync response's per-node `unseen`
 */
declare function patchConversationListEntry(
	convId: string,
	lastSeenRevision: number,
	updatedAt: string,
	unseen: boolean,
): void;
/**
 * A generation just ended for `endedConvId` (its finally block): re-fetch
 * the conversation list iff the ended conversation is NOT the one open now —
 * the open conversation's entry was already patched by its final sync's
 * response. How the unseen dot appears for a background conversation,
 * before the poll exists.
 */
declare function refetchConversationsIfClosed(endedConvId: string): void;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

declare interface Window {
	toggleSidebar(): void;
	fetchConversations(): Promise<void>;
	renderConversationList(): void;
	patchConversationListEntry(
		convId: string,
		lastSeenRevision: number,
		updatedAt: string,
		unseen: boolean,
	): void;
	refetchConversationsIfClosed(endedConvId: string): void;
	setOnConversationSelected(
		fn: ((convId: string, modelId: string) => void) | null,
	): void;
}
