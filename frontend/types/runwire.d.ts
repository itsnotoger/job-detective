/**
 * runwire.d.ts — plan 0099 run-stream wire shapes (the NDJSON run endpoints:
 * chat, branch, continue).
 *
 * The run endpoints stream `{"type":"message","message":<JDWireMessage>}`
 * lines (the persisted rows, relayed per the D8 atomicity unit), then either
 * a terminal `{"type":"error","error":...}` line (no completion follows) or a
 * final line WITHOUT a `type` field: the full completion response (endpoint-
 * specific). These types are the wire contract; `global.d.ts` pulls this file
 * into the program via a triple-slash reference (global scope, order-
 * independent).
 */

/**
 * One persisted message row — byte-identical to one row of
 * `GET /conversations/:id` (the `ApiConversationMessage` load shape, plan 0099
 * O7-enrich). It is relayed per D8 unit AND repeated in the completion line's
 * `new_messages`. `content` is the decoded content-block array; `content_type`
 * names the node kind. `role` is the JDRole values, typed `string` on the wire.
 */
interface JDWireMessage {
	id: string;
	conversation_id: string;
	role: string;
	content: Array<JDContentBlock>;
	content_type: string;
	created_at: string | null;
	parent_message_id: string | null;
	variant: number;
	branch_viewed_child_variant: number;
	/** The run this node belongs to (`'r_' + head id`); null for U nodes. */
	run_id: string | null;
	/**
	 * Raw provider stop/finish reason (plan 0099 D13): non-null on assistant
	 * rows (the run's A / truncated-A leaf), null on every other role (U / C /
	 * R / synthetic). `max_tokens` (Anthropic) / `length` (OpenAI) mark a
	 * token-limit-truncated (resumable) turn; every other reason is terminal.
	 */
	stop_reason: string | null;
	/**
	 * The backend's provisional flag (plan 0123 Inc 4, Option B): `true` while
	 * the row is an in-flight BRANCH generation's run-start placeholder (no
	 * final content yet). Carried on the GET payload and every relayed row —
	 * the frontend adopts the branch's node by id (the status line's `node`
	 * or the first relayed row) and hides all chrome on it until promoted.
	 */
	provisional: boolean;
	/**
	 * The node's unseen flag (plan 0124 Inc 1): `revision > last_seen_revision`
	 * — content committed on this node after the last seen-mark on it. Raw DB
	 * derivation at read time; `GET /conversations/:id` overrides it to `false`
	 * for the viewed path's nodes in the same response that marks them seen
	 * (their ids then appear in the detail's `just_seen`).
	 */
	unseen: boolean;
}

/**
 * The chat (POST /) completion line — the full run response, byte-equivalent
 * to the pre-0099 single-JSON body. `new_messages` is the full newly-persisted
 * chain in order: the user text node, then the tool-loop tail, ending at the
 * final assistant(text) node.
 */
interface JDChatResponse {
	/**
	 * The run's final reply text; `null` when the chat PAUSEd at a continuation
	 * C-leaf (plan 0099 D4 — the run is in progress, no terminal assistant text
	 * yet). The wire carries the field with a null value (not omitted), so the
	 * frontend gate treats `null` as "pause", never as a malformed response.
	 */
	reply: string | null;
	conversation_id: string;
	model_id: string;
	user_message_id: string;
	assistant_message_id: string;
	variant: number;
	selected_path_variants: Array<[string, number]>;
	/** Dense post-op bvcv map (wholesale-replace; never merge). */
	branch_viewed_child_variant: JDBvcv;
	new_messages: Array<JDWireMessage>;
}

/**
 * The branch (POST /conversations/:id/branch) completion line. Unlike the chat
 * response it names the new run (`run_id`) and the branch point
 * (`parent_message_id`) rather than `model_id` / `user_message_id`.
 * `new_messages` is the full newly-persisted run chain (head first, final
 * assistant(text) node last).
 */
interface JDBranchResponse {
	conversation_id: string;
	/** The new run's id: `'r_' + new head id`. */
	run_id: string;
	/** The new run's final text node (= new_messages.last().id). */
	assistant_message_id: string;
	/** The run's U node (the branch point); null when absent. */
	parent_message_id: string | null;
	/** The new branch's topmost child's variant under the U node. */
	variant: number;
	/**
	 * The run's final reply text; `null` when the branch PAUSEd at a
	 * continuation C-leaf (plan 0099 D4 — the run is in progress). The wire
	 * carries the field with a null value (not omitted).
	 */
	reply: string | null;
	selected_path_variants: Array<[string, number]>;
	/** Dense post-op bvcv map (wholesale-replace; never merge). */
	branch_viewed_child_variant: JDBvcv;
	new_messages: Array<JDWireMessage>;
}

/**
 * The continuation answer (plan 0099 D5): the `tool_result` that answers the
 * pending continuation `tool_use`. REQUIRED when the run's leaf is a pure
 * continuation pause; REJECTED when present otherwise (naming the actual leaf
 * state).
 */
interface JDContinuationAnswer {
	/** The pending continuation `tool_use`'s id. */
	tool_use_id: string;
	/** The answer content (the user's response to the continuation question). */
	content: string;
}

/**
 * `POST /conversations/:id/continue` request (plan 0099 O6 / D4 / D5).
 * `run_id` is the run to advance (`'r_' + head id`), or null when the run's
 * leaf is a childless U (the run has no head yet — continue STARTS it).
 * `answers` is the batched continuation answers (plan 0115: one
 * JDContinuationAnswer per pending continuation tool_use, C order; empty = an
 * answer-less generic Continue — the serde default). The backend is
 * authoritative on legality — the frontend derives this from the leaf's local
 * state and surfaces any rejection verbatim (no duplicated validation, no
 * generic error).
 */
interface JDContinueRequest {
	run_id: string | null;
	/** The enabled tool NAMES offered to the resumed run (dense in). */
	tools: Array<string>;
	/** Batched answers (plan 0115); empty when no answers are supplied. */
	answers: Array<JDContinuationAnswer>;
	generate_reasoning: boolean;
	/** Dense pre-op bvcv map (dense in, dense out). */
	branch_viewed_child_variant: JDBvcv;
}

/**
 * The continue completion line. NOTE: unlike chat/branch it carries NO
 * `branch_viewed_child_variant` — the authoritative bvcv comes from the
 * subsequent `GET /conversations/:id` (syncConversation wholesale-replaces it).
 * `final_leaf` is the run's leaf after this continue (a terminal A, or a new
 * continuation-pause C); `completed` is true only at a terminal A. `reply` is
 * ABSENT (not null) at a continuation pause (serde skip_serializing_if).
 */
interface JDContinueResponse {
	conversation_id: string;
	/** The run's id (unchanged — the same run advanced, D5). */
	run_id: string;
	/** The run's final leaf after this continue (= new_messages.last()). */
	final_leaf: JDWireMessage;
	/** True at a terminal A; false when it paused at a new continuation point. */
	completed: boolean;
	/** The final text (present when completed; absent at a pause). */
	reply?: string;
	/** The newly-persisted nodes in tree order (the run's new tail). */
	new_messages: Array<JDWireMessage>;
	selected_path_variants: Array<[string, number]>;
}
