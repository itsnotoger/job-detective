/**
 * multi_input_bar.d.ts — the MULTI INPUT BAR (multi_input_bar.js, plan 0115).
 *
 * One bar in the `#composer` slot REPLACING the input row while the visible
 * run is paused on ask_calibration call(s): one tab per pending call (C
 * order; the tab bar is HIDDEN at N=1), LOCAL per-tab capture (choice /
 * free-form / Skip), and the ONE global (batched) submit via `#send-btn`
 * (submitMultiInputBar → continueRun with `answers` in C order). Pulled into
 * the program by `global.d.ts` via a triple-slash reference.
 */

// --- The multi input bar (plan 0115) ---
/**
 * Show the multi input bar for a run paused on ask_calibration call(s)
 * (plan 0115): builds the bar (tab bar when N>1 + one panel per pending
 * call, each a buildAskCalibrationFormDom with local capture wired) in the
 * `#composer` slot, HIDES `#message-input` (the bar REPLACES the input row —
 * `#send-btn` stays the ONE global submit), and activates the first tab.
 * The bar is rebuilt from scratch on each call (local captures reset,
 * mirroring a reload). Throws when `#composer` is missing (contract
 * violation — no silent skip).
 * @param terminalId the paused run's terminal (C or R) node id — the
 * continueRun target on submit
 * @param askInfos the pending ask_calibration infos in C order (from
 * pendingAskCalibrations)
 */
declare function showMultiInputBar(
	terminalId: string,
	askInfos: Array<{
		id: string;
		question: string;
		choices: string[];
		preamble: string;
		tab_name: string;
	}>,
): void;
/**
 * Hide the multi input bar and restore the input row (plan 0115): removes
 * the bar from `#composer`, unhides `#message-input`, resets all bar state.
 * Safe no-op when the bar is not active.
 */
declare function hideMultiInputBar(): void;
/**
 * Whether the multi input bar is currently active (plan 0115) — the visible
 * run is paused on ask_calibration call(s).
 */
declare function isMultiInputBarActive(): boolean;
/**
 * Whether EVERY tab's answer is captured (plan 0115): the bar is ready to
 * submit. False when the bar is not active. Drives `#send-btn`'s disabled
 * state (app.js setSendEnabled, multi-mode branch).
 */
declare function isMultiInputBarReady(): boolean;
/**
 * The bar's ONE global (batched) submit (plan 0115): collects every tab's
 * local capture in C order as `answers` (`{tool_use_id, content}` per pending
 * call) and continues the paused run via continueRun(nodeId, answers).
 * Returns false (no-op) when the bar is inactive or not every tab is
 * answered.
 */
declare function submitMultiInputBar(): Promise<boolean>;

// --- Window augmentation (the multi input bar) ---
declare interface Window {
	// The multi input bar (plan 0115)
	showMultiInputBar(
		terminalId: string,
		askInfos: Array<{
			id: string;
			question: string;
			choices: string[];
			preamble: string;
			tab_name: string;
		}>,
	): void;
	hideMultiInputBar(): void;
	isMultiInputBarActive(): boolean;
	isMultiInputBarReady(): boolean;
	submitMultiInputBar(): Promise<boolean>;
}
