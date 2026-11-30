/// <reference path="./global.d.ts" />

/**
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

let deriveAbortController = /** @type {AbortController | null} */ (null);
let saveAbortController = /** @type {AbortController | null} */ (null);

// Minimum-duration "Loading…" reveal (plan 0144): the notice bar is only
// shown if the load is still in flight after this delay, so a fast local
// load never flashes it (and never shifts the layout).
const LOADING_NOTICE_DELAY_MS = 200;

/** @type {number | null} */
let loadNoticeTimer = null;
// True once the armed timer has fired and the "Loading…" bar is up.
let loadNoticeRevealed = false;

/**
 * Cancel a pending deferred load-notice reveal (no-op if none is armed).
 * Called before writing the final status on every settlement path, so a
 * fast load's timer never fires late and clobbers the result.
 */
function cancelLoadNoticeTimer() {
	if (loadNoticeTimer !== null) {
		clearTimeout(loadNoticeTimer);
		loadNoticeTimer = null;
	}
}

/**
 * @param {unknown} err
 * @returns {boolean}
 */
function isAbortError(err) {
	return err instanceof DOMException && err.name === "AbortError";
}

/**
 * @param {JDBackgroundState} slot
 * @param {JDUserBackgroundRow} row
 */
function applyBackgroundRowMeta(slot, row) {
	slot.derivedFromModel = row.derived_from_model;
	slot.derivedAt = row.derived_at;
	slot.draft = row.draft;
}

