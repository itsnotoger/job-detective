/// <reference path="./global.d.ts" />
/**
 * User-background editor: load/save the LLM user background via the backend.
 *
 * The old localStorage image-URL behavior (which stored the string "undefined"
 * and set the page background) is gone — it was the wrong feature. This now
 * round-trips the real background via GET/PUT /user-background.
 */

// Tracks the editor's "clean" baseline so load/apply can detect unsaved
// changes before overwriting the textarea. backgroundLoadedValue is the last
// value loadBackground wrote (or Save persisted); backgroundDirty covers an
// applied-but-unsaved calibration draft. Together they make "the editor holds
// changes the user has not saved" detectable even mid-flight (a load started
// before the user applied a draft must not clobber it on resolution).
let backgroundLoadedValue = "";
let backgroundDirty = false;

/**
 * Load the stored user background (GET /user-background → {content}) into the
 * editor textarea. Called when the Background view is opened. Refuses to
 * silently clobber unsaved editor changes — confirms first.
 */
async function loadBackground() {
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const statusEl = document.getElementById("background-status");
	if (statusEl) statusEl.innerText = "Loading…";
	try {
		const response = await fetch(api("/user-background"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			if (statusEl) statusEl.innerText = `Load failed: ${errMsg}`;
			console.error("loadBackground failed:", errMsg);
			return;
		}
		const data = /** @type {{ content: string }} */ (await response.json());
		const dirty =
			(textarea ? textarea.value : "") !== backgroundLoadedValue ||
			backgroundDirty;
		if (
			dirty &&
			!confirm(
				"The background editor has unsaved changes. Reload the saved background (unsaved changes will be lost)?",
			)
		) {
			if (statusEl)
				statusEl.innerText =
					"Reload skipped — the editor keeps your unsaved changes.";
			return;
		}
		if (textarea) textarea.value = data.content;
		backgroundLoadedValue = data.content;
		backgroundDirty = false;
		if (statusEl) statusEl.innerText = "";
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		if (statusEl) statusEl.innerText = `Load failed: ${msg}`;
		console.error("loadBackground failed:", err);
	}
}

/**
 * Save the editor's current value via PUT /user-background {content}.
 * Shows success or the raw error detail (no obfuscation, no fallbacks).
 */
async function saveBackground() {
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const statusEl = document.getElementById("background-status");
	const content = textarea ? textarea.value : "";
	if (statusEl) statusEl.innerText = "Saving…";
	try {
		const response = await fetch(api("/user-background"), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ content }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			if (statusEl)
				statusEl.innerText = `Save failed (HTTP ${response.status}): ${errMsg}`;
			console.error("saveBackground failed:", errMsg);
			return;
		}
		if (statusEl) statusEl.innerText = "Saved.";
		// The editor now matches the server — it is clean again.
		backgroundLoadedValue = content;
		backgroundDirty = false;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		if (statusEl) statusEl.innerText = `Save failed: ${msg}`;
		console.error("saveBackground failed:", err);
	}
}

// --- 0036: the "Draft (unsaved)" overlay (Calibration's derived background) ---

/**
 * Render the "Draft (unsaved)" overlay in the Background view from state
 * (JD.state.calibration.draft). Shown when a non-empty draft is pending, hidden
 * otherwise. Idempotent: safe to call on every Background view show.
 *
 * The draft is a TRANSIENT, in-memory proposal — it is NOT the editor's value
 * and NOT saved. "Unsaved" is made unambiguous by the separate, clearly-labeled
 * region and the note. Persisting happens ONLY via the explicit Save button
 * (PUT /user-background); applying the draft merely copies it into the editor
 * for the user to review and edit.
 */
function renderBackgroundDraft() {
	const draft = JD.state.calibration.draft;
	const overlay = /** @type {HTMLElement | null} */ (
		document.getElementById("background-draft-overlay")
	);
	const draftText = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("background-draft-text")
	);
	if (!overlay) return;
	if (draft !== "") {
		overlay.hidden = false;
		if (draftText) draftText.value = draft;
	} else {
		overlay.hidden = true;
		if (draftText) draftText.value = "";
	}
}

/**
 * Apply the pending draft: copy it into the main background editor textarea for
 * the user to review and edit, then clear the transient draft (the overlay
 * hides). Saving is still the user's explicit Save button — nothing here writes
 * /user-background. Applying replaces the editor's content, so unsaved changes
 * in the editor are confirmed away, never clobbered silently.
 */
function applyBackgroundDraft() {
	const slot = JD.state.calibration;
	const draft = slot.draft;
	if (draft === "") return;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	if (textarea) {
		const dirty = textarea.value !== backgroundLoadedValue || backgroundDirty;
		if (
			dirty &&
			!confirm(
				"The background editor has unsaved changes. Replace them with the derived draft?",
			)
		) {
			return; // the draft stays pending — retry, edit, or discard it
		}
		textarea.value = draft;
	}
	const statusEl = document.getElementById("background-status");
	if (statusEl)
		statusEl.innerText =
			"Draft applied to the editor — review, then Save to persist.";
	// The draft is now in the editor (transient slot cleared → overlay hides).
	slot.draft = "";
	// The editor now holds unsaved content (the applied draft).
	backgroundDirty = true;
	renderBackgroundDraft();
}

/**
 * Discard the pending draft: drop it without touching the editor. No write.
 */
function discardBackgroundDraft() {
	const slot = JD.state.calibration;
	if (slot.draft === "") return;
	slot.draft = "";
	const statusEl = document.getElementById("background-status");
	if (statusEl)
		statusEl.innerText = "Draft discarded — the saved background is unchanged.";
	renderBackgroundDraft();
}

window.loadBackground = loadBackground;
window.saveBackground = saveBackground;
window.renderBackgroundDraft = renderBackgroundDraft;
window.applyBackgroundDraft = applyBackgroundDraft;
window.discardBackgroundDraft = discardBackgroundDraft;

// --- Wiring (the overlay's Apply / Discard buttons). ---
const applyDraftBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("apply-draft-btn")
);
if (applyDraftBtn) applyDraftBtn.onclick = applyBackgroundDraft;

const discardDraftBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("discard-draft-btn")
);
if (discardDraftBtn) discardDraftBtn.onclick = discardBackgroundDraft;
