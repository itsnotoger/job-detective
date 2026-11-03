/// <reference path="./global.d.ts" />
/**
 * User-background page (0042 Inc 6; 0048 inc 2 D7/D8; 0128 Inc 5 D10): the
 * editor (load/save via GET/PUT /user-background) and the derive/re-derive
 * flow.
 *
 * 0128 Inc 5 (D6/D8/D9/D10): the draft is DB-backed (the row's nested
 * `draft` object — it survives a reload until applied or discarded);
 * apply/discard resolve it server-side (POST /calibration/derive/resolve);
 * the save carries `model_id` (the judging model for the inclusion pass),
 * `applied_model` (the applied draft's model — the session-local applied
 * flag + model become the saved content's provenance), and `validate` (the
 * Validate checkbox, default on, not persisted); the row's provenance
 * renders as a pill inline just after the "Background" section title
 * ("user" / model name — the questions panel's vocabulary, 0128 follow-up);
 * and both long ops (derive, save-with-pass) are stoppable via
 * fetch.abort() — a stop re-GETs the row to resync (the atomic write covers
 * the sub-second race), the editor keeps the user's text either way.
 *
 * This page is also the host of the calibration questions subpage (see
 * calibration.js, 0048 inc 2 D7): `renderBackgroundView` drives the
 * main/questions pane mutual exclusion and delegates the questions pane to
 * window.renderQuestionsView.
 *
 * The old localStorage image-URL behavior (which stored the string "undefined"
 * and set the page background) is gone — it was the wrong feature.
 *
 * State lives in JD.state.background (0048 inc 2 D8; 0128 Inc 5 D10): the
 * editor's clean baseline + dirty flag, the DB-backed derive draft, the
 * row's provenance, the in-flight save flag, and the applied flag + model
 * (session-local — dies on a page reload). `renderBackgroundDraft` /
 * `applyBackgroundDraft` / `discardBackgroundDraft` are internal (wired via
 * onclick in this file) — the page's single public render entry is
 * renderBackgroundView.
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

// --- 0128 Inc 5 D9: stoppable long ops (derive + save-with-pass) ---
// Each in-flight op owns an AbortController; Stop calls abort(). The
// framework drops the sync handler task on client disconnect, the in-flight
// call_llm future is dropped, and the post-call writes never run — a
// stopped/failed op writes nothing (the row's write is atomic). After a stop
// the page re-GETs the row to resync (the atomic write covers the sub-second
// race). There is NO stop endpoint (D9).

/** In-flight derive controller; null when no derive is in flight. */
let deriveAbortController = /** @type {AbortController | null} */ (null);
/** In-flight save controller; null when no save is in flight. */
let saveAbortController = /** @type {AbortController | null} */ (null);

/**
 * True when `err` is a fetch abort (the op was stopped by the user).
 *
 * @param {unknown} err
 * @returns {boolean}
 */
function isAbortError(err) {
	return err instanceof DOMException && err.name === "AbortError";
}

/**
 * Copy the row's provenance + draft fields into the state slot (0128 Inc 5).
 * Direct assignment — no fallbacks: the wire shape and the slot shape agree
 * (string | null on both sides; the nested draft object | null).
 *
 * @param {JDBackgroundState} slot
 * @param {JDUserBackgroundRow} row
 */
function applyBackgroundRowMeta(slot, row) {
	slot.derivedFromModel = row.derived_from_model;
	slot.derivedAt = row.derived_at;
	slot.draft = row.draft;
}

/**
 * Load the stored user background (GET /user-background → the full row:
 * content + provenance + draft) into the editor. Called every time the
 * Background view is shown (app.js switchView). Refuses to silently clobber
 * unsaved editor changes — confirms first. 0128 Inc 5: while a save or
 * derive is in flight the in-flight op owns the page state — render only, no
 * fetch (no clobber/confirm mid-op). 0121 Inc 5: the "Loading…" notice is
 * transient — it clears on success (an empty message hides the box); only
 * the failure paths keep a box.
 */
