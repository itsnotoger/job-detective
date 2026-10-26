/**
 * render_cards.d.ts — card rendering (render_cards.js).
 *
 * The neutral full-content fallback box (appendNeutralBox) and the
 * ask_calibration answer-form DOM builder (buildAskCalibrationFormDom, plan
 * 0115). Pulled into the program by `global.d.ts` via a triple-slash
 * reference.
 */

// Render (render_cards.js)
/**
 * Render ONE node as a NEUTRAL FULL-CONTENT box (the ladder's ultimate
 * fallback): the FULL content — `text` blocks as paragraphs, `reasoning`
 * via `buildReasoningEntry`, `tool_use`/`tool_result` via
 * `buildActivityEntry`, any other block type as pretty-printed JSON (nothing
 * is ever hidden) — with the chrome (badge + switch + Edit/Branch/Continue/
 * Fork) attempted in a try/catch so BRANCHING POINTS ARE NEVER LOST (a node
 * that doesn't resolve a full run chain renders without the badge; the chrome
 * error is console.warn'd, never swallowed).
 *
 * The DELETE is DECOUPLED (plan 0099 inc 7, point 3): the box ALWAYS renders a
 * working delete button, even when the rest of the chrome fails to attach. It
 * is a NODE-DELETE by the box's node id (role-AGNOSTIC at the backend — works
 * for any node, including a C/R member deleteMessage would reject).
 */
declare function appendNeutralBox(node: Message, onPath: boolean): void;
/**
 * Render a run's non-U members as ONE assistant card — the run-aware
 * counterpart of `appendTurn`'s card body (see render_cards.js). At a C/R
 * terminal (plan 0115) the card's chrome suppresses Continue when ≥1 pending
 * ask_calibration, and the bar is (re)issued via
 * window.showMultiInputBar / window.hideMultiInputBar. Private helper: called
 * from render_ladder.js, not a window export.
 */
declare function appendRunCard(
	members: Array<Message>,
	onPath: boolean,
): string;
/**
 * Build the ask_calibration answer FORM'S DOM (plan 0115 Inc 2): the
 * `.ask-calibration-form` element (question + choice buttons + the free-form
 * answer surface + the actions row) WITHOUT any submit wiring — the multi
 * input bar's panels reuse it (multi_input_bar.js owns the local per-tab
 * capture and the ONE global submit). Private helper: cross-file global
 * (classic script), not a window export.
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
 * Render a `[U, N]` USER RUN (a first-class run type, plan 0102): a
 * chrome-LESS user card (the U) + the user-run N block (developer-mode only,
 * carrying the leaf chrome) (see render_cards.js). Private helper: called
 * from render_turn.js / render_ladder.js, not a window export.
 */
declare function appendUserRun(
	uNode: Message,
	nNode: Message,
	onPath: boolean,
): string;

// --- Window augmentation (render cards) ---
declare interface Window {
	// Render (render_cards.js)
	appendNeutralBox(node: Message, onPath: boolean): void;
}
