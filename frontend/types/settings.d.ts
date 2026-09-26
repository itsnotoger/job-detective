/**
 * settings.d.ts — settings / background (settings.js).
 *
 * The user background editor (load/save) and the transient background draft
 * overlay (derived by the calibration view, shown/edited here).
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// Settings
declare function loadBackground(): void;
declare function saveBackground(): void;

// Calibration (0036) — background draft (settings.js)
/** Render the "Draft (unsaved)" overlay in the Background view from state. */
declare function renderBackgroundDraft(): void;
/** Apply the draft into the main background editor for review/editing. */
declare function applyBackgroundDraft(): void;
/** Discard the transient background draft without touching the editor. */
declare function discardBackgroundDraft(): void;

// --- Window augmentation (settings / background) ---
declare interface Window {
	// Settings
	loadBackground(): void;
	saveBackground(): void;

	// Calibration (0036) — background draft (settings.js)
	renderBackgroundDraft(): void;
	applyBackgroundDraft(): void;
	discardBackgroundDraft(): void;
}
