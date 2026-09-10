/// <reference path="./global.d.ts" />
/**
 * Calibration view (0036): the learning loop. The app asks and prepares; the
 * user answers and decides.
 *
 * - **Recorded Q&A** (GET /calibration/questions): the user's own words, scoped
 *   to the current job when one is selected, or global when none.
 * - **Add a question** (manual): type a question + answer → POST /calibration/
 *   questions → refresh the list.
 * - **Suggest questions** (scoped to a job): POST /calibration/suggest → show
 *   the suggested question texts (NOT saved); the user answers the ones that
 *   apply, in their own words, and records each via POST /calibration/questions.
 * - **Derive background**: POST /calibration/derive → {"draft"} → the draft is
 *   handed to the Background view's "Draft (unsaved)" overlay (settings.js).
 *   Deriving NEVER writes the background — saving is the user's explicit
 *   PUT /user-background (the sole write path).
 *
 * Window globals (file:// constraint — no ES modules). Mirrors the insights.js
 * pattern: a per-view state slot in JD.state, idempotent render from the slot,
 * pending/error driven entirely from the slot, raw error detail surfaced
 * verbatim (no obfuscation, no silent fallbacks).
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
 * The "job: label" / "global" scope label for a recorded Q&A row. A job id not
 * in the shared cache shows the RAW id (no obfuscation, no invented label).
 * @param {CalibrationQuestion} q
 * @returns {string}
 */
function calibrationScopeLabel(q) {
	if (!q.application_id) return "global";
	const label = getApplicationLabel(q.application_id);
	return label ? `job: ${label}` : `job: ${q.application_id}`;
}

/**
 * Read the top-bar DEFAULT model id (`#model-select`). Calibration's LLM
 * calls (suggest / derive) are stateless flows that use the default model,
 * like Insights.
 * @returns {string} the selected model id, or "" when none.
 */
function getCalibrationModelId() {
	const modelSelect = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	return modelSelect ? modelSelect.value : "";
}

// --- Recorded Q&A (GET /calibration/questions) ---

/**
 * Fetch the recorded Q&A into the state slot, scoped to the current job when
 * one is selected (application_id query param) or global when none. Never
 * cancelled on view switch: the promise settles and re-renders.
 */
async function fetchCalibrationQuestions() {
	const slot = JD.state.calibration;
	// Never overlap: ignore a second fetch while one is in flight.
	if (slot.questionsStatus === "pending") return;

	slot.questionsStatus = "pending";
	slot.questionsError = "";
	renderCalibrationView();

	const url = slot.applicationId
		? api(
				`/calibration/questions?application_id=${encodeURIComponent(slot.applicationId)}`,
			)
		: api("/calibration/questions");

	try {
		const response = await fetch(url);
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
	renderCalibrationView();
}

/**
 * Build the recorded-Q&A list (question + answer + scope + recency) into
 * `listEl`. Cell content is written via innerText (no HTML injection).
 * @param {HTMLElement} listEl
 */
function renderCalibrationQuestions(listEl) {
	const slot = JD.state.calibration;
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
		const questionEl = document.createElement("div");
		questionEl.className = "calibration-qa-question";
		questionEl.innerText = q.question;
		const answerEl = document.createElement("div");
		answerEl.className = "calibration-qa-answer";
		answerEl.innerText = q.answer;
		const meta = document.createElement("div");
		meta.className = "calibration-qa-meta";
		meta.innerText = `${calibrationScopeLabel(q)} · ${formatCalibrationDateTime(q.created_at)}`;
		item.append(questionEl, answerEl, meta);
		listEl.appendChild(item);
	}
}

// --- Add a question (manual, POST /calibration/questions) ---

/**
 * Record a manually-typed Q&A (the user's own words). Both the question and the
 * answer are required (local errors, not invented defaults). The Q&A is scoped
 * to the current job when one is selected. On success the inputs are cleared
 * and the recorded list is refreshed.
 * @param {SubmitEvent} e
 */
