/// <reference path="./global.d.ts" />
/**
 * Calibration questions subpage (0036; 0048 inc 2 D7): the global Q&A library,
 * an in-view pane of the user background page (the applications-detail pattern
 * — toggled via `hidden`, no sidebar entry of its own).
 *
 * - **Full history** (GET /calibration/questions): every recorded question,
 *   including skips. Global — not tied to a job (0048 inc 1).
 * - **Add a question** (manual): question + answer (both required) →
 *   POST /calibration/questions → refresh the list.
 * - **Answer edit** (per question, PATCH /calibration/questions/:id): the
 *   question text is STATIC (D12 — frozen in the conversation transcript); only
 *   the answer is editable.
 * - **Delete** (per question, DELETE /calibration/questions/:id) and
 *   **delete-all** (DELETE /calibration/questions → the deleted count, with a
 *   confirm). Deleting removes only the library row — the transcript keeps its
 *   original Q&A.
 *
 * The derive/re-derive flow lives on the user background page (settings.js,
 * 0048 inc 2 D5) — this module no longer touches it.
 *
 * Window globals (file:// constraint — no ES modules). Per-view state slot in
 * JD.state.calibrationQuestions (0048 inc 2 D8), idempotent render from the
 * slot, pending/error driven entirely from the slot, raw error detail surfaced
 * verbatim (no obfuscation, no silent fallbacks). Per-row handlers stay
 * internal, invoked via onclick closures.
 */

// --- Helpers ---

/**
 * Format a stored created_at timestamp for the recorded-Q&A list. A value that
 * fails to parse renders RAW (no invented formatting, no silent fallback).
 * @param {string} value
 * @returns {string}
 */
function formatCalibrationDateTime(value) {
	if (value === null || value === "") return "—";
	const normalized = value.includes(" ") ? value.replace(" ", "T") : value;
	const d = new Date(normalized);
	if (Number.isNaN(d.getTime())) return value;
	return d.toLocaleString();
}

/**
 * Render the created_by provenance for the recorded-Q&A list (plan 0127 Inc 2).
 * 'user' and 'test' are raw literals (no mapping — the text already IS the
 * raw value, so no tooltip); anything else is a provider model id: the
 * model's name when known, else the raw id (fallback, mirroring
 * updateConversationModelDisplay, conversation.js:27-28), with the raw id as
 * the tooltip (conversation.js:30). Null is the caller's concern (no pill at
 * all — pre-column rows).
 * @param {string} createdBy
 * @returns {{ label: string, title: string }}
 */
function formatCalibrationProvenance(createdBy) {
	if (createdBy === "user" || createdBy === "test") {
		return { label: createdBy, title: "" };
	}
	const m = JD.state.models.find((x) => x.id === createdBy);
	return { label: m ? m.name : createdBy, title: createdBy };
}

// --- Full history (GET /calibration/questions) ---

/**
 * Fetch the global Q&A library into the state slot. Never cancelled on view
 * switch: the promise settles and re-renders.
 */