async function loadBackground() {
	const slot = JD.state.background;
	// 0128 Inc 5 D9: an in-flight op owns the page state — a view switch must
	// not fire a dirty-confirm or clobber the editor mid-op.
	if (slot.saving || slot.deriveStatus === "pending") {
		renderBackgroundView();
		return;
	}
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
		const data = /** @type {JDUserBackgroundRow} */ (await response.json());
		const dirty =
			(textarea ? textarea.value : "") !== slot.loadedValue || slot.dirty;
		if (
			dirty &&
			!confirm(
				"The background editor has unsaved changes. Reload the saved background (unsaved changes will be lost)?",
			)
		) {
			// Keep the editor text, but resync the row's meta: the draft must
			// match the DB (the overlay + the must-choose save gate both read
			// the slot), and the provenance line must match the row.
			applyBackgroundRowMeta(slot, data);
			setBackgroundStatus(
				"notice",
				"Reload skipped — the editor keeps your unsaved changes.",
			);
			renderBackgroundView();
			return;
		}
		if (textarea) textarea.value = data.content;
		slot.loadedValue = data.content;
		slot.dirty = false;
		applyBackgroundRowMeta(slot, data);
		// The applied flag + model are session-local (D5/D6) — a reload of
		// the row never touches them; they die only on a page reload (the
		// slot re-initializes in state.js).
		setBackgroundStatus("notice", "");
		renderBackgroundView();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setBackgroundStatus("error", `Load failed: ${msg}`);
		console.error("loadBackground failed:", err);
	}
}

/**
 * Save the editor's current value via PUT /user-background (0128 Inc 5
 * D6/D8). The request carries `content`, `validate` (the Validate checkbox —
 * absent = true; off skips the LLM pass and assumes every question included),
 * `model_id` (the UI-configured model — required when validate is on; the
 * judging model for the save-time inclusion pass, NOT recorded as
 * provenance), and `applied_model` (only while the applied flag is set — the
 * applied draft's model, which becomes the saved content's provenance).
 *
 * Must-choose gate (D6): a pending draft blocks the save (the UI blocks it
 * up front; the backend 409s as a backstop). Save and Derive are mutually
 * exclusive. Stoppable (D9): Stop aborts the fetch — the atomic write means
 * the row is either the pre-save state or the completed write; on abort the
 * row is re-GETted to resync and the editor keeps the user's text. A no-op
 * save (D6: no applied_model + content unchanged) returns 204 No Content
 * with no body — nothing was written and the DB already holds exactly the
 * editor's text, so the page marks the editor clean, shows "Already saved.",
 * and does NOT resync. Otherwise shows success or the raw error detail (no
 * obfuscation, no fallbacks).
 *
 * `generate_reasoning` (0128 follow-up) is the top-bar reasoning toggle
 * (`JD.state.generateReasoning`), always sent — the pass's call honors it
 * (absent = true on the wire for other callers).
 */