async function handleCalibrationAdd(e) {
	e.preventDefault();
	const slot = JD.state.calibration;

	const questionEl = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("calibration-add-question")
	);
	const answerEl = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("calibration-add-answer")
	);
	const question = questionEl ? questionEl.value.trim() : "";
	const answer = answerEl ? answerEl.value.trim() : "";

	if (!question) {
		slot.addError = "Question is required.";
		renderCalibrationView();
		return;
	}
	if (!answer) {
		slot.addError = "Answer is required (in your own words).";
		renderCalibrationView();
		return;
	}

	const body = /** @type {Record<string, unknown>} */ ({ question, answer });
	if (slot.applicationId) body.application_id = slot.applicationId;

	slot.addError = "";
	try {
		const response = await fetch(api("/calibration/questions"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.addError = `POST /calibration/questions failed (HTTP ${response.status}): ${errMsg}`;
			renderCalibrationView();
			return;
		}
		// The returned id is not shown directly — refresh the authoritative list.
		if (questionEl) questionEl.value = "";
		if (answerEl) answerEl.value = "";
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.addError = `POST /calibration/questions failed: ${msg}`;
		renderCalibrationView();
	}
}

// --- Suggest questions (POST /calibration/suggest) ---

/**
 * Ask the model to suggest calibration questions for the current job (scoped;
 * the section is only shown when a job is selected). The suggestions are
 * returned as question texts and are NOT saved — the user answers the ones
 * that apply, in their own words, and records them. Uses the top-bar DEFAULT
 * model. Never cancelled on view switch.
 */
async function handleCalibrationSuggest() {
	const slot = JD.state.calibration;
	if (slot.suggestStatus === "pending") return;

	if (!slot.applicationId) {
		slot.suggestError = "Select a job to suggest questions for.";
		renderCalibrationView();
		return;
	}
	const modelId = getCalibrationModelId();
	if (!modelId) {
		// No invented default: surface the missing model locally.
		slot.suggestError = "No default model selected — pick one in the top bar.";
		renderCalibrationView();
		return;
	}

	slot.suggestStatus = "pending";
	slot.suggestions = [];
	slot.suggestionsRecorded = [];
	slot.suggestError = "";
	renderCalibrationView();

	try {
		const response = await fetch(api("/calibration/suggest"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				application_id: slot.applicationId,
				model_id: modelId,
			}),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.suggestStatus = "error";
			slot.suggestError = `suggest failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDCalibrationSuggestResponse} */ (
				await response.json()
			);
			if (!Array.isArray(data.suggestions)) {
				slot.suggestStatus = "error";
				slot.suggestError = `suggest returned an unexpected shape (no suggestions array): ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				slot.suggestions = data.suggestions;
				slot.suggestionsRecorded = data.suggestions.map(() => false);
				slot.suggestStatus = "done";
				slot.suggestError = "";
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.suggestStatus = "error";
		slot.suggestError = `suggest failed: ${msg}`;
	}
	renderCalibrationView();
}

/**
 * Record one suggested question with the user's own answer (POST /calibration/
 * questions, scoped to the current job). The answer is required — the
 * suggestions are only question prompts; the user supplies the words. On
 * success the suggestion is marked recorded and the recorded list is refreshed.
 * @param {number} index
 */
async function handleCalibrationRecordSuggestion(index) {
	const slot = JD.state.calibration;
	const question = slot.suggestions[index];
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById(`calibration-suggestion-answer-${index}`)
	);
	const answer = input ? input.value.trim() : "";

	if (answer === "") {
		// The user's own words are required — no invented answer.
		slot.suggestError = `Record an answer (in your own words) for suggestion ${index + 1} before recording it.`;
		renderCalibrationView();
		return;
	}

	const body = /** @type {Record<string, unknown>} */ ({ question, answer });
	if (slot.applicationId) body.application_id = slot.applicationId;

	try {
		const response = await fetch(api("/calibration/questions"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.suggestError = `POST /calibration/questions failed (HTTP ${response.status}): ${errMsg}`;
			renderCalibrationView();
			return;
		}
		slot.suggestionsRecorded[index] = true;
		if (input) input.value = "";
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.suggestError = `POST /calibration/questions failed: ${msg}`;
		renderCalibrationView();
	}
}