async function fetchCalibrationQuestions() {
	const slot = JD.state.calibrationQuestions;
	// Never overlap: ignore a second fetch while one is in flight.
	if (slot.questionsStatus === "pending") return;

	slot.questionsStatus = "pending";
	slot.questionsError = "";
	renderQuestionsView();

	try {
		const response = await fetch(api("/calibration/questions"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.questionsStatus = "error";
			slot.questionsError = `GET /calibration/questions failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {Array<CalibrationQuestion>} */ (
				await response.json()
			);
			if (!Array.isArray(data)) {
				// No fallback / no obfuscation: surface the raw unexpected shape.
				slot.questionsStatus = "error";
				slot.questionsError = `GET /calibration/questions returned an unexpected shape (no array): ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				slot.questions = data;
				slot.questionsStatus = "done";
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.questionsStatus = "error";
		slot.questionsError = `GET /calibration/questions failed: ${msg}`;
	}
	renderQuestionsView();
}

/**
 * Build the recorded-Q&A list into `listEl`. Each row shows the (static)
 * question and, when this row is in answer-edit mode (slot.editingId), an edit
 * textarea + Save/Cancel; otherwise the answer + recency + Edit answer/Delete.
 * Cell content is written via innerText (no HTML injection).
 * @param {HTMLElement} listEl
 */
function renderQuestionsList(listEl) {
	const slot = JD.state.calibrationQuestions;
	listEl.innerHTML = "";
	if (slot.questionsStatus !== "done") return;
	if (slot.questions.length === 0) {
		const empty = document.createElement("p");
		empty.className = "view-empty";
		empty.innerText = "No recorded questions yet.";
		listEl.appendChild(empty);
		return;
	}
	for (const q of slot.questions) {
		const item = document.createElement("div");
		item.className = "calibration-qa-item";
		if (q.background_included === false) {
			item.classList.add("not-derived");
			// A small always-visible ⚑ flag explaining the amber marker
			// (plan 0118 Inc 1): the flag carries its OWN `title` tooltip
			// (deliberately not a row-wide `title`, so hovering the answer or
			// the row buttons does not trigger it — D1).
			const flag = document.createElement("span");
			flag.className = "calibration-not-derived-flag";
			flag.title =
				"Answer not incorporated into background. Clears on the next derive.";
			item.appendChild(flag);
		}
		const questionEl = document.createElement("div");
		questionEl.className = "calibration-qa-question";
		questionEl.innerText = q.question;

		const actions = document.createElement("div");
		actions.className = "calibration-qa-actions";

		const editing = slot.editingId === q.id;
		if (editing) {
			// Answer-edit mode (D12: question text is static, only the answer edits).
			const editEl = document.createElement("textarea");
			editEl.className = "calibration-qa-edit";
			editEl.id = "questions-edit-answer";
			editEl.rows = 2;
			editEl.value = q.answer;
			// 0109 D8: the edit error renders in THIS row (the row of
			// slot.editingId — one editor at a time, so row-scoped by
			// construction), hidden while slot.editError is empty.
			const editErrorEl = document.createElement("div");
			editErrorEl.className = "view-error";
			editErrorEl.hidden = slot.editError === "";
			if (slot.editError !== "") editErrorEl.innerText = slot.editError;
			const saveBtn = document.createElement("button");
			saveBtn.type = "button";
			saveBtn.className = "calibration-qa-btn";
			saveBtn.innerText = "Save answer";
			saveBtn.onclick = () => handleQuestionEditSave(q.id);
			const cancelBtn = document.createElement("button");
			cancelBtn.type = "button";
			cancelBtn.className = "calibration-qa-btn";
			cancelBtn.innerText = "Cancel";
			cancelBtn.onclick = () => cancelQuestionEdit();
			actions.append(saveBtn, cancelBtn);
			item.append(questionEl, editEl, editErrorEl, actions);
		} else {
			const answerEl = document.createElement("div");
			answerEl.className = "calibration-qa-answer";
			answerEl.innerText = q.answer;
			const meta = document.createElement("div");
			meta.className = "calibration-qa-meta";
			const dateEl = document.createElement("span");
			dateEl.innerText = formatCalibrationDateTime(q.created_at);
			meta.appendChild(dateEl);
			if (q.created_by !== null) {
				// Provenance pill (plan 0127 Inc 2; D13 pill chrome,
				// shared.css): 'user'/'test' render raw, a model id renders
				// the model name (raw id in the tooltip). Null renders no
				// pill at all (pre-column rows — date only).
				const prov = formatCalibrationProvenance(q.created_by);
				const provenanceEl = document.createElement("span");
				provenanceEl.className = "calibration-qa-provenance";
				provenanceEl.innerText = prov.label;
				if (prov.title !== "") provenanceEl.title = prov.title;
				meta.appendChild(provenanceEl);
			}
			const editBtn = document.createElement("button");
			editBtn.type = "button";
			editBtn.className = "calibration-qa-btn";
			editBtn.innerText = "Edit answer";
			editBtn.onclick = () => enterQuestionEdit(q.id);
			// 0121 D4: the conventional destructive style (.danger-btn — red
			// background, white text, page-applications.css), matching every
			// other destructive button in the app (delete-all, apps delete,
			// discard-draft) instead of the old blue-with-red-text. 0121 R4: this
			// per-question Delete is an inline row action, so it pairs .danger-btn
			// (the red/white style) with .btn-sm (the SMALL size) — it must NOT be
			// the full-size base button (that read as "bigger" and was flagged).
			// .btn-sm sets size only; .danger-btn's bg/color/border are untouched.
			const deleteBtn = document.createElement("button");
			deleteBtn.type = "button";
			deleteBtn.className = "danger-btn btn-sm";
			deleteBtn.innerText = "Delete";
			deleteBtn.onclick = () => handleQuestionDelete(q.id);
			actions.append(editBtn, deleteBtn);
			item.append(questionEl, answerEl, meta, actions);
		}
		listEl.appendChild(item);
	}
}

// --- Add a question (manual, POST /calibration/questions) ---

/**
 * Record a manually-typed Q&A (the user's own words). Both the question and the
 * answer are required (local errors, not invented defaults). The call explicitly
 * stamps `created_by: 'user'` — provenance (plan 0122): 'user' is a claim only
 * the manual path makes, never a default. On success the inputs are cleared and
 * the recorded list is refreshed.
 * @param {SubmitEvent} e
 */
async function handleQuestionsAdd(e) {
	e.preventDefault();
	const slot = JD.state.calibrationQuestions;

	const questionEl = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("questions-add-question")
	);
	const answerEl = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("questions-add-answer")
	);
	const question = questionEl ? questionEl.value.trim() : "";
	const answer = answerEl ? answerEl.value.trim() : "";

	if (!question) {
		slot.addError = "Question is required.";
		renderQuestionsView();
		return;
	}
	if (!answer) {
		slot.addError = "Answer is required (in your own words).";
		renderQuestionsView();
		return;
	}

	slot.addError = "";
	try {
		const response = await fetch(api("/calibration/questions"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ question, answer, created_by: "user" }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.addError = `POST /calibration/questions failed (HTTP ${response.status}): ${errMsg}`;
			renderQuestionsView();
			return;
		}
		// The returned id is not shown directly — refresh the authoritative list.
		if (questionEl) questionEl.value = "";
		if (answerEl) answerEl.value = "";
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.addError = `POST /calibration/questions failed: ${msg}`;
		renderQuestionsView();
	}
}

