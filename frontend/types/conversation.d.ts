/**
 * conversation.d.ts — conversation flow ops (conversation.js).
 *
 * Send/delete/edit, the conversation sync/show, and the wire-row placement
 * helpers (plan 0099 increment 4, O7). The read-only validation panel types
 * live in conversation_validation.d.ts and the run-continuation predicates /
 * entry points in conversation_continue.d.ts. Pulled into the program by
 * `global.d.ts` via a triple-slash reference.
 */

// Conversation
declare function showConversation(
	conversationId: string,
	modelId: string,
): Promise<void>;
/**
 * The authoritative conversation snapshot (`GET /conversations/:id`). Plan
 * 0111 Inc 4 added `active_generation_seq` — the registry watermark: `null`
 * when the conversation is idle, else the last relayed `seq` (every unit with
 * `seq <= active_generation_seq` is guaranteed present in `messages`). The
 * attach protocol's sync step reads this before `attachStream`.
 */
interface JDConversationDetail {
	id: string;
	model_id: string | null;
	selected_path_variants: Array<[string, number]>;
	messages: Array<JDWireMessage>;
	branch_viewed_child_variant: JDBvcv;
	last_seen_revision: number;
	updated_at: string;
	/** `null` when idle; else the registry seq watermark (see above). */
	active_generation_seq: number | null;
	/**
	 * The message ids THIS call just marked seen (plan 0124 Inc 1): the
	 * viewed-path nodes that were unseen before this GET's same-transaction
	 * seen-mark, in path order. Empty when nothing new was marked.
	 */
	just_seen: string[];
}
/**
 * The authoritative conversation re-fetch — the response wholesale-replaces
 * `bvcv` and `messageById` from the snapshot (no merge) and re-renders the
 * visible path.
 */
declare function syncConversation(
	conversationId: string,
): Promise<JDConversationDetail | false>;
declare function sendMessage(text: string): Promise<boolean>;
declare function deleteMessage(messageId: string): Promise<void>;
/**
 * Node-delete by id for the NEUTRAL FALLBACK BOX (plan 0099 inc 7, Fix 3):
 * DELETE /conversations/:id/messages/:id — role-AGNOSTIC at the backend, so it
 * works for ANY node the fallback tier surfaced (including a C/R member that
 * deleteMessage would reject). This is the delete the neutral box ALWAYS
 * renders, decoupled from the rest of the chrome. A plain target-only delete
 * (no sibling-set confirm).
 */
declare function deleteNode(nodeId: string): Promise<void>;
declare function editMessage(messageId: string): Promise<void>;
declare function updateConversationModelDisplay(modelId: string): void;
/**
 * Append a "Show validation" button to `container` (next to a
 * generation-rejection error display); clicking it opens the read-only
 * validation panel (openValidation).
 */
declare function showValidationAffordance(container: HTMLElement): void;

// Wire-row placement (plan 0099 increment 4, O7)
/**
 * Map a persisted wire row (a `GET /conversations/:id` row or an O7-enriched
 * relayed row) into the in-memory `messageById` entry shape — the exact
 * mapping `syncConversation` uses (drop conversation_id/created_at/
 * branch_viewed_child_variant, parent_message_id → parent_id). Shared by the
 * authoritative re-fetch and the live incremental placement.
 * @param row a persisted wire row (byte-equivalent to a GET row)
 */
declare function messageFromWireRow(row: JDWireMessage): Message;
/**
 * Live incremental placement of one relayed persisted row (plan 0099
 * increment 4, O7): place it in messageById, rebuild the tree, and re-render
 * the visible path (the parent-pointer walk from this node to the root,
 * wholesale-replacing activePath). bvcv is NOT touched during the stream —
 * the authoritative syncConversation on the final line wholesale-replaces it.
 * @param row a relayed persisted row (the run's current committed leaf)
 */
declare function placeRelayedRow(row: JDWireMessage): void;
/**
 * Mark the captured conversation in-flight for an authoritative op: set the
 * per-conversation op bit (and the generation bit when `isGeneration` is
 * true), gate the send button, and drop any pending navigation flush so it
 * can't race the op's sync (see cancelViewFlush).
 */
declare function beginAuthoritativeOp(
	conversationId: string,
	isGeneration: boolean,
): void;

// --- Window augmentation (conversation) ---
declare interface Window {
	// Conversation
	showConversation(conversationId: string, modelId: string): Promise<void>;
	syncConversation(
		conversationId: string,
	): Promise<JDConversationDetail | false>;
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	deleteNode(nodeId: string): Promise<void>;
	editMessage(messageId: string): Promise<void>;
	updateConversationModelDisplay(modelId: string): void;
	showValidationAffordance(container: HTMLElement): void;
	// Wire-row placement (plan 0099 increment 4, O7)
	messageFromWireRow(row: JDWireMessage): Message;
	placeRelayedRow(row: JDWireMessage): void;
	beginAuthoritativeOp(conversationId: string, isGeneration: boolean): void;
}