async function loadBackground() {
	const slot = JD.state.background;
	// Clear any pending deferred reveal from a prior call before any exit
	// path, including the early return below (a stale reveal must never
	// fire after this call has settled).
	cancelLoadNoticeTimer();
	if (slot.saving || slot.deriveStatus === "pending") {
		renderBackgroundView();
		return;
	}
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	loadNoticeRevealed = false;
	loadNoticeTimer = setTimeout(() => {
		loadNoticeTimer = null;
		loadNoticeRevealed = true;
		setBackgroundStatus("notice", "Loading…");
	}, LOADING_NOTICE_DELAY_MS);
	try {
		const response = await jdFetch(api("/user-background"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			cancelLoadNoticeTimer();
			setBackgroundStatus("error", `Load failed: ${errMsg}`);
			console.error("loadBackground failed:", errMsg);
			return;
		}
		const data = /** @type {JDUserBackgroundRow} */ (await response.json());
		const dirty =
			(textarea ? textarea.value : "") !== slot.loadedValue || slot.dirty;
		if (
			dirty &&
			!confirm(
				"The background editor has unsaved changes. Reload the saved background (unsaved changes will be lost)?",
			)
		) {
			applyBackgroundRowMeta(slot, data);
			// The skip notice is a *final* message: show it immediately when
			// the bar is already up (slow load), otherwise defer its reveal
			// behind the same minimum duration so it doesn't flash for a
			// fast load.
			const skipMessage =
				"Reload skipped — the editor keeps your unsaved changes.";
			if (loadNoticeRevealed) {
				setBackgroundStatus("notice", skipMessage);
			} else {
				cancelLoadNoticeTimer();
				loadNoticeTimer = setTimeout(() => {
					loadNoticeTimer = null;
					setBackgroundStatus("notice", skipMessage);
				}, LOADING_NOTICE_DELAY_MS);
			}
			renderBackgroundView();
			return;
		}
		if (textarea) textarea.value = data.content;
		slot.loadedValue = data.content;
		slot.dirty = false;
		applyBackgroundRowMeta(slot, data);
		cancelLoadNoticeTimer();
		setBackgroundStatus("notice", "");
		renderBackgroundView();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		cancelLoadNoticeTimer();
		setBackgroundStatus("error", `Load failed: ${msg}`);
		console.error("loadBackground failed:", err);
	}
}

async function saveBackground() {
	const slot = JD.state.background;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	if (slot.saving || slot.deriveStatus === "pending") return;
	if (slot.draft !== null) {
		setBackgroundStatus(
			"error",
			"A derived draft is pending — apply or discard it before saving.",
		);
		renderBackgroundView();
		return;
	}
	const validateEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("background-validate")
	);
	const validate = validateEl ? validateEl.checked : true;
	const modelId = getCalibrationModelId();
	if (validate && modelId === "") {
		setBackgroundStatus(
			"error",
			"Validation requires a model — pick one in the top bar (or turn Validate off).",
		);
		renderBackgroundView();
		return;
	}
	const content = textarea ? textarea.value : "";
	setBackgroundStatus("notice", "Saving…");
	slot.saving = true;
	saveAbortController = new AbortController();
	renderBackgroundView();
	try {
		/** @type {JDUserBackgroundUpdateRequest} */
		const body = {
			content,
			validate,
			generate_reasoning: JD.state.generateReasoning,
		};
		if (modelId !== "") body.model_id = modelId;
		if (slot.applied && slot.appliedModel !== null)
			body.applied_model = slot.appliedModel;
		const response = await jdFetch(api("/user-background"), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
			signal: saveAbortController.signal,
		});
		if (response.status === 204) {
			slot.dirty = false;
			setBackgroundStatus("notice", "Already saved.");
			return;
		}
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setBackgroundStatus(
				"error",
				`Save failed (HTTP ${response.status}): ${errMsg}`,
			);
			console.error("saveBackground failed:", errMsg);
			return;
		}
		const row = /** @type {JDUserBackgroundRow} */ (await response.json());
		if (textarea) textarea.value = row.content;
		slot.loadedValue = row.content;
		slot.dirty = false;
		applyBackgroundRowMeta(slot, row);
		const savedMessage =
			typeof row.total_questions === "number" && row.total_questions > 0
				? `Saved. ${row.included_questions}/${row.total_questions} questions were included.`
				: "Saved.";
		setBackgroundStatus("notice", savedMessage);
	} catch (err) {
		if (isAbortError(err)) {
			setBackgroundStatus(
				"notice",
				"Save stopped — resyncing from the server (the editor keeps your text).",
			);
			await resyncBackgroundRow();
			return;
		}
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus("error", `Save failed: ${msg}`);
		console.error("saveBackground failed:", err);
	} finally {
		slot.saving = false;
		saveAbortController = null;
		renderBackgroundView();
	}
}