// --- Answer edit (PATCH /calibration/questions/:id, D12) ---

/** Enter answer-edit mode for one question (question text stays static). */
/** @param {string} id */
function enterQuestionEdit(id) {
	const slot = JD.state.calibrationQuestions;
	slot.editingId = id;
	slot.editError = "";
	renderQuestionsView();
}

/**
 * True when the active answer edit's textarea deviates from the saved answer
 * (0121 D10 unsaved-changes gate for Cancel / leaving the subpage). `false`
 * when not mid-edit (no editingId), when the textarea is absent, or when the
 * textarea still matches the saved answer (read from the held question row).
 */
function isQuestionEditDirty() {
	const slot = JD.state.calibrationQuestions;
	if (slot.editingId === null) return false;
	const editEl = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("questions-edit-answer")
	);
	if (!editEl) return false;
	const q = slot.questions.find((x) => x.id === slot.editingId);
	if (!q) return false;
	return editEl.value !== q.answer;
}

/**
 * Leave answer-edit mode without saving. 0121 R8 (D10 override): pressing Cancel
 * is an EXPLICIT discard intent, so it reverts unconditionally — NO confirm. The
 * unsaved-answer confirm lives only on navigating AWAY (backToBackground's back
 * button, and openCalibrationQuestions' re-entry reset), both still gated on
 * isQuestionEditDirty().
 */
function cancelQuestionEdit() {
	const slot = JD.state.calibrationQuestions;
	slot.editingId = null;
	slot.editError = "";
	renderQuestionsView();
}

/**
 * Save an edited answer (PATCH /calibration/questions/:id → {id, answer}).
 * The answer is required — no invented default. On success the edit mode is
 * cleared and the list is refreshed.
 * @param {string} id
 */
