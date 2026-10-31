/// <reference path="./global.d.ts" />
/**
 * User-background page (0042 Inc 6; 0048 inc 2 D7/D8): the editor (load/save
 * via GET/PUT /user-background) and the derive/re-derive flow (a manual
 * Re-derive button proposes an updated background as a "Draft (unsaved)"
 * overlay, applied/discarded by the user).
 *
 * This page is also the host of the calibration questions subpage (see
 * calibration.js, 0048 inc 2 D7): `renderBackgroundView` drives the
 * main/questions pane mutual exclusion and delegates the questions pane to
 * window.renderQuestionsView.
 *
 * The old localStorage image-URL behavior (which stored the string "undefined"
 * and set the page background) is gone — it was the wrong feature.
 *
 * State lives in JD.state.background (D8): the editor's clean baseline + dirty
 * flag, and the derive draft. `renderBackgroundDraft` / `applyBackgroundDraft` /
 * `discardBackgroundDraft` are internal (wired via onclick in this file) — the
 * page's single public render entry is renderBackgroundView.
 */

/**
 * Set the background status boxes — the single source of truth for the
 * page-level status (0121 R11-ext; replaces the old plain #background-status
 * span). `box` is "notice" (amber .view-notice: info/success) or "error"
 * (red .view-error: load/save failure). Only one box is ever visible: setting
 * one hides the other, so there is no partial/double status. An empty
 * `message` hides the target box.
 *
 * @param {"notice" | "error"} box
 * @param {string} message
 */
function setBackgroundStatus(box, message) {
	const notice = document.getElementById("background-notice");
	const error = document.getElementById("background-error");
	if (box === "error") {
		if (error) {
			error.hidden = message === "";
			error.innerText = message;
		}
		if (notice) notice.hidden = true;
	} else {
		if (notice) {
			notice.hidden = message === "";
			notice.innerText = message;
		}
		if (error) error.hidden = true;
	}
}

/**
 * Load the stored user background (GET /user-background → {content}) into the
 * editor textarea. Called when the Background page is opened. Refuses to
 * silently clobber unsaved editor changes — confirms first. 0121 Inc 5: the
 * "Loading…" notice is transient — it clears on success (an empty message
 * hides the box); only the failure paths keep a box.
 */
async function loadBackground() {
	const slot = JD.state.background;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	setBackgroundStatus("notice", "Loading…");
	try {
		const response = await fetch(api("/user-background"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setBackgroundStatus("error", `Load failed: ${errMsg}`);
			console.error("loadBackground failed:", errMsg);
			return;
		}
		const data = /** @type {{ content: string }} */ (await response.json());
		const dirty =
			(textarea ? textarea.value : "") !== slot.loadedValue || slot.dirty;
		if (
			dirty &&
			!confirm(
				"The background editor has unsaved changes. Reload the saved background (unsaved changes will be lost)?",
			)
		) {
			setBackgroundStatus(
				"notice",
				"Reload skipped — the editor keeps your unsaved changes.",
			);
			return;
		}
		if (textarea) textarea.value = data.content;
		slot.loadedValue = data.content;
		slot.dirty = false;
		// 0121 Inc 5: the "Loading…" notice is transient — on success the box
		// clears (an empty message hides the box); only failures keep a box.
		setBackgroundStatus("notice", "");
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus("error", `Load failed: ${msg}`);
		console.error("loadBackground failed:", err);
	}
}

/**
 * Save the editor's current value via PUT /user-background {content}.
 * Shows success or the raw error detail (no obfuscation, no fallbacks).
 */
async function saveBackground() {
	const slot = JD.state.background;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const content = textarea ? textarea.value : "";
	setBackgroundStatus("notice", "Saving…");
	try {
		const response = await fetch(api("/user-background"), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ content }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setBackgroundStatus(
				"error",
				`Save failed (HTTP ${response.status}): ${errMsg}`,
			);
			console.error("saveBackground failed:", errMsg);
			return;
		}
		setBackgroundStatus("notice", "Saved.");
		// The editor now matches the server — it is clean again.
		slot.loadedValue = content;
		slot.dirty = false;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus("error", `Save failed: ${msg}`);
		console.error("saveBackground failed:", err);
	}
}

// --- 0048 inc 2 D5: the derive/re-derive draft flow (Re-derive button) ---

/**
 * The default model id for the derive call (the top-bar selection). Empty when
 * no model is selected.
 */
function getCalibrationModelId() {
	const select = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	return select ? select.value : "";
}

/**
 * Re-derive the background (POST /calibration/derive → {draft}). Never writes:
 * the result is held as the transient "Draft (unsaved)" overlay for the user to
 * review and apply/discard. Guarded against a concurrent derive.
 *
 * 0109 inc 5 D7: the request carries the editor's current text (`background`)
 * — what the user is looking at — so the draft is computed from that, not from
 * the saved row (the server has no fallback to the DB row).
 *
 * 0121 Inc 5: clears the page status box on entry, so a lingering notice
 * (e.g. "Draft discarded") does not survive a new Derive press (an empty
 * message hides the box — the file's existing clear mechanism).
 */
