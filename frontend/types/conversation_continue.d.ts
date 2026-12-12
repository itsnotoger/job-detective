declare function pendingToolUses(leaf: Message): Array<{
	id: string;
	name: string;
}>;
declare function isContinuationTool(name: string): boolean;
declare function pendingAskCalibration(leaf: Message): {
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
} | null;
declare function pendingAskCalibrations(leaf: Message): Array<{
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
}>;
declare function isTruncatedALeaf(message: Message): boolean;
declare function isTruncatedStopReason(stopReason: string | null): boolean;
/**
 * Determine whether a node is a continuable run leaf and, if so, the run_id
 * to send: a U with NO RUN-HEAD children (children with `run_id !== null`)
 * → `{runId: null}` (start the run - a chat-flow synthetic notice, run_id
 * NULL, is a staleness marker and NOT a run head, so it does not block
 * startability); a C/R leaf → `{runId: run_id}`; a TRUNCATED A leaf
 * (`isTruncatedALeaf`) → `{runId: run_id}` (RESUME the existing run); a
 * CHILDLESS notice (`role === "synthetic"`) parented on a U whose run_id is
 * NULL (legacy chat-flow) OR `r_${U.id}` (the first-class user-run N, the
 * run's head-reference token) → `{runId: null}` (the `[U, N]` USER RUN -
 * continue starts the run FROM THE U, so run_id = null); otherwise (a
 * non-U leaf with children, a TERMINAL assistant A, a branch-flow notice,
 * the `r_${N.id}` backfill shape, or another role) → null. Leaf-ness is
 * role-scoped: a run head is a child with `run_id !== null`, so a childless
 * chat-flow notice is a leaf even though it is a synthetic. A branch-flow
 * notice (run_id set to something other than the head-reference token) is a
 * run MEMBER, never a standalone leaf - it must be reached through its
 * run's leaf. The backend is authoritative on legality - this is the
 * affordance's visibility rule only.
 */
declare function continueLeafForNode(nodeId: string): {
	runId: string | null;
} | null;
/**
 * @param preAnswers pre-answers for the pending calibration asks; `"[skipped]"`
 *   is the literal wire value used when the user skips a question (produced by
 *   frontend/multi_input_bar.js).
 */
declare function continueRun(
	nodeId: string,
	preAnswers?: Array<JDContinuationAnswer>,
): Promise<boolean>;

declare interface Window {
	pendingToolUses(leaf: Message): Array<{ id: string; name: string }>;
	isContinuationTool(name: string): boolean;
	pendingAskCalibration(leaf: Message): {
		id: string;
		question: string;
		choices: string[];
		preamble: string;
		tab_name: string;
	} | null;
	pendingAskCalibrations(leaf: Message): Array<{
		id: string;
		question: string;
		choices: string[];
		preamble: string;
		tab_name: string;
	}>;
	isTruncatedStopReason(stopReason: string | null): boolean;
	isTruncatedALeaf(message: Message): boolean;
	continueLeafForNode(nodeId: string): { runId: string | null } | null;
	continueRun(
		nodeId: string,
		preAnswers?: Array<JDContinuationAnswer>,
	): Promise<boolean>;
}
