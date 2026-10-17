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
 * The pending ask_calibration tool_use at a run leaf (plan 0048 inc 3b, D2):
 * when the leaf is paused on a SINGLE ask_calibration continuation tool_use
 * (exactly one pending tool_use, named `ask_calibration`), returns its id plus
 * the model-composed `question` and `choices` read from the block's `input`
 * (the ask_calibration input_schema is `{question: string, choices: string[]}`).
 * null otherwise — no pending tool, a different tool, or a mixed/multi-tool
 * pause (those keep the generic Continue/prompt flow). A missing or mistyped
 * `input` field degrades to empty (question `""` / no choices) — no invented
 * default. Drives the inline answer form at the continuation point (render.js
 * `appendRunCard`'s C/R terminal branch).
 * @param leaf the run's leaf node (a C or R leaf)
 */
declare function pendingAskCalibration(leaf: Message): {
	id: string;
	question: string;
	choices: string[];
} | null;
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
 * send (plan 0099 D4 / D13): a U with NO RUN-HEAD children (children with
 * `run_id !== null`) → `{runId: null}` (start the run — a chat-flow synthetic
 * notice, run_id NULL, is a staleness marker and NOT a run head, so it does
 * not block startability); a C/R leaf → `{runId: run_id}`; a TRUNCATED A leaf
 * (`isTruncatedALeaf`) → `{runId: run_id}` (RESUME the existing run); a
 * CHILDLESS notice (`role === "synthetic"`) parented on a U whose run_id is
 * NULL (legacy chat-flow) OR `r_${U.id}` (the first-class user-run N, the run's
 * head-reference token — plan 0102) → `{runId: null}` (the `[U, N]` USER RUN —
 * the N is the run's leaf, and continue starts the run FROM THE U, so
 * run_id = null — plan 0099 inc 7, N4/B); otherwise (a non-U leaf with
 * children, a TERMINAL assistant A, a branch-flow notice, the 0016-backfill
 * `r_${N.id}` shape, or another role) → null. Leaf-ness is role-scoped (plan
 * 0099 inc 7, N4): a run head is a child with `run_id !== null`, so a childless
 * chat-flow notice is a leaf even though it is a synthetic. A branch-flow
 * notice (run_id set to something other than the head-reference token) is a
 * run MEMBER, never a standalone leaf — it must be reached through its run's
 * leaf. The backend is authoritative on legality — this is the affordance's
 * visibility rule only.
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
 * @param nodeId the run's leaf node id (a childless U, a C/R leaf, or a
 * `[U, N]` user-run notice leaf — a childless notice parented on a U, run_id
 * NULL (legacy) or `r_${U.id}` (first-class), which starts the run from the U)
 * @param preAnswer a pre-supplied continuation answer (plan 0048 inc 3b, D2):
 * the inline ask_calibration form sends the chosen answer (a choice label /
 * free-form text / the literal `[skipped]`) verbatim here, bypassing the
 * prompt(). When omitted, the prompt() flow collects it (the generic Continue
 * button). The backend remains authoritative on legality.
 */
declare function continueRun(
	nodeId: string,
	preAnswer?: JDContinuationAnswer,
): Promise<boolean>;

// --- Window augmentation (conversation) ---
declare interface Window {
	// Conversation
	showConversation(conversationId: string, modelId: string): Promise<void>;
	syncConversation(conversationId: string): Promise<boolean>;
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	deleteNode(nodeId: string): Promise<void>;
	editMessage(messageId: string): Promise<void>;
	updateConversationModelDisplay(modelId: string): void;
	openValidation(): Promise<void>;
	showValidationAffordance(container: HTMLElement): void;
	// Run continuation (plan 0099 increment 4)
	messageFromWireRow(row: JDWireMessage): Message;
	placeRelayedRow(row: JDWireMessage): void;
	pendingToolUses(leaf: Message): Array<{ id: string; name: string }>;
	isContinuationTool(name: string): boolean;
	pendingAskCalibration(leaf: Message): {
		id: string;
		question: string;
		choices: string[];
	} | null;
	isTruncatedStopReason(stopReason: string | null): boolean;
	isTruncatedALeaf(message: Message): boolean;
	continueLeafForNode(nodeId: string): { runId: string | null } | null;
	continueRun(
		nodeId: string,
		preAnswer?: JDContinuationAnswer,
	): Promise<boolean>;
}
