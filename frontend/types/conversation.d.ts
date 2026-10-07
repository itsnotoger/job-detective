/**
 * conversation.d.ts — conversation flow + read-only validation (conversation.js).
 *
 * Send/delete/edit, the conversation sync/show, and the read-only validation
 * report (0051/0055) types + entry points. Pulled into the program by
 * `global.d.ts` via a triple-slash reference.
 */

// --- Conversation validation (0051) ---

/**
 * One violation reported by `GET /conversations/:id/validate` (0051,
 * rescope 0055 Inc 1). `type` is a SEMANTIC KEY with three live kinds:
 * `invariant` (structural safety net — indicates a backend bug),
 * `misplaced_notice` (a staleness notice attached to an assistant message
 * instead of a user message — a non-optimal legacy ordering, not a blocker),
 * `notice_leaf` (a synthetic run-boundary notice whose run was deleted,
 * leaving it a leaf — the conversation cannot continue from here; blocks
 * generation on the active path). All English copy is frontend-owned
 * (`VIOLATION_COPY`, keyed by `type`) — the backend sends no display text.
 */
/**
 * Severity of a validation violation (0082 Stage 2): `error` is a real
 * structural problem, `warning` is non-blocking — the conversation still
 * renders and works normally.
 */
type Severity = "error" | "warning";
interface JDViolation {
	type: "invariant" | "misplaced_notice" | "notice_leaf";
	node_id: string;
	/** True when the violating node sits on the active path (the urgent one). */
	on_active_path: boolean;
	/** Severity level surfaced as an additive badge in the validation panel. */
	level: Severity;
}

/**
 * One entry of `VIOLATION_COPY` (0055 Inc 1): the frontend-owned English
 * copy for one violation type — the row's `label`, the `description`, and
 * the `solutions` list. Each solution is `{ text, available }`: `text` is
 * the line the user reads and acts on via the normal UI (the panel offers
 * no fix actions), and `available: false` means the UI can't do it yet —
 * the line is still shown, but dimmed with a "(not yet)" marker.
 */
interface JDViolationCopy {
	label: string;
	description: string;
	solutions: Array<{ text: string; available: boolean }>;
}

/**
 * `GET /conversations/:id/validate` (0051) response — report-only, applies
 * nothing. A clean conversation returns `violations: []`; an empty
 * conversation is NOT a violation and also returns `violations: []`.
 */
interface JDValidateResponse {
	violations: Array<JDViolation>;
}

// Conversation
declare function showConversation(
	conversationId: string,
	modelId: string,
): Promise<void>;
declare function syncConversation(conversationId: string): Promise<boolean>;
declare function sendMessage(text: string): Promise<boolean>;
declare function deleteMessage(messageId: string): Promise<void>;
declare function editMessage(messageId: string): Promise<void>;
declare function updateConversationModelDisplay(modelId: string): void;
/**
 * Read-only validation (0055 Inc 1): GET /conversations/:id/validate and
 * render the violations in a `.validation-panel` (refreshed in place when
 * already open — never stacked): translated label + node snippet +
 * translated description + solutions as plain text (no fix actions).
 */
declare function openValidation(): Promise<void>;
/**
 * Append a "Show validation" button to `container` (next to a
 * generation-rejection error display); clicking it opens the read-only
 * validation panel (openValidation).
 */
declare function showValidationAffordance(container: HTMLElement): void;

// --- Run continuation (plan 0099 increment 4) ---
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
 * The pending (unanswered) tool_use blocks at a run leaf (plan 0099 D4): a C
 * (tool_use) leaf — its own tool_uses; an R (tool_result) leaf — the parent
 * C's tool_uses minus the R's answered results; any other role — empty.
 * @param leaf the run's leaf node
 */
declare function pendingToolUses(leaf: Message): Array<{
	id: string;
	name: string;
}>;
/**
 * Whether a tool name is a continuation tool (plan 0099 D6), resolved against
 * the full registry (`JD.state.toolBags`) — matching the backend's
 * `all_specs()` source of truth.
 * @param name the tool name
 */
declare function isContinuationTool(name: string): boolean;
/**
 * Whether a node is a TRUNCATED assistant leaf (plan 0099 D13): a childless
 * assistant (text) node whose stop reason is a token-limit value (`max_tokens`
 * Anthropic / `length` OpenAI). Resumable — `continue` resumes the run
 * (re-injects the truncation notice and re-invokes the LLM in the same run).
 * A terminal assistant A (any other stop_reason) is NOT resumable. Both
 * provider values are checked in ONE place here, mirroring the backend's
 * `StopReason::from_raw == MaxTokens`.
 * @param message the candidate node
 */
declare function isTruncatedALeaf(message: Message): boolean;
/**
 * Whether a raw provider stop/finish reason marks a token-limit truncation
 * (plan 0099 D13): `max_tokens` (Anthropic) or `length` (OpenAI) — the two
 * provider spellings of the backend's `StopReason::MaxTokens`. The ONE place
 * the two literals are checked: `isTruncatedALeaf` (the Continue affordance)
 * and the auto-continue render path (render.js `appendTurn` interior) both
 * delegate here. `null` (absent) is NOT a truncation.
 * @param stopReason the raw stop reason (null when absent)
 */
declare function isTruncatedStopReason(stopReason: string | null): boolean;
/**
 * Determine whether a node is a continuable run leaf and, if so, the run_id to
 * send (plan 0099 D4 / D13): a childless U leaf → `{runId: null}` (start the
 * run); a C/R leaf → `{runId: run_id}`; a TRUNCATED A leaf (`isTruncatedALeaf`)
 * → `{runId: run_id}` (RESUME the existing run); otherwise (a leaf with
 * children, a TERMINAL assistant A, or another role) → null. The backend is
 * authoritative on legality — this is the affordance's visibility rule only.
 * @param nodeId the candidate node id
 */
declare function continueLeafForNode(nodeId: string): {
	runId: string | null;
} | null;
/**
 * Continue a resumable run leaf (plan 0099 increment 4): derive the
 * JDContinueRequest from the leaf's local state, POST
 * /conversations/:id/continue, stream the run (live-placing each relayed row
 * via placeRelayedRow), then do the authoritative syncConversation on the
 * final line. A pure continuation pause collects the answer via prompt().
 * The backend is authoritative on legality; any rejection is surfaced
 * verbatim (no generic error).
 * @param nodeId the run's leaf node id (a childless U, or a C/R leaf)
 */
declare function continueRun(nodeId: string): Promise<boolean>;

// --- Window augmentation (conversation) ---
declare interface Window {
	// Conversation
	showConversation(conversationId: string, modelId: string): Promise<void>;
	syncConversation(conversationId: string): Promise<boolean>;
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	editMessage(messageId: string): Promise<void>;
	updateConversationModelDisplay(modelId: string): void;
	openValidation(): Promise<void>;
	showValidationAffordance(container: HTMLElement): void;
	// Run continuation (plan 0099 increment 4)
	messageFromWireRow(row: JDWireMessage): Message;
	placeRelayedRow(row: JDWireMessage): void;
	pendingToolUses(leaf: Message): Array<{ id: string; name: string }>;
	isContinuationTool(name: string): boolean;
	isTruncatedStopReason(stopReason: string | null): boolean;
	isTruncatedALeaf(message: Message): boolean;
	continueLeafForNode(nodeId: string): { runId: string | null } | null;
	continueRun(nodeId: string): Promise<boolean>;
}
