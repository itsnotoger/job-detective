/**
 * conversation_continue.d.ts — run continuation (conversation_continue.js).
 *
 * The pending-tool / truncation predicates and the continue entry points
 * (plan 0099 increment 4). Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

// --- Run continuation (plan 0099 increment 4) ---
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
 * the model-composed `question`/`choices`/`preamble`/`tab_name` read from the
 * block's `input` (the ask_calibration input_schema is `{question: string,
 * choices: string[], preamble?: string, tab_name?: string}`).
 * null otherwise — no pending tool, a different tool, or a mixed/multi-tool
 * pause (those keep the generic Continue flow). A missing or mistyped
 * `input` field degrades to empty (question `""` / no choices) — no invented
 * default. (Plan 0115: the singular's contract is unchanged — it still
 * requires EXACTLY ONE pending tool_use; the multi input bar is driven by
 * the plural below.)
 * @param leaf the run's leaf node (a C or R leaf)
 */
declare function pendingAskCalibration(leaf: Message): {
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
} | null;
/**
 * The pending ask_calibration tool_use blocks at a run leaf (plan 0115):
 * EVERY pending `ask_calibration` tool_use in C order (the block order at
 * the leaf), each with its id plus the model-composed `question`/`choices`.
 * Empty array when the leaf is not paused on any ask_calibration (no pending
 * tool, or a pause whose pending tools are all non-ask — a mixed pause
 * yields ONLY its ask entries; continueRun's pure-pause check governs what
 * may be submitted). A missing/mistyped `input` field degrades to empty —
 * no invented default. Drives the MULTI INPUT BAR (multi_input_bar.js):
 * render_cards.js `appendRunCard`'s C/R terminal branch issues
 * window.showMultiInputBar(terminal.id, askInfos) when non-empty, and
 * window.hideMultiInputBar() when empty.
 * @param leaf the run's leaf node (a C or R leaf)
 */
declare function pendingAskCalibrations(leaf: Message): Array<{
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
}>;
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
 * and the auto-continue render path (render_turn.js `appendTurn` interior)
 * both delegate here. `null` (absent) is NOT a truncation.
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
 * final line. A pure continuation pause with NO pre-supplied answers is a
 * contract violation (plan 0115 OQ3) — surfaced via appendError, `return
 * false`, no prompt() fallback (the multi input bar is the answer UI). The
 * backend is authoritative on legality; any rejection is surfaced verbatim
 * (no generic error).
 * @param nodeId the run's leaf node id (a childless U, a C/R leaf, or a
 * `[U, N]` user-run notice leaf — a childless notice parented on a U, run_id
 * NULL (legacy) or `r_${U.id}` (first-class), which starts the run from the U)
 * @param preAnswers the pre-supplied continuation answers (plan 0115: the
 * multi input bar's ONE global batched submit sends one answer per pending
 * ask_calibration, C order — a choice label / free-form text / the literal
 * `[skipped]` per tab, verbatim). When omitted: an answer-less generic
 * Continue for non-continuation pauses; a pure continuation pause with no
 * answers is the contract violation above. The backend remains authoritative
 * on legality.
 */
declare function continueRun(
	nodeId: string,
	preAnswers?: Array<JDContinuationAnswer>,
): Promise<boolean>;

// --- Window augmentation (run continuation) ---
declare interface Window {
	// Run continuation (plan 0099 increment 4)
	pendingToolUses(leaf: Message): Array<{ id: string; name: string }>;
	isContinuationTool(name: string): boolean;
	pendingAskCalibration(leaf: Message): {
		id: string;
		question: string;
		choices: string[];
	} | null;
	pendingAskCalibrations(
		leaf: Message,
	): Array<{ id: string; question: string; choices: string[] }>;
	isTruncatedStopReason(stopReason: string | null): boolean;
	isTruncatedALeaf(message: Message): boolean;
	continueLeafForNode(nodeId: string): { runId: string | null } | null;
	continueRun(
		nodeId: string,
		preAnswers?: Array<JDContinuationAnswer>,
	): Promise<boolean>;
}
