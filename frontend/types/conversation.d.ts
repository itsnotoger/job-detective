declare function showConversation(
	conversationId: string,
	modelId: string,
): Promise<void>;
interface JDConversationDetail {
	id: string;
	model_id: string | null;
	selected_path_variants: Array<[string, number]>;
	messages: Array<JDWireMessage>;
	branch_viewed_child_variant: JDBvcv;
	last_seen_revision: number;
	updated_at: string;
	active_generation_seq: number | null;
	/**
	 * The message ids THIS call just marked seen — the same-transaction
	 * seen-mark / path-order semantics live in the `unseen` doc
	 * (types/runwire.d.ts) and `justSeenNodeIds` (state.js).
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
/** The neutral box's delete — see the `appendNeutralBox` doc (types/render_cards.d.ts). */
declare function deleteNode(nodeId: string): Promise<void>;
declare function editMessage(messageId: string): Promise<void>;
declare function updateConversationModelDisplay(modelId: string): void;
declare function showValidationAffordance(container: HTMLElement): void;

/**
 * Map a persisted wire row (a `GET /conversations/:id` row or a relayed row —
 * the two are byte-equivalent) into the in-memory `messageById` entry shape —
 * the exact mapping `syncConversation` uses (drop conversation_id/created_at/
 * branch_viewed_child_variant, parent_message_id → parent_id). Shared by the
 * authoritative re-fetch and the live incremental placement.
 */
declare function messageFromWireRow(row: JDWireMessage): Message;
/**
 * Live incremental placement of one relayed persisted row: place it in
 * messageById, rebuild the tree, and re-render the visible path (the
 * parent-pointer walk from this node to the root, wholesale-replacing
 * activePath). bvcv is NOT touched during the stream — the authoritative
 * syncConversation on the final line wholesale-replaces it.
 * @param row the run's current committed leaf
 */
declare function placeRelayedRow(row: JDWireMessage): void;
declare function beginAuthoritativeOp(
	conversationId: string,
	isGeneration: boolean,
): void;

declare interface Window {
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
	messageFromWireRow(row: JDWireMessage): Message;
	placeRelayedRow(row: JDWireMessage): void;
	beginAuthoritativeOp(conversationId: string, isGeneration: boolean): void;
}