async function handleQuestionEditSave(id) {
	const slot = JD.state.calibrationQuestions;
	const editEl = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("questions-edit-answer")
	);
	const answer = editEl ? editEl.value.trim() : "";
	if (answer === "") {
		slot.editError = "Answer is required (in your own words).";
		renderQuestionsView();
		return;
	}
	slot.editError = "";
	try {
		const response = await fetch(
			api(`/calibration/questions/${encodeURIComponent(id)}`),
			{
				method: "PATCH",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ answer }),
			},
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.editError = `PATCH /calibration/questions/${id} failed (HTTP ${response.status}): ${errMsg}`;
			renderQuestionsView();
			return;
		}
		slot.editingId = null;
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.editError = `PATCH /calibration/questions/${id} failed: ${msg}`;
		renderQuestionsView();
	}
}

// --- Delete (per question + delete-all) ---

/**
 * Delete one question (DELETE /calibration/questions/:id). 0121 R10: guarded by
 * a confirm (mirrors delete-all) that names the question and states the
 * transcript keeps its original Q&A — removing only the library row is not
 * obvious from the button alone. On success the list is refreshed.
 * @param {string} id
 */
async function handleQuestionDelete(id) {
	const slot = JD.state.calibrationQuestions;
	// 0121 R10: guard the single-question delete with a confirm (mirrors the
	// delete-all confirm in handleQuestionsDeleteAll — same "action + the
	// transcript keeps its original Q&A" convention). Deleting the library row
	// does NOT delete the conversation transcript, so that is stated explicitly.
	// The question text is referenced (truncated) so deleting one of many is
	// unambiguous.
	const q = slot.questions.find((x) => x.id === id);
	const label = q
		? q.question.length > 60
			? `${q.question.slice(0, 60)}…`
			: q.question
		: "";
	if (
		!confirm(
			`Delete this question${label ? `\n\n"${label}"` : ""}?\n\nThe conversation transcript keeps its original Q&A.`,
		)
	) {
		return;
	}
	slot.deleteError = "";
	slot.notice = "";
	try {
		const response = await fetch(
			api(`/calibration/questions/${encodeURIComponent(id)}`),
			{ method: "DELETE" },
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.deleteError = `DELETE /calibration/questions/${id} failed (HTTP ${response.status}): ${errMsg}`;
			renderQuestionsView();
			return;
		}
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.deleteError = `DELETE /calibration/questions/${id} failed: ${msg}`;
		renderQuestionsView();
	}
}

/**
 * Delete the whole library (DELETE /calibration/questions → {deleted: N}),
 * guarded by a confirm that surfaces the count. On success the deleted count is
 * shown as a transient notice and the list is refreshed.
 */
async function handleQuestionsDeleteAll() {
	const slot = JD.state.calibrationQuestions;
	const count = slot.questions.length;
	if (count === 0) return;
	if (
		!confirm(
			`Delete all ${count} recorded question(s)? The conversation transcripts keep their original Q&A.`,
		)
	) {
		return;
	}
	slot.deleteError = "";
	slot.notice = "";
	try {
		const response = await fetch(api("/calibration/questions"), {
			method: "DELETE",
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.deleteError = `DELETE /calibration/questions failed (HTTP ${response.status}): ${errMsg}`;
			renderQuestionsView();
			return;
		}
		const data = /** @type {{ deleted: number }} */ (await response.json());
		slot.notice = `Deleted ${data.deleted} question(s).`;
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.deleteError = `DELETE /calibration/questions failed: ${msg}`;
		renderQuestionsView();
	}
}

// --- Render (idempotent: safe on every pane show and slot update) ---

/**
 * Render the questions subpage from its held state slot
 * (JD.state.calibrationQuestions). Idempotent: safe to call on every show and
 * after each slot update. Drives the list, the add form, the edit/delete
 * errors, the transient notice, and the delete-all button entirely from the
 * slot (single source of truth). The pane's own `hidden` is driven by
 * renderBackgroundView (settings.js).
 */
function renderQuestionsView() {
	const slot = JD.state.calibrationQuestions;

	const pendingEl = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-pending")
	);
	if (pendingEl) pendingEl.hidden = slot.questionsStatus !== "pending";
	const qErr = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-error")
	);
	if (qErr) {
		qErr.hidden = slot.questionsStatus !== "error";
		if (slot.questionsStatus === "error") qErr.innerText = slot.questionsError;
	}
	const listEl = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-list")
	);
	if (listEl) renderQuestionsList(listEl);

	const addErr = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-add-error")
	);
	if (addErr) {
		addErr.hidden = slot.addError === "";
		if (slot.addError !== "") addErr.innerText = slot.addError;
	}
	const delErr = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-delete-error")
	);
	if (delErr) {
		delErr.hidden = slot.deleteError === "";
		if (slot.deleteError !== "") delErr.innerText = slot.deleteError;
	}
	const notice = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-notice")
	);
	if (notice) {
		notice.hidden = slot.notice === "";
		if (slot.notice !== "") notice.innerText = slot.notice;
	}

	const delAllBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("questions-delete-all-btn")
	);
	if (delAllBtn)
		delAllBtn.disabled =
			slot.questionsStatus === "pending" || slot.questions.length === 0;
}

