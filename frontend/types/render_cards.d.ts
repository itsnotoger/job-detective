/**
 * Render one node as a NEUTRAL FULL-CONTENT fallback box (the ladder's
 * ultimate fallback). Chrome attach is best-effort - attempted in a
 * try/catch, errors console.warn'd, never swallowed - so a node whose full
 * run chain doesn't resolve still renders with its branching point. The
 * delete button is a role-agnostic node-delete (deleteNode), kept decoupled
 * from the chrome so it always works even when the chrome fails to attach:
 * a degenerate C/R/synthetic node cannot go through deleteMessage (C/R needs
 * a run_id, synthetic is rejected).
 */
declare function appendNeutralBox(node: Message, onPath: boolean): void;
/**
 * Render a run's non-U members as ONE assistant card - the run-aware
 * counterpart of `appendTurn`'s card body. `appendTurn` is the source of
 * truth for that card body; keep the two in sync. At a C/R terminal the
 * card suppresses Edit/Fork: a run in progress has nothing to edit or fork
 * mid-run.
 */
declare function appendRunCard(
	members: Array<Message>,
	onPath: boolean,
): string;
/**
 * @param info the ask_calibration info from pendingAskCalibrations (id,
 * question, choices, preamble, tab_name)
 */
declare function buildAskCalibrationFormDom(info: {
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
}): HTMLElement;
/**
 * Render a user run [U, N]: the head U card carries the run's chrome (the
 * mocked set is Edit/Fork/Delete/Continue; Branch stays hidden - DD-7), and
 * the dev-gated notice block hangs under it. The head U's Continue visibility
 * is the DD-3 composition of continueLeafForNode over the U head and its
 * notice child, computed here and handed to the builder via showContinue. In
 * dev mode a measured-geometry connector (drawUserRunConnector, DD-10)
 * bridges the shelf and the notice.
 */
declare function appendUserRun(
	uNode: Message,
	nNode: Message,
	onPath: boolean,
): string;

declare interface Window {
	appendNeutralBox(node: Message, onPath: boolean): void;
}
