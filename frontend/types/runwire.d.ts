/**
 * The NDJSON wire shapes of the run endpoints (chat, branch, continue).
 * Each run stream carries the persisted rows as
 * `{"type":"message","message":<JDWireMessage>}` lines, interleaved with the
 * generation-activity lines (the line protocol, `seq` stamps, and the
 * completion marker are documented on `JDGenerationStreamLine`,
 * types/generations.d.ts), and ends in a terminal line: an error line (no
 * completion follows), a `stopped` line (an explicit stop), or a final line
 * WITHOUT a `type` field - the full endpoint-specific completion response
 * (JDChatResponse / JDBranchResponse / JDContinueResponse). These types are
 * the wire contract.
 */

/**
 * One persisted message row - byte-identical to one row of
 * `GET /conversations/:id` (the `ApiConversationMessage` load shape).
 * `content` is the decoded content-block array, and `role` names the node
 * kind (the JDRole values, typed `string` on the wire).
 */
interface JDWireMessage {
	id: string;
	conversation_id: string;
	role: string;
	content: Array<JDContentBlock>;
	created_at: string | null;
	parent_message_id: string | null;
	variant: number;
	branch_viewed_child_variant: number;
	/** The run this node belongs to (`'r_' + head id`); null for U nodes. */
	run_id: string | null;
	stop_reason: string | null;
	provisional: boolean;
	/**
	 * The node's unseen flag: `revision > last_seen_revision` - content
	 * committed on this node after the last seen-mark on it. Raw DB derivation
	 * at read time; `GET /conversations/:id` overrides it to `false` for the
	 * viewed path's nodes in the same response that marks them seen (their ids
	 * then appear in the detail's `just_seen`).
	 */
	unseen: boolean;
}

/**
 * The chat (POST /) completion line. `new_messages` is the full
 * newly-persisted chain in order: the user text node, then the tool-loop
 * tail, ending at the final assistant(text) node.
 */
interface JDChatResponse {
	/**
	 * The run's final reply text; `null` when the run PAUSEd at a continuation
	 * C-leaf (the run is in progress, no terminal assistant text yet).
	 */
	reply: string | null;
	conversation_id: string;
	model_id: string;
	user_message_id: string;
	assistant_message_id: string;
	variant: number;
	selected_path_variants: Array<[string, number]>;
	/** Post-op bvcv map. */
	branch_viewed_child_variant: JDBvcv;
	new_messages: Array<JDWireMessage>;
}

/**
 * The branch (POST /conversations/:id/branch) completion line.
 * `new_messages` is the full newly-persisted run chain (head first, final
 * assistant(text) node last).
 */
interface JDBranchResponse {
	conversation_id: string;
	run_id: string;
	assistant_message_id: string;
	parent_message_id: string | null;
	variant: number;
	/**
	 * The run's final reply text; `null` when the run PAUSEd at a continuation
	 * C-leaf (the run is in progress, no terminal assistant text yet).
	 */
	reply: string | null;
	selected_path_variants: Array<[string, number]>;
	/** Post-op bvcv map. */
	branch_viewed_child_variant: JDBvcv;
	new_messages: Array<JDWireMessage>;
}

/**
 * The `tool_result` that answers the pending continuation `tool_use`.
 * REQUIRED when the run's leaf is a pure continuation pause; REJECTED when
 * present otherwise (naming the actual leaf state).
 */
interface JDContinuationAnswer {
	tool_use_id: string;
	content: string;
}

/**
 * `POST /conversations/:id/continue` request. `answers` is one
 * `JDContinuationAnswer` per pending continuation `tool_use` (C order); empty
 * = an answer-less generic Continue (the serde default).
 */
interface JDContinueRequest {
	run_id: string | null;
	tools: Array<string>;
	answers: Array<JDContinuationAnswer>;
	generate_reasoning: boolean;
	/** Prompt-cache marker TTL (see JDCacheTtl). */
	cache_ttl: JDCacheTtl;
	/** Pre-op bvcv map (dense in). */
	branch_viewed_child_variant: JDBvcv;
}

/**
 * The continue completion line. `branch_viewed_child_variant` is the post-op
 * dense map (like chat/branch): the generation can create branching points the
 * pre-op request map had no entries for (a childless continued U becomes one),
 * so the frontend must adopt it wholesale before its tail persist. `completed`
 * is true only at a terminal A.
 */
interface JDContinueResponse {
	conversation_id: string;
	run_id: string;
	final_leaf: JDWireMessage;
	completed: boolean;
	reply?: string;
	new_messages: Array<JDWireMessage>;
	selected_path_variants: Array<[string, number]>;
	/** Post-op bvcv map. */
	branch_viewed_child_variant: JDBvcv;
}