/**
 * Build the suggested-question rows (each with its own answer input + a
 * per-row Record button) into `container`. Content via innerText (no HTML).
 * Recorded rows are disabled with a "Recorded" marker.
 * @param {HTMLElement} container
 */
function renderCalibrationSuggestions(container) {
	const slot = JD.state.calibration;
	container.innerHTML = "";
	if (slot.suggestStatus !== "done" || slot.suggestions.length === 0) return;
	for (let i = 0; i < slot.suggestions.length; i++) {
		const row = document.createElement("div");
		row.className = "calibration-suggestion-item";
		const questionEl = document.createElement("div");
		questionEl.className = "calibration-suggestion-question";
		questionEl.innerText = slot.suggestions[i];

		const recorded = slot.suggestionsRecorded[i];
		const input = document.createElement("input");
		input.type = "text";
		input.className = "calibration-suggestion-answer";
		input.id = `calibration-suggestion-answer-${i}`;
		input.placeholder = "Your answer (in your own words)";
		if (recorded) input.disabled = true;

		const btn = document.createElement("button");
		btn.type = "button";
		btn.className = "calibration-record-btn";
		if (recorded) {
			btn.disabled = true;
			btn.innerText = "Recorded ✓";
		} else {
			btn.innerText = "Record";
			btn.onclick = () => handleCalibrationRecordSuggestion(i);
		}

		row.append(questionEl, input, btn);
		container.appendChild(row);
	}
}

// --- Derive background (POST /calibration/derive) ---

/**
 * Derive a proposed background from the recorded answers (scoped to the current
 * job when one is selected, or all answers when global). The endpoint does NOT
 * write the background — it returns {"draft"}, which is handed to the
 * Background view's "Draft (unsaved)" overlay and persisted only by the
 * user's explicit Save. Uses the top-bar DEFAULT model. Never cancelled on
 * view switch.
 */
async function handleCalibrationDerive() {
	const slot = JD.state.calibration;
	if (slot.deriveStatus === "pending") return;

	const modelId = getCalibrationModelId();
	if (!modelId) {
		// No invented default: surface the missing model locally.
		slot.deriveError = "No default model selected — pick one in the top bar.";
		renderCalibrationView();
		return;
	}

	slot.deriveStatus = "pending";
	slot.deriveError = "";
	renderCalibrationView();

	const body = /** @type {Record<string, unknown>} */ ({ model_id: modelId });
	if (slot.applicationId) body.application_id = slot.applicationId;

	try {
		const response = await fetch(api("/calibration/derive"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.deriveStatus = "error";
			slot.deriveError = `derive failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDCalibrationDeriveResponse} */ (
				await response.json()
			);
			if (typeof data.draft !== "string") {
				slot.deriveStatus = "error";
				slot.deriveError = `derive returned an unexpected shape (no draft string): ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				// The draft is a proposal — store it transiently and hand it to
				// the Background view's overlay. Switching to "background"
				// triggers renderBackgroundDraft (see app.js).
				slot.draft = data.draft;
				slot.deriveStatus = "done";
				slot.deriveError = "";
				window.switchView("background");
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.deriveStatus = "error";
		slot.deriveError = `derive failed: ${msg}`;
	}
	renderCalibrationView();
}

// --- Render (idempotent: safe on every view switch and slot update) ---

/**
 * Render the Calibration view from its held state slot (JD.state.calibration).
 * Idempotent: safe to call on every view switch and after each slot update.
 * Drives the scope indicator, the recorded list, the add form, the suggest
 * section (shown only when scoped to a job), the derive section, and the
 * pending/error slots entirely from the slot (single source of truth).
 */
function renderCalibrationView() {
	const slot = JD.state.calibration;

	// Scope indicator.
	const scopeEl = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-scope")
	);
	if (scopeEl) {
		if (slot.applicationId) {
			const label = getApplicationLabel(slot.applicationId);
			scopeEl.hidden = false;
			scopeEl.innerText = `Scoped to: ${label ?? slot.applicationId}`;
			scopeEl.title = label
				? slot.applicationId
				: `Job ${slot.applicationId} not in the GET /applications cache — showing the raw id.`;
		} else {
			scopeEl.hidden = false;
			scopeEl.innerText = "Global (not tied to a job)";
			scopeEl.title =
				"Questions recorded here are global — not tied to a specific job.";
		}
	}

	// Recorded Q&A.
	const pendingEl = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-pending")
	);
	if (pendingEl) pendingEl.hidden = slot.questionsStatus !== "pending";
	const qErr = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-questions-error")
	);
	if (qErr) {
		qErr.hidden = slot.questionsStatus !== "error";
		if (slot.questionsStatus === "error") qErr.innerText = slot.questionsError;
	}
	const listEl = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-questions")
	);
	if (listEl) renderCalibrationQuestions(listEl);

	// Add a question.
	const addErr = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-add-error")
	);
	if (addErr) {
		addErr.hidden = slot.addError === "";
		if (slot.addError !== "") addErr.innerText = slot.addError;
	}

	// Suggest questions (only when scoped to a job).
	const suggestSection = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-suggest-section")
	);
	if (suggestSection) suggestSection.hidden = !slot.applicationId;
	const suggestPending = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-suggest-pending")
	);
	if (suggestPending) suggestPending.hidden = slot.suggestStatus !== "pending";
	const suggestErr = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-suggest-error")
	);
	if (suggestErr) {
		suggestErr.hidden = slot.suggestStatus !== "error";
		if (slot.suggestStatus === "error")
			suggestErr.innerText = slot.suggestError;
	}
	const suggestionsEl = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-suggestions")
	);
	if (suggestionsEl) renderCalibrationSuggestions(suggestionsEl);
	const suggestBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("calibration-suggest-btn")
	);
	if (suggestBtn) suggestBtn.disabled = slot.suggestStatus === "pending";

	// Derive background.
	const derivePending = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-derive-pending")
	);
	if (derivePending) derivePending.hidden = slot.deriveStatus !== "pending";
	const deriveErr = /** @type {HTMLElement | null} */ (
		document.getElementById("calibration-derive-error")
	);
	if (deriveErr) {
		deriveErr.hidden = slot.deriveStatus !== "error";
		if (slot.deriveStatus === "error") deriveErr.innerText = slot.deriveError;
	}
	const deriveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("calibration-derive-btn")
	);
	if (deriveBtn) deriveBtn.disabled = slot.deriveStatus === "pending";
}