// --- Entry points ---

/**
 * Open the questions subpage from the user background page. Resets the subpage
 * state so a prior visit's data never shows, then fetches the library.
 * 0121 D10: the reset also clears a mid-edit answer, so it confirms first when
 * the answer deviates. This is reachable mid-edit via the view-switch re-open
 * (switchView, app.js: re-showing a VISIBLE subpage runs this fresh-open path),
 * not just the entry button.
 */
function openCalibrationQuestions() {
	const slot = JD.state.calibrationQuestions;
	if (
		isQuestionEditDirty() &&
		!confirm("Unsaved answer will be lost. Discard it?")
	) {
		return;
	}
	slot.visible = true;
	slot.questionsStatus = "idle";
	slot.questions = [];
	slot.questionsError = "";
	slot.addError = "";
	slot.editingId = null;
	slot.editError = "";
	slot.deleteError = "";
	slot.notice = "";
	window.renderBackgroundView();
	fetchCalibrationQuestions();
}

/**
 * Return to the user background page's main pane. Resets the subpage state.
 * (A fresh open refetches; this does not.) 0121 D10: the reset clears a
 * mid-edit answer, so it confirms first when the answer deviates.
 */
function backToBackground() {
	const slot = JD.state.calibrationQuestions;
	if (
		isQuestionEditDirty() &&
		!confirm("Unsaved answer will be lost. Discard it?")
	) {
		return;
	}
	slot.visible = false;
	slot.questionsStatus = "idle";
	slot.questions = [];
	slot.questionsError = "";
	slot.addError = "";
	slot.editingId = null;
	slot.editError = "";
	slot.deleteError = "";
	slot.notice = "";
	window.renderBackgroundView();
}

// --- Wiring (subpage-internal buttons; defer scripts run after the DOM is
// parsed, so these elements exist). The entry button is also wired here (0121
// D2 moved it to the background page's header-level nav row, above both
// panes — renderBackgroundView hides it on the subpage — but it belongs to
// this flow). ---

const questionsAddForm = /** @type {HTMLFormElement | null} */ (
	document.getElementById("questions-add-form")
);
if (questionsAddForm) questionsAddForm.onsubmit = handleQuestionsAdd;

const questionsBackBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("questions-back-btn")
);
if (questionsBackBtn) questionsBackBtn.onclick = backToBackground;

const questionsDeleteAllBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("questions-delete-all-btn")
);
if (questionsDeleteAllBtn)
	questionsDeleteAllBtn.onclick = handleQuestionsDeleteAll;

const backgroundQuestionsBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("background-questions-btn")
);
if (backgroundQuestionsBtn)
	backgroundQuestionsBtn.onclick = openCalibrationQuestions;

// --- Window globals (file:// pattern: no ES modules). The per-row handlers
// (enterQuestionEdit / handleQuestionEditSave / handleQuestionDelete /
// cancelQuestionEdit) are NOT window globals: they are invoked only via the
// per-row onclick closures in renderQuestionsList. ---
window.renderQuestionsView = renderQuestionsView;
window.fetchCalibrationQuestions = fetchCalibrationQuestions;
window.openCalibrationQuestions = openCalibrationQuestions;
window.backToBackground = backToBackground;