async function resyncBackgroundRow() {
	const slot = JD.state.background;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	try {
		const response = await jdFetch(api("/user-background"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setBackgroundStatus(
				"error",
				`Resync failed (HTTP ${response.status}): ${errMsg}`,
			);
			console.error("resyncBackgroundRow failed:", errMsg);
			return;
		}
		const row = /** @type {JDUserBackgroundRow} */ (await response.json());
		slot.loadedValue = row.content;
		slot.dirty = (textarea ? textarea.value : "") !== row.content;
		applyBackgroundRowMeta(slot, row);
		renderBackgroundView();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus("error", `Resync failed: ${msg}`);
		console.error("resyncBackgroundRow failed:", err);
	}
}

function getCalibrationModelId() {
	const select = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	return select ? select.value : "";
}

async function handleBackgroundDerive() {
	setBackgroundStatus("notice", "");
	const slot = JD.state.background;
	if (slot.deriveStatus === "pending" || slot.saving) return;
	const modelId = getCalibrationModelId();
	if (modelId === "") {
		slot.deriveError = "No default model selected — pick one in the top bar.";
		slot.deriveStatus = "error";
		renderBackgroundView();
		return;
	}
	slot.draft = null;
	slot.applied = false;
	slot.appliedModel = null;
	slot.deriveStatus = "pending";
	slot.deriveError = "";
	deriveAbortController = new AbortController();
	renderBackgroundView();
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const background = textarea ? textarea.value : "";
	try {
		/** @type {JDCalibrationDeriveRequest} */
		const body = {
			model_id: modelId,
			background,
			generate_reasoning: JD.state.generateReasoning,
			cache_ttl: JD.state.cacheTtl,
		};
		const response = await jdFetch(api("/calibration/derive"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
			signal: deriveAbortController.signal,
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
		slot.draft = { text: data.draft, model: data.model_id };
		slot.deriveStatus = "done";
		renderBackgroundView();
	} catch (err) {
		if (isAbortError(err)) {
			slot.deriveStatus = "idle";
			slot.deriveError = "";
			setBackgroundStatus("notice", "Derive stopped.");
			await resyncBackgroundRow();
			return;
		}
		const msg = err instanceof Error ? err.message : String(err);
		slot.deriveError = `Re-derive failed: ${msg}`;
		slot.deriveStatus = "error";
		console.error("handleBackgroundDerive failed:", err);
		renderBackgroundView();
	}
}

function renderBackgroundDraft() {
	const draft = JD.state.background.draft;
	const overlay = /** @type {HTMLElement | null} */ (
		document.getElementById("background-draft-overlay")
	);
	const draftText = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("background-draft-text")
	);
	const draftModel = /** @type {HTMLElement | null} */ (
		document.getElementById("background-draft-model")
	);
	if (!overlay) return;
	if (draft !== null) {
		overlay.hidden = false;
		if (draftText) draftText.value = draft.text;
		if (draftModel) draftModel.innerText = `Derived with ${draft.model}`;
	} else {
		overlay.hidden = true;
		if (draftText) draftText.value = "";
		if (draftModel) draftModel.innerText = "";
	}
}

function renderBackgroundProvenance() {
	const slot = JD.state.background;
	const el = /** @type {HTMLElement | null} */ (
		document.getElementById("background-provenance")
	);
	if (!el) return;
	const prov =
		slot.derivedFromModel === null
			? /** @type {{ label: string, title: string }} */ ({
					label: "user",
					title: "",
				})
			: formatCalibrationProvenance(slot.derivedFromModel);
	el.innerText = prov.label;
	el.title = prov.title;
}

async function applyBackgroundDraft() {
	const slot = JD.state.background;
	const draft = slot.draft;
	if (draft === null) return;
	if (slot.deriveStatus === "pending" || slot.saving) return;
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
			return;
		}
		textarea.value = draft.text;
	}
	slot.applied = true;
	slot.appliedModel = draft.model;
	slot.dirty = true;
	setBackgroundStatus("notice", "Applying draft (resolving)…");
	try {
		const response = await jdFetch(api("/calibration/derive/resolve"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({}),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setBackgroundStatus(
				"error",
				`Draft apply failed to resolve (HTTP ${response.status}): ${errMsg} — the draft is still pending; apply or discard it again (save stays blocked).`,
			);
			console.error("applyBackgroundDraft failed:", errMsg);
			renderBackgroundView();
			return;
		}
		const resolve = /** @type {JDCalibrationResolveResponse} */ (
			await response.json()
		);
		if (!resolve.ok) {
			setBackgroundStatus(
				"error",
				"Draft resolve returned ok=false — the draft may still be pending; reload the page.",
			);
			console.error("applyBackgroundDraft: resolve returned ok=false");
			renderBackgroundView();
			return;
		}
		slot.draft = null;
		setBackgroundStatus(
			"notice",
			"Draft applied to the editor — review, then Save to persist.",
		);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus(
			"error",
			`Draft apply failed to resolve: ${msg} — the draft is still pending; apply or discard it again (save stays blocked).`,
		);
		console.error("applyBackgroundDraft failed:", err);
	}
	renderBackgroundView();
}

async function discardBackgroundDraft() {
	const slot = JD.state.background;
	if (slot.draft === null) return;
	if (slot.deriveStatus === "pending" || slot.saving) return;
	setBackgroundStatus("notice", "Discarding draft (resolving)…");
	try {
		const response = await jdFetch(api("/calibration/derive/resolve"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({}),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setBackgroundStatus(
				"error",
				`Draft discard failed to resolve (HTTP ${response.status}): ${errMsg} — the draft is still pending; apply or discard it again (save stays blocked).`,
			);
			console.error("discardBackgroundDraft failed:", errMsg);
			renderBackgroundView();
			return;
		}
		const resolve = /** @type {JDCalibrationResolveResponse} */ (
			await response.json()
		);
		if (!resolve.ok) {
			setBackgroundStatus(
				"error",
				"Draft resolve returned ok=false — the draft may still be pending; reload the page.",
			);
			console.error("discardBackgroundDraft: resolve returned ok=false");
			renderBackgroundView();
			return;
		}
		slot.draft = null;
		slot.applied = false;
		slot.appliedModel = null;
		setBackgroundStatus(
			"notice",
			"Draft discarded — the saved background is unchanged.",
		);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus(
			"error",
			`Draft discard failed to resolve: ${msg} — the draft is still pending; apply or discard it again (save stays blocked).`,
		);
		console.error("discardBackgroundDraft failed:", err);
	}
	renderBackgroundView();
}

function stopBackgroundDerive() {
	deriveAbortController?.abort();
}

function stopBackgroundSave() {
	saveAbortController?.abort();
}

function renderBackgroundView() {
	const slot = JD.state.background;
	const qSlot = JD.state.calibrationQuestions;
	const mainPane = document.getElementById("background-main-pane");
	const questionsPane = document.getElementById("background-questions-pane");
	if (mainPane) mainPane.hidden = qSlot.visible;
	if (questionsPane) questionsPane.hidden = !qSlot.visible;
	// Hide the wrapper as a unit, not the boxes: the boxes' hidden/message
	// state is background-page state driven by setBackgroundStatus — hiding
	// them directly would clobber it, and it must survive the trip back from
	// the questions subpage.
	const statusRow = document.getElementById("background-status-row");
	if (statusRow) statusRow.hidden = qSlot.visible;
	const entryBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("background-questions-btn")
	);
	if (entryBtn) {
		entryBtn.hidden = qSlot.visible;
		const navRow = entryBtn.parentElement;
		if (navRow) navRow.hidden = qSlot.visible;
	}
	const derivePending = document.getElementById("background-derive-pending");
	if (derivePending) derivePending.hidden = slot.deriveStatus !== "pending";
	const deriveStop = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("background-derive-stop")
	);
	if (deriveStop) deriveStop.hidden = slot.deriveStatus !== "pending";
	const deriveErr = document.getElementById("background-derive-error");
	if (deriveErr) {
		deriveErr.hidden = slot.deriveStatus !== "error";
		if (slot.deriveStatus === "error") deriveErr.innerText = slot.deriveError;
	}
	const deriveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("background-derive-btn")
	);
	if (deriveBtn)
		deriveBtn.disabled = slot.deriveStatus === "pending" || slot.saving;
	const saveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("save-background-btn")
	);
	if (saveBtn) {
		saveBtn.disabled =
			slot.saving || slot.deriveStatus === "pending" || slot.draft !== null;
	}
	const saveStop = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("background-save-stop")
	);
	if (saveStop) saveStop.hidden = !slot.saving;
	renderBackgroundProvenance();
	renderBackgroundDraft();
	window.renderQuestionsView();
}

window.loadBackground = loadBackground;
window.saveBackground = saveBackground;
window.renderBackgroundView = renderBackgroundView;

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

const deriveStopBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("background-derive-stop")
);
if (deriveStopBtn) deriveStopBtn.onclick = stopBackgroundDerive;

const saveStopBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("background-save-stop")
);
if (saveStopBtn) saveStopBtn.onclick = stopBackgroundSave;