async function saveBackground() {
	const slot = JD.state.background;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	if (slot.saving || slot.deriveStatus === "pending") return;
	// Must-choose (D6): a pending draft must be applied or discarded first.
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
	// The Validate checkbox is not persisted (D8); it defaults on in the
	// markup. A missing element is not expected (static markup).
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
		const response = await fetch(api("/user-background"), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
			signal: saveAbortController.signal,
		});
		// D6 no-op (204 No Content, no body): nothing was written — the DB
		// already holds exactly the editor's text and the slot state is
		// current, so no resync. Mark the editor clean and tell the user.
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
		// The response is the stored row's full re-read — resync from it.
		const row = /** @type {JDUserBackgroundRow} */ (await response.json());
		if (textarea) textarea.value = row.content;
		slot.loadedValue = row.content;
		slot.dirty = false;
		applyBackgroundRowMeta(slot, row);
		// The applied flag + model survive a save (D6): the editor content
		// "started from the draft", so the next save carries the provenance
		// again — until the user reloads the page.
		// Inclusion-pass outcome (0128 follow-up): the counts are present
		// only when the pass actually ran (validate on) — they are the
		// model's verdicts. Validate off (assume-all) leaves them null: an
		// assumption, not a finding, so no claim is made (plain "Saved.").
		const savedMessage =
			typeof row.total_questions === "number" && row.total_questions > 0
				? `Saved. ${row.included_questions}/${row.total_questions} questions were included.`
				: "Saved.";
		setBackgroundStatus("notice", savedMessage);
	} catch (err) {
		if (isAbortError(err)) {
			// Stopped (D9): the atomic write covers the sub-second race —
			// resync from the server; the editor keeps the user's text.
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

/**
 * Re-GET the row and resync the slot's meta + baseline (0128 Inc 5 D9). Used
 * after a stopped op: the atomic write means the row is either the pre-op
 * state or the completed write — never torn. The editor KEEPS the user's
 * text; `loadedValue` becomes the server's content, so `dirty` is re-derived
 * from the editor-vs-server comparison (covers both the landed and the
 * unlanded save). The applied flag + model are untouched (session-local).
 */
async function resyncBackgroundRow() {
	const slot = JD.state.background;
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	try {
		const response = await fetch(api("/user-background"));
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
 * Re-derive the background (POST /calibration/derive → {draft, model_id}).
 * The result is a DB-backed PENDING draft (the row's nested `draft` object,
 * D3/D5): it survives a reload until applied or discarded. At a derive's
 * start the backend clears any prior draft (txn 1) — the slot's draft and
 * applied flag + model are cleared locally to mirror it (D6 derive-start
 * row). Guarded against a concurrent derive or an in-flight save (mutual
 * exclusion, D10). Stoppable (D9): Stop aborts the fetch — a stopped derive
 * writes nothing (the draft write is txn 2, post-call), leaves the slot idle
 * (save re-enabled), then the row is re-GETted to resync.
 *
 * 0109 inc 5 D7: the request carries the editor's current text (`background`)
 * — what the user is looking at — so the draft is computed from that, not from
 * the saved row (the server has no fallback to the DB row).
 *
 * 0121 Inc 5: clears the page status box on entry, so a lingering notice
 * (e.g. "Draft discarded") does not survive a new Derive press (an empty
 * message hides the box — the file's existing clear mechanism).
 *
 * `generate_reasoning` (0128 follow-up) is the top-bar reasoning toggle
 * (`JD.state.generateReasoning`), always sent — the derive's call honors it
 * (absent = true on the wire for other callers).
 */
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
	// D6 derive-start row: the backend clears any prior draft (txn 1) — mirror
	// it locally (the overlay hides; the applied flag + model die).
	slot.draft = null;
	slot.applied = false;
	slot.appliedModel = null;
	slot.deriveStatus = "pending";
	slot.deriveError = "";
	deriveAbortController = new AbortController();
	renderBackgroundView();
	// The editor's current text — the single source of what the user is
	// looking at (it equals loadedValue when not dirty). Same convention as
	// saveBackground: textarea ? textarea.value : "".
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
		};
		const response = await fetch(api("/calibration/derive"), {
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
		// The draft is now DB-backed (D3/D5): the slot holds the draft object
		// (text + model) — the overlay renders "Derived with `<model>`".
		slot.draft = { text: data.draft, model: data.model_id };
		slot.deriveStatus = "done";
		renderBackgroundView();
	} catch (err) {
		if (isAbortError(err)) {
			// Stopped (D9): idle, not error (D6: save is enabled after a
			// stop); resync the row (covers the sub-second race — the editor
			// keeps the user's text).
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

/**
 * Render the "Draft (unsaved)" overlay from state (JD.state.background.draft —
 * the DB-backed draft object, D3/D5). Shown when a draft is pending, hidden
 * otherwise; renders the draft text and the "Derived with `<model>`" line.
 * Internal (called from renderBackgroundView); idempotent.
 *
 * The draft is a PENDING proposal in the DB — it survives a reload until
 * applied (copied into the editor + resolved) or discarded (resolved, text
 * dropped). Persisting the background content happens ONLY via the explicit
 * Save button (PUT /user-background).
 */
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

/**
 * Render the provenance pill inline just after the "Background" section
 * title (0128 Inc 5 D10; 0128 follow-up: moved from a line under the editor
 * to the section title, and reworded to the questions panel's vocabulary):
 * "user" (null provenance — the user wrote the saved content by hand) or
 * the model name (raw id in the tooltip), via the shared
 * formatCalibrationProvenance (utils.js) with the same pill chrome as the
 * questions panel (shared.css D13). Describes the SAVED row
 * (derived_from_model) — visible whether or not a draft is pending.
 * Internal (called from renderBackgroundView); idempotent.
 */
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
	// Static element (never rebuilt) — setting "" clears any prior tooltip.
	el.title = prov.title;
}

/**
 * Apply the pending draft (0128 Inc 5 D5/D6): copy it into the main background
 * editor textarea, set the session-local applied flag + the draft's model (sent
 * as applied_model on the next save — D6's documented exception), then resolve
 * the draft server-side (POST /calibration/derive/resolve — clears the row's
 * draft; apply and discard share the endpoint). Applying replaces the editor's
 * content, so unsaved changes in the editor are confirmed away, never clobbered
 * silently. If the resolve fails, the draft stays pending (the overlay remains,
 * save stays blocked) and the raw error is shown — retry apply/discard.
 * Internal (wired via onclick).
 */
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
			return; // the draft stays pending — retry, edit, or discard it
		}
		textarea.value = draft.text;
	}
	// D5/D6: the editor content now "started from the draft" — the applied flag
	// + model are session-local (they die on a page reload) and ride along on
	// the next save as applied_model (the saved content's provenance).
	slot.applied = true;
	slot.appliedModel = draft.model;
	slot.dirty = true;
	setBackgroundStatus("notice", "Applying draft (resolving)…");
	try {
		// The contract (calibration.rs, plan 0128 Inc 3 D5): the body is empty
		// (`{}`) — the Json<...> extractor REJECTS a missing body with a 400
		// (a plain-text axum error, not the app's JSON shape).
		const response = await fetch(api("/calibration/derive/resolve"), {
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
			// Contract check (not a fallback): the endpoint returns {"ok": true}
			// on success — surface the anomaly raw if it ever happens.
			setBackgroundStatus(
				"error",
				"Draft resolve returned ok=false — the draft may still be pending; reload the page.",
			);
			console.error("applyBackgroundDraft: resolve returned ok=false");
			renderBackgroundView();
			return;
		}
		// Resolved: the draft is cleared in the DB (the overlay hides).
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

/**
 * Discard the pending draft (0128 Inc 5 D6): resolve it server-side (POST
 * /calibration/derive/resolve — clears the row's draft), drop the applied flag
 * + model, and leave the editor untouched (it keeps the user's text). If the
 * resolve fails, the draft stays pending (the overlay remains, save stays
 * blocked) and the raw error is shown. Internal (wired via onclick).
 */
async function discardBackgroundDraft() {
	const slot = JD.state.background;
	if (slot.draft === null) return;
	if (slot.deriveStatus === "pending" || slot.saving) return;
	setBackgroundStatus("notice", "Discarding draft (resolving)…");
	try {
		// The contract (calibration.rs, plan 0128 Inc 3 D5): the body is empty
		// (`{}`) — the Json<...> extractor REJECTS a missing body with a 400
		// (a plain-text axum error, not the app's JSON shape).
		const response = await fetch(api("/calibration/derive/resolve"), {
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
			// Contract check (not a fallback): the endpoint returns {"ok": true}
			// on success — surface the anomaly raw if it ever happens.
			setBackgroundStatus(
				"error",
				"Draft resolve returned ok=false — the draft may still be pending; reload the page.",
			);
			console.error("discardBackgroundDraft: resolve returned ok=false");
			renderBackgroundView();
			return;
		}
		slot.draft = null;
		// D6 discard row: applied flag off, model dropped (the draft is gone —
		// the editor keeps its own text, which may be the user's hand-edits).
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

/**
 * Stop an in-flight derive (0128 Inc 5 D9): abort the fetch. The framework
 * drops the sync handler task on client disconnect, so the in-flight
 * call_llm future is dropped and the post-call draft write never runs. The
 * handler's abort path re-GETs the row to resync. There is NO stop endpoint.
 */
function stopBackgroundDerive() {
	deriveAbortController?.abort();
}

/**
 * Stop an in-flight save (the save-time inclusion pass); see
 * stopBackgroundDerive. The atomic write means the row is either the pre-save
 * state or the completed write; the handler's abort path re-GETs to resync.
 */
function stopBackgroundSave() {
	saveAbortController?.abort();
}

/**
 * Render the user background page (0048 inc 2 D7): drives the main-pane /
 * questions-pane mutual exclusion + the entry nav row's visibility (all via
 * JD.state.calibrationQuestions.visible — 0121 D2 moved the entry button to a
 * header-level row shared by both panes, so it hides with the main pane; 0121 R9
 * hides the WHOLE row, not just the button, since the empty row would still be
 * a flex item and double the gap above the subpage's back row), the derive
 * pending/error indicators + Re-derive button, the derive Stop button (shown
 * while the derive is in flight, 0128 Inc 5 D9), the provenance line under the
 * editor, the Save gate (0128 Inc 5 D6/D10: disabled while saving, while a
 * derive is in flight, or while a draft is pending — must-choose) + the
 * in-flight-save Stop button, the page status row (0121 Inc 5: hidden on the
 * subpage), the draft overlay, and delegates the questions pane to
 * window.renderQuestionsView. The single public render entry for the page.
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
	// 0128 Inc 5 D10: Save and Derive are mutually exclusive — each is
	// disabled while the other is in flight.
	if (deriveBtn)
		deriveBtn.disabled = slot.deriveStatus === "pending" || slot.saving;
	const saveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("save-background-btn")
	);
	if (saveBtn) {
		// Must-choose (D6): a pending draft blocks the save; in-flight ops
		// block each other.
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

// 0128 Inc 5 D9: the in-flight Stop buttons (derive + save-with-pass).
const deriveStopBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("background-derive-stop")
);
if (deriveStopBtn) deriveStopBtn.onclick = stopBackgroundDerive;

const saveStopBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("background-save-stop")
);
if (saveStopBtn) saveStopBtn.onclick = stopBackgroundSave;