// --- Entry point ---

/**
 * Open the Calibration view, scoped to a job (`applicationId`) or globally
 * (`null`). Resets the scope-dependent request state (recorded list, suggest,
 * derive) so a prior scope's data never shows, then switches views — which
 * fetches the scoped questions.
 * @param {string | null} applicationId
 */
function openCalibration(applicationId) {
	const slot = JD.state.calibration;
	slot.applicationId = applicationId;
	slot.questionsStatus = "idle";
	slot.questions = [];
	slot.questionsError = "";
	slot.suggestStatus = "idle";
	slot.suggestions = [];
	slot.suggestionsRecorded = [];
	slot.suggestError = "";
	slot.deriveStatus = "idle";
	slot.deriveError = "";
	window.switchView("calibration");
}

// --- Wiring (view-internal buttons; defer scripts run after the DOM is
// parsed, so these elements exist). The sidebar nav + the Application→
// Calibration link are wired in app.js / applications.js. ---

const calibrationAddForm = /** @type {HTMLFormElement | null} */ (
	document.getElementById("calibration-add-form")
);
if (calibrationAddForm) calibrationAddForm.onsubmit = handleCalibrationAdd;

const calibrationSuggestBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("calibration-suggest-btn")
);
if (calibrationSuggestBtn)
	calibrationSuggestBtn.onclick = handleCalibrationSuggest;

const calibrationDeriveBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("calibration-derive-btn")
);
if (calibrationDeriveBtn)
	calibrationDeriveBtn.onclick = handleCalibrationDerive;

// --- Window globals (file:// pattern: no ES modules). handleCalibrationRecordSuggestion
// is NOT a window global: it is invoked only via a per-row onclick closure
// (renderCalibrationSuggestions), which captures it directly. ---
window.renderCalibrationView = renderCalibrationView;
window.fetchCalibrationQuestions = fetchCalibrationQuestions;
window.openCalibration = openCalibration;