async function handleBackgroundDerive() {
	setBackgroundStatus("notice", "");
	const slot = JD.state.background;
	if (slot.deriveStatus === "pending") return;
	const modelId = getCalibrationModelId();
	if (modelId === "") {
		slot.deriveError = "No default model selected — pick one in the top bar.";
		slot.deriveStatus = "error";
		renderBackgroundView();
		return;
	}
	slot.deriveStatus = "pending";
	slot.deriveError = "";
	renderBackgroundView();
	// The editor's current text — the single source of what the user is
	// looking at (it equals loadedValue when not dirty). Same convention as
	// saveBackground: textarea ? textarea.value : "".
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const background = textarea ? textarea.value : "";
	try {
		const response = await fetch(api("/calibration/derive"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ model_id: modelId, background }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.deriveError = `Re-derive failed (HTTP ${response.status}): ${errMsg}`;
			slot.deriveStatus = "error";
			console.error("handleBackgroundDerive failed:", errMsg);
			renderBackgroundView();
			return;
		}
		const data = /** @type {JDCalibrationDeriveResponse} */ (
			await response.json()
		);
		slot.draft = data.draft;
		slot.deriveStatus = "done";
		renderBackgroundView();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.deriveError = `Re-derive failed: ${msg}`;
		slot.deriveStatus = "error";
		console.error("handleBackgroundDerive failed:", err);
		renderBackgroundView();
	}
}

/**
 * Render the "Draft (unsaved)" overlay from state (JD.state.background.draft).
 * Shown when a non-empty draft is pending, hidden otherwise. Internal (called
 * from renderBackgroundView); idempotent.
 *
 * The draft is a TRANSIENT, in-memory proposal — it is NOT the editor's value
 * and NOT saved. Persisting happens ONLY via the explicit Save button (PUT
 * /user-background); applying the draft merely copies it into the editor for
 * the user to review and edit.
 */
function renderBackgroundDraft() {
	const draft = JD.state.background.draft;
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
 * hides). Nothing here writes /user-background. Applying replaces the editor's
 * content, so unsaved changes in the editor are confirmed away, never clobbered
 * silently. Internal (wired via onclick).
 */
function applyBackgroundDraft() {
	const slot = JD.state.background;
	const draft = slot.draft;
	if (draft === "") return;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	if (textarea) {
		const dirty = textarea.value !== slot.loadedValue || slot.dirty;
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
	setBackgroundStatus(
		"notice",
		"Draft applied to the editor — review, then Save to persist.",
	);
	// The draft is now in the editor (transient slot cleared → overlay hides).
	slot.draft = "";
	// The editor now holds unsaved content (the applied draft).
	slot.dirty = true;
	renderBackgroundView();
}

/**
 * Discard the pending draft: drop it without touching the editor. No write.
 * Internal (wired via onclick).
 */
function discardBackgroundDraft() {
	const slot = JD.state.background;
	if (slot.draft === "") return;
	slot.draft = "";
	setBackgroundStatus(
		"notice",
		"Draft discarded — the saved background is unchanged.",
	);
	renderBackgroundView();
}

/**
 * Render the user background page (0048 inc 2 D7): drives the main-pane /
 * questions-pane mutual exclusion + the entry nav row's visibility (all via
 * JD.state.calibrationQuestions.visible — 0121 D2 moved the entry button to a
 * header-level row shared by both panes, so it hides with the main pane; 0121 R9
 * hides the WHOLE row, not just the button, since the empty row would still be
 * a flex item and double the gap above the subpage's back row), the derive
 * pending/error indicators + Re-derive button, the page status row (0121 Inc 5:
 * hidden on the subpage), the draft overlay, and delegates the questions pane
 * to window.renderQuestionsView. The single public render entry for the page.
 */
function renderBackgroundView() {
	const slot = JD.state.background;
	const qSlot = JD.state.calibrationQuestions;
	const mainPane = document.getElementById("background-main-pane");
	const questionsPane = document.getElementById("background-questions-pane");
	if (mainPane) mainPane.hidden = qSlot.visible;
	if (questionsPane) questionsPane.hidden = !qSlot.visible;
	// 0121 Inc 5: the page status boxes (below the nav row, outside the main
	// pane) hide as a unit on the questions subpage — they are background-page
	// state and must not appear there. Hiding the wrapper (not the boxes) keeps
	// their message/hidden state intact for the return trip.
	const statusRow = document.getElementById("background-status-row");
	if (statusRow) statusRow.hidden = qSlot.visible;
	const entryBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("background-questions-btn")
	);
	if (entryBtn) {
		entryBtn.hidden = qSlot.visible;
		// 0121 R9: hide the whole nav ROW (not just the button) when the subpage
		// is open. .view is a flex column (shell.css), so flex-item margins do NOT
		// collapse: the empty row's margin-bottom (1rem) would otherwise stack on
		// top of the .view-header's 1rem and open a large gap between the intro
		// and the subpage's back row. Hiding the row removes it from the flex
		// layout entirely, leaving just the header's 1rem above the back row.
		const navRow = entryBtn.parentElement;
		if (navRow) navRow.hidden = qSlot.visible;
	}
	const derivePending = document.getElementById("background-derive-pending");
	if (derivePending) derivePending.hidden = slot.deriveStatus !== "pending";
	const deriveErr = document.getElementById("background-derive-error");
	if (deriveErr) {
		deriveErr.hidden = slot.deriveStatus !== "error";
		if (slot.deriveStatus === "error") deriveErr.innerText = slot.deriveError;
	}
	const deriveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("background-derive-btn")
	);
	if (deriveBtn) deriveBtn.disabled = slot.deriveStatus === "pending";
	renderBackgroundDraft();
	window.renderQuestionsView();
}

window.loadBackground = loadBackground;
window.saveBackground = saveBackground;
window.renderBackgroundView = renderBackgroundView;

// --- Wiring (the draft overlay's Apply / Discard + the Re-derive button). ---
const applyDraftBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("apply-draft-btn")
);
if (applyDraftBtn) applyDraftBtn.onclick = applyBackgroundDraft;

const discardDraftBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("discard-draft-btn")
);
if (discardDraftBtn) discardDraftBtn.onclick = discardBackgroundDraft;

const deriveBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("background-derive-btn")
);
if (deriveBtn) deriveBtn.onclick = handleBackgroundDerive;
