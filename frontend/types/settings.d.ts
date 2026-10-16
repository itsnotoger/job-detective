/**
 * settings.d.ts — user background page (settings.js).
 *
 * The user background editor (load/save) and the derive/re-derive flow (a
 * manual Re-derive button proposes an updated background as a draft overlay,
 * applied/discarded by the user). The page is also the host of the questions
 * subpage (see calibration.d.ts) — `renderBackgroundView` drives both panes.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// User background page (0042 Inc 6; 0048 inc 2 D8)
/**
 * User background page state. `loadedValue` is the editor's clean baseline
 * (the last value loadBackground wrote, or Save persisted); `dirty` flags
 * applied-but-unsaved content in the editor. `deriveStatus`/`deriveError`
 * drive the Re-derive flow; `draft` is the derived proposal (NOT saved) shown
 * as the "Draft (unsaved)" overlay — persisted only via an explicit Save.
 */
interface JDBackgroundState {
	/** The editor's clean baseline (last loaded value or Save-persisted value). */
	loadedValue: string;
	/** True when the editor holds applied-but-unsaved content. */
	dirty: boolean;
	/** POST /calibration/derive lifecycle (Re-derive flow). */
	deriveStatus: JDViewStatus;
	/** Raw error detail (meaningful when deriveStatus === "error"). */
	deriveError: string;
	/**
	 * The derived background draft (a proposal, NOT saved). Empty = no pending
	 * draft. Shown as the "Draft (unsaved)" overlay; persisted only via the
	 * user's explicit PUT /user-background.
	 */
	draft: string;
}

// Settings
declare function loadBackground(): void;
declare function saveBackground(): void;
/**
 * Render the user background page from its held state slot (JD.state.background)
 * and the questions subpage slot (JD.state.calibrationQuestions): drives the
 * main/questions pane mutual exclusion, the derive pending/error indicators,
 * the draft overlay, and delegates to window.renderQuestionsView.
 */
declare function renderBackgroundView(): void;

// --- Window augmentation (settings / background) ---
declare interface Window {
	// Settings
	loadBackground(): void;
	saveBackground(): void;
	renderBackgroundView(): void;
}
