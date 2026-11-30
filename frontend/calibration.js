/// <reference path="./global.d.ts" />
/**
 * Module role and typing live in types/calibration.d.ts.
 */

/**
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

// formatCalibrationProvenance is a shared window global (utils.js), also used
// by the background page's pill.

async function fetchCalibrationQuestions() {
	const slot = JD.state.calibrationQuestions;
	if (slot.questionsStatus === "pending") return;

	slot.questionsStatus = "pending";
	slot.questionsError = "";
	renderQuestionsView();

	try {
		const response = await jdFetch(api("/calibration/questions"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.questionsStatus = "error";
			slot.questionsError = `GET /calibration/questions failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {Array<CalibrationQuestion>} */ (
				await response.json()
			);
			if (!Array.isArray(data)) {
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
 * @param {HTMLElement} listEl
 */
function renderQuestionsList(listEl) {
	const slot = JD.state.calibrationQuestions;
	if (slot.questionsStatus !== "done") {
		// Pending/idle pass: leave any existing content in place. A refetch
		// over already-populated content keeps the old list visible
		// (stale-while-revalidate), so #background-view never collapses, the
		// browser never clamps its scrollTop, and the user sees no empty
		// flash. The done pass below swaps in the fresh list in one write.
		return;
	}
	// Build the fresh list in a detached fragment, then write it with a
	// single replaceChildren — no clear-then-rebuild, no empty intermediate
	// frame (the empty phase is what used to cause both the flicker and the
	// scroll clamp).
	const fragment = document.createDocumentFragment();
	if (slot.questions.length === 0) {
		const empty = document.createElement("p");
		empty.className = "view-empty";
		empty.innerText = "No recorded questions yet.";
		fragment.appendChild(empty);
	}
	for (const q of slot.questions) {
		const item = document.createElement("div");
		item.className = "calibration-qa-item";
		if (q.background_included === false) {
			item.classList.add("not-derived");
			const flag = document.createElement("span");
			flag.className = "calibration-not-derived-flag";
			flag.title = "Answer not incorporated into background.";
			item.appendChild(flag);
		}
		const questionEl = document.createElement("div");
		questionEl.className = "calibration-qa-question";
		questionEl.innerText = q.question;

		const actions = document.createElement("div");
		actions.className = "calibration-qa-actions";

		const editing = slot.editingId === q.id;
		if (editing) {
			const editEl = document.createElement("textarea");
			editEl.className = "calibration-qa-edit";
			editEl.id = "questions-edit-answer";
			editEl.rows = 2;
			editEl.value = q.answer;
			const editErrorEl = document.createElement("div");
			editErrorEl.className = "view-error";
			editErrorEl.hidden = slot.editError === "";
			if (slot.editError !== "") editErrorEl.innerText = slot.editError;
			const saveBtn = document.createElement("button");
			saveBtn.type = "button";
			saveBtn.className = "btn-sm";
			saveBtn.innerText = "Save answer";
			saveBtn.onclick = () => handleQuestionEditSave(q.id);
			const cancelBtn = document.createElement("button");
			cancelBtn.type = "button";
			cancelBtn.className = "btn-sm";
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
			// The pills wrapper keeps both pills grouped on the right under the
			// meta row's space-between (the date stays on the left).
			const pills = document.createElement("div");
			pills.className = "calibration-qa-meta-pills";
			if (q.origin_conversation_id !== null) {
				const originId = q.origin_conversation_id;
				// The pill shows the origin conversation's TITLE, resolved from the
				// shared conversation list (JD.state.conversations — the same data
				// source the sidebar renders from) with the sidebar's title
				// convention. A live lookup (not baked into the row) keeps the
				// pill in step with the app's conversation state — the row itself
				// carries only the id (the wire fact). If the conversation can't
				// be resolved (a rare race — the list was fetched, then the
				// conversation was deleted before resolution), fall back to the
				// short id; the click still surfaces the backend error as designed.
				const originConv = JD.state.conversations.find(
					(c) => c.id === originId,
				);
				const originLabel = originConv
					? originConv.title?.trim()
						? originConv.title
						: "Untitled"
					: originId.slice(0, 8);
				const originEl = document.createElement("span");
				originEl.className = "calibration-qa-origin";
				originEl.innerText = originLabel;
				originEl.title = `Open origin conversation ${originId}`;
				originEl.onclick = () => {
					window.showConversation(originId, "");
				};
				pills.appendChild(originEl);
			}
			if (q.created_by !== null) {
				const prov = formatCalibrationProvenance(q.created_by);
				const provenanceEl = document.createElement("span");
				provenanceEl.className = "calibration-qa-provenance";
				provenanceEl.innerText = prov.label;
				if (prov.title !== "") provenanceEl.title = prov.title;
				pills.appendChild(provenanceEl);
			}
			if (pills.childElementCount > 0) meta.appendChild(pills);
			const editBtn = document.createElement("button");
			editBtn.type = "button";
			editBtn.className = "btn-sm";
			editBtn.innerText = "Edit answer";
			editBtn.onclick = () => enterQuestionEdit(q.id);
			const deleteBtn = document.createElement("button");
			deleteBtn.type = "button";
			deleteBtn.className = "danger-btn btn-sm";
			deleteBtn.innerText = "Delete";
			deleteBtn.onclick = () => handleQuestionDelete(q.id);
			actions.append(editBtn, deleteBtn);
			item.append(questionEl, answerEl, meta, actions);
		}
		fragment.appendChild(item);
	}
	listEl.replaceChildren(fragment);
}

/**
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
		const response = await jdFetch(api("/calibration/questions"), {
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
		if (questionEl) questionEl.value = "";
		if (answerEl) answerEl.value = "";
		await fetchCalibrationQuestions();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.addError = `POST /calibration/questions failed: ${msg}`;
		renderQuestionsView();
	}
}

/** @param {string} id */
function enterQuestionEdit(id) {
	const slot = JD.state.calibrationQuestions;
	slot.editingId = id;
	slot.editError = "";
	renderQuestionsView();
}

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

function cancelQuestionEdit() {
	const slot = JD.state.calibrationQuestions;
	slot.editingId = null;
	slot.editError = "";
	renderQuestionsView();
}

/**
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
		const response = await jdFetch(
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

/**
 * @param {string} id
 */
async function handleQuestionDelete(id) {
	const slot = JD.state.calibrationQuestions;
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
		const response = await jdFetch(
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
		const response = await jdFetch(api("/calibration/questions"), {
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

/**
 * The pane's own `hidden` is driven by renderBackgroundView (background.js).
 */
function renderQuestionsView() {
	const slot = JD.state.calibrationQuestions;

	const pendingEl = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-pending")
	);
	if (pendingEl) {
		// A refetch over already-populated content keeps the old list
		// visible — with content on screen, an empty-state "loading"
		// indicator is noise.
		pendingEl.hidden =
			slot.questionsStatus !== "pending" || slot.questions.length > 0;
	}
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

/**
 * Also reachable mid-edit via the view-switch re-open (switchView, app.js):
 * re-showing a VISIBLE subpage runs this fresh-open path, not just the entry
 * button.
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
	// Keep slot.questions: a re-open over an already-populated subpage keeps
	// the old list visible during the refetch (no empty phase, no scroll
	// clamp). A fresh open arrives with slot.questions already [] (cleared
	// by backToBackground), which shows the pending indicator as before.
	slot.questionsError = "";
	slot.addError = "";
	slot.editingId = null;
	slot.editError = "";
	slot.deleteError = "";
	slot.notice = "";
	window.renderBackgroundView();
	fetchCalibrationQuestions();
}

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

// The entry button (background-questions-btn) lives in the background page's
// header nav row (hidden by renderBackgroundView on the subpage) but its
// handler belongs to this flow.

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

window.renderQuestionsView = renderQuestionsView;
window.fetchCalibrationQuestions = fetchCalibrationQuestions;
window.openCalibrationQuestions = openCalibrationQuestions;
window.backToBackground = backToBackground;
