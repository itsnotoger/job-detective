/// <reference path="./global.d.ts" />
/**
 * Applications view (0035): the jobs — list (GET /applications), create
 * (POST /applications), detail with inline edit (GET/PUT /applications/:id)
 * and delete (DELETE /applications/:id, with a cascade warning that names the
 * linked-conversation count), plus the job link: the composer's job picker
 * (application_id on the first POST / of a NEW conversation) and the
 * conversation header's linked-job display.
 *
 * Window globals (file:// constraint — no ES modules). Mirrors the insights.js
 * pattern: per-view state slot in JD.state, idempotent render from the slot,
 * pending/error/result driven entirely from the slot, raw error detail
 * surfaced verbatim (no obfuscation, no silent fallbacks).
 */

// --- Field groups (mirrors the backend ApplicationInput / Application fields) ---

/** Text fields (empty input = empty string on save; omitted on create). */
/** @type {Array<keyof Application>} */
const APPS_TEXT_FIELDS = [
	"company",
	"job_title",
	"source",
	"job_type",
	"resume_version",
	"job_description",
	"cover_letter",
	"initial_response",
	"reasons",
	"extra_stats",
];

/** Integer fields (empty input = leave unchanged on save; omitted on create). */
/** @type {Array<keyof Application>} */
const APPS_NUMBER_FIELDS = [
	"company_score",
	"llm_score",
	"score",
	"applicants",
	"response_delay",
];

/** Boolean status flags. */
/** @type {Array<keyof Application>} */
const APPS_BOOL_FIELDS = [
	"interview_invite",
	"code_challenge",
	"first_interview",
	"tech_interview",
	"declined_referred",
];

/** Read-only detail rows, in display order: [label, field]. */
/** @type {Array<[string, keyof Application]>} */
const APPS_DETAIL_FIELDS = [
	["ID", "id"],
	["Company", "company"],
	["Job title", "job_title"],
	["Source", "source"],
	["Job type", "job_type"],
	["Resume version", "resume_version"],
	["Company score", "company_score"],
	["LLM score", "llm_score"],
	["Your score", "score"],
	["Applicants", "applicants"],
	["Job description", "job_description"],
	["Cover letter", "cover_letter"],
	["Initial response", "initial_response"],
	["Response delay (days)", "response_delay"],
	["Interview invite", "interview_invite"],
	["Code challenge", "code_challenge"],
	["First interview", "first_interview"],
	["Tech interview", "tech_interview"],
	["Declined / referred", "declined_referred"],
	["Reasons", "reasons"],
	["Extra stats", "extra_stats"],
];

/**
 * Front-door table column headers (plan 0042 Inc 2/3), in display order.
 * Shared by the header build and the expand row's `colspan` (the caret column
 * is one extra leading column, so colspan = this length + 1).
 */
/** @type {Array<string>} */
const APPS_LIST_COLUMNS = [
	"Company",
	"Job title",
	"Source",
	"Score",
	"Created",
];

// --- Helpers ---

/**
 * Format a stored field value for the read-only detail: null renders as "—",
 * booleans as yes/no, everything else stringified as-is.
 * @param {unknown} value
 * @returns {string}
 */
function formatAppFieldValue(value) {
	if (value === null || value === undefined) return "—";
	if (typeof value === "boolean") return value ? "yes" : "no";
	return String(value);
}

/**
 * Format a created_at timestamp string for the list. A value that fails to
 * parse renders RAW (no invented formatting, no silent fallback).
 * @param {string | null} value
 * @returns {string}
 */
function formatAppDateTime(value) {
	if (value === null || value === "") return "—";
	const normalized = value.includes(" ") ? value.replace(" ", "T") : value;
	const d = new Date(normalized);
	if (Number.isNaN(d.getTime())) return value;
	return d.toLocaleString();
}

/**
 * Look up a job's "Company — Job title" label in the shared cache
 * (JD.state.applications.items).
 * @param {string} applicationId
 * @returns {string | null} the label, or null when the id is not in the cache.
 */
function getApplicationLabel(applicationId) {
	const item = JD.state.applications.items.find((i) => i.id === applicationId);
	if (!item) return null;
	return item.job_title ? `${item.company} — ${item.job_title}` : item.company;
}

/**
 * Read a form field's text value by name. `form.elements.namedItem` returns
 * `Element | RadioNodeList`, which carries no `.value` — narrow to the input
 * types that do. Returns `""` when the element is absent or a type without a
 * value (never invents one).
 * @param {HTMLFormElement} form
 * @param {string} name
 * @returns {string}
 */
function readAppFieldText(form, name) {
	const el = form.elements.namedItem(name);
	if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
		return el.value;
	}
	return "";
}

/**
 * Ensure the job cache is loaded before a label lookup: fetch when idle or on
 * a prior error, but NEVER refetch a done list (terminates; a done cache that
 * lacks the id means the job is genuinely not in GET /applications, and the
 * caller surfaces the raw id rather than guessing).
 */
async function ensureApplicationsLoaded() {
	const slot = JD.state.applications;
	if (slot.listStatus === "pending" || slot.listStatus === "done") return;
	await fetchApplications();
}

// --- List (GET /applications) ---

/**
 * Fetch GET /applications into the state slot. The slot's `items` doubles as
 * the shared job cache for the composer picker and the conversation header.
 * Never cancelled on view switch: the promise settles and re-renders.
 */
async function fetchApplications() {
	const slot = JD.state.applications;
	// Never overlap: ignore a second fetch while one is in flight.
	if (slot.listStatus === "pending") return;

	slot.listStatus = "pending";
	renderApplicationsView();

	try {
		const response = await fetch(api("/applications"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.listStatus = "error";
			slot.listError = `GET /applications failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = await response.json();
			if (!Array.isArray(data)) {
				// No fallback / no obfuscation: surface the raw unexpected shape.
				slot.listStatus = "error";
				slot.listError = `GET /applications returned an unexpected shape (no array): ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				slot.items = /** @type {Array<ApplicationListItem>} */ (data);
				slot.listStatus = "done";
				slot.listError = "";
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.listStatus = "error";
		slot.listError = `GET /applications failed: ${msg}`;
	}
	renderApplicationsView();
}

/**
 * Build the front-door table (Company · Job title · Source · Score · Created)
 * into #apps-list. Cell content is written via innerText (no HTML injection).
 * Clicking a row opens the detail.
 * @param {HTMLElement} listEl
 */
function renderAppsList(listEl) {
	const slot = JD.state.applications;
	listEl.innerHTML = "";
	if (slot.items.length === 0) {
		const empty = document.createElement("p");
		empty.className = "view-empty";
		empty.innerText =
			slot.listStatus === "done" ? "No applications yet — create one." : "";
		listEl.appendChild(empty);
		return;
	}
	const table = document.createElement("table");
	table.className = "apps-table";
	const thead = document.createElement("thead");
	const headRow = document.createElement("tr");
	// Leading caret column (empty header) so the header cell count matches the
	// rows (caret + the APPS_LIST_COLUMNS data columns).
	const caretHead = document.createElement("th");
	caretHead.className = "apps-caret";
	headRow.appendChild(caretHead);
	for (const label of APPS_LIST_COLUMNS) {
		const th = document.createElement("th");
		th.innerText = label;
		headRow.appendChild(th);
	}
	// Trailing Actions column (the per-row Open / Chat buttons).
	const actionsHead = document.createElement("th");
	actionsHead.className = "apps-actions";
	actionsHead.innerText = "Actions";
	headRow.appendChild(actionsHead);
	thead.appendChild(headRow);
	const tbody = document.createElement("tbody");
	for (const item of slot.items) {
		const row = document.createElement("tr");
		const isExpanded = slot.expandedId === item.id;
		// Leading expand caret: ▸ collapsed / ▾ expanded. Its own click toggles
		// the single-expand marker WITHOUT opening the detail pane
		// (stopPropagation keeps it out of the row's selectApplication handler);
		// clicking anywhere else on the row still opens the detail.
		const caret = document.createElement("td");
		caret.className = "apps-caret";
		caret.innerText = isExpanded ? "▾" : "▸";
		caret.setAttribute("aria-label", isExpanded ? "Collapse" : "Expand");
		caret.onclick = (e) => {
			e.stopPropagation();
			slot.expandedId = isExpanded ? null : item.id;
			renderApplicationsView();
		};
		const company = document.createElement("td");
		company.className = "apps-cell-company";
		company.innerText = item.company;
		const title = document.createElement("td");
		title.innerText = item.job_title ?? "";
		const source = document.createElement("td");
		source.innerText = item.source ?? "—";
		const score = document.createElement("td");
		score.className = "apps-cell-score";
		score.innerText = item.score === null ? "—" : String(item.score);
		const when = document.createElement("td");
		when.className = "apps-cell-created";
		when.innerText = formatAppDateTime(item.created_at);
		// Trailing actions cell (0042 Inc 4): Open (the existing detail pane)
		// + Chat (chatForApplication). Both stopPropagation so clicking a button
		// does NOT also fire the row's selectApplication handler.
		const actionsCell = document.createElement("td");
		actionsCell.className = "apps-actions";
		const openBtn = document.createElement("button");
		openBtn.className = "apps-action-btn";
		openBtn.innerText = "Open";
		openBtn.title = "Open the detail pane for this job";
		openBtn.onclick = (e) => {
			e.stopPropagation();
			selectApplication(item.id);
		};
		const chatBtn = document.createElement("button");
		chatBtn.className = "apps-action-btn";
		chatBtn.innerText = "Chat";
		chatBtn.title =
			"Chat: reopen this job's most recent conversation, or start a new one linked to it";
		chatBtn.onclick = (e) => {
			e.stopPropagation();
			chatForApplication(item.id);
		};
		actionsCell.append(openBtn, chatBtn);
		row.append(caret, company, title, source, score, when, actionsCell);
		row.onclick = () => selectApplication(item.id);
		tbody.appendChild(row);
		if (isExpanded) {
			// Zero-fetch inline detail: re-use the row's already-present full
			// detail (D2's richer projection) — no GET /applications/:id here.
			const expandRow = document.createElement("tr");
			expandRow.className = "apps-expand-row";
			const expandCell = document.createElement("td");
			expandCell.className = "apps-expand-detail";
			// Span the caret column + the data columns + the actions column
			// (matches the header count).
			expandCell.colSpan = APPS_LIST_COLUMNS.length + 2;
			expandCell.appendChild(buildAppDetailReadonly(item));
			expandRow.appendChild(expandCell);
			tbody.appendChild(expandRow);
		}
	}
	table.append(thead, tbody);
	listEl.appendChild(table);
}

// --- Detail (GET /applications/:id) ---

/**
 * Build the read-only detail (every field, in display order) as a definition
 * list. Cell content is written via innerText (no HTML injection).
 * @param {Application} app
 * @returns {HTMLDListElement}
 */
function buildAppDetailReadonly(app) {
	const dl = document.createElement("dl");
	dl.className = "apps-detail-dl";
	for (const [label, field] of APPS_DETAIL_FIELDS) {
		const dt = document.createElement("dt");
		dt.innerText = label;
		const dd = document.createElement("dd");
		dd.innerText = formatAppFieldValue(app[field]);
		dl.append(dt, dd);
	}
	return dl;
}

/**
 * Load the full row for one job (GET /applications/:id). A 404 body carries
 * the raw id detail — surfaced verbatim.
 * @param {string} id
 */
async function loadAppDetail(id) {
	const slot = JD.state.applications;
	try {
		const response = await fetch(api(`/applications/${id}`));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.detailStatus = "error";
			slot.detail = null;
			slot.detailError = `GET /applications/${id} failed (HTTP ${response.status}): ${errMsg}`;
			return;
		}
		const data = /** @type {Application} */ (await response.json());
		if (typeof data.company !== "string") {
			// No fallback / no obfuscation: surface the raw unexpected shape.
			slot.detailStatus = "error";
			slot.detail = null;
			slot.detailError = `application ${id} returned an unexpected shape: ${JSON.stringify(data).slice(0, 500)}`;
			return;
		}
		slot.detailStatus = "done";
		slot.detail = data;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailStatus = "error";
		slot.detail = null;
		slot.detailError = `GET /applications/${id} failed: ${msg}`;
	}
}

/**
 * Load this job's linked conversations (GET /applications/:id/conversations —
 * the 0044 m2m, newest first).
 * @param {string} id
 */
async function loadLinkedConversations(id) {
	const slot = JD.state.applications;
	try {
		const response = await fetch(api(`/applications/${id}/conversations`));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.linkedConvsStatus = "error";
			slot.linkedConvs = [];
			slot.linkedConvsError = `GET /applications/${id}/conversations failed (HTTP ${response.status}): ${errMsg}`;
			return;
		}
		const rows = /** @type {Array<JDJobConversationItem>} */ (
			await response.json()
		);
		slot.linkedConvs = rows;
		slot.linkedConvsStatus = "done";
		slot.linkedConvsError = "";
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.linkedConvsStatus = "error";
		slot.linkedConvs = [];
		slot.linkedConvsError = `GET /applications/${id}/conversations failed: ${msg}`;
	}
}

/**
 * Open the detail for one job (from a list row). Resets edit mode and the
 * linked-conversation list, then loads both from the backend.
 * @param {string} id
 */
async function selectApplication(id) {
	const slot = JD.state.applications;
	// Never overlap: ignore a second select while a detail load is in flight.
	if (slot.detailStatus === "pending") return;

	slot.selectedId = id;
	slot.detailStatus = "pending";
	slot.detail = null;
	slot.detailError = "";
	slot.editing = false;
	slot.editError = "";
	slot.linkedConvsStatus = "pending";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	slot.notice = "";
	renderApplicationsView();

	await loadAppDetail(id);
	await loadLinkedConversations(id);
	renderApplicationsView();
}

/**
 * Per-row "Chat" action (0042 Inc 4): resolve the job's most-recently-active
 * linked conversation via the 0044 resolver (GET
 * /applications/:id/conversations/most-recent) and open it; when the job is
 * known but linked to no conversation, start a FRESH one with this job
 * pre-selected so the first message creates the conversation AND the m2m link
 * (the link-at-birth mechanism: application_id on the first POST /).
 * Errors are surfaced verbatim (status + raw body), never swallowed or
 * obfuscated.
 * @param {string} applicationId
 */
async function chatForApplication(applicationId) {
	let response;
	try {
		response = await fetch(
			api(`/applications/${applicationId}/conversations/most-recent`),
		);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		console.error(
			`chatForApplication: GET most-recent failed for ${applicationId}: ${msg}`,
		);
		return;
	}
	if (!response.ok) {
		// Non-2xx (e.g. the 404 for an unknown job): surface the raw body.
		let body = "";
		try {
			body = await response.text();
		} catch (_err) {
			// The status is already surfaced; an unreadable body stays empty.
		}
		console.error(
			`chatForApplication: GET most-recent failed (HTTP ${response.status}) for ${applicationId}: ${body}`,
		);
		return;
	}
	let data;
	try {
		data = /** @type {{ conversation_id: string | null }} */ (
			await response.json()
		);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		console.error(
			`chatForApplication: GET most-recent returned a non-JSON body for ${applicationId}: ${msg}`,
		);
		return;
	}
	const conversationId = data.conversation_id;
	if (typeof conversationId === "string" && conversationId !== "") {
		// A linked conversation exists — reopen the most-recently-active one
		// (showConversation fetches it and performs the view switch).
		await window.showConversation(conversationId, "");
		return;
	}
	// No linked conversation — start a fresh one with this job pre-selected,
	// so the first message creates the conversation AND the link (at birth).
	window.resetConversationState();
	const jobPicker = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("job-picker")
	);
	if (jobPicker) jobPicker.value = applicationId;
	await window.updateJobPicker();
	switchView("conversation");
	window.fetchConversations();
}

/**
 * Leave the detail pane and return to the list (clears the held detail,
 * edit mode, and linked-conversation list).
 */
function backToList() {
	const slot = JD.state.applications;
	slot.selectedId = null;
	slot.detailStatus = "idle";
	slot.detail = null;
	slot.detailError = "";
	slot.editing = false;
	slot.editError = "";
	slot.linkedConvsStatus = "idle";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	renderApplicationsView();
}

// --- Create (POST /applications) ---

/**
 * Open the create form pane (from the list). The form itself is static HTML;
 * its fields are reset when opened/closed so a stale draft never leaks in.
 */
function openCreateForm() {
	const slot = JD.state.applications;
	// The create pane and the detail pane are mutually exclusive.
	if (slot.selectedId !== null) return;
	slot.creating = true;
	slot.createError = "";
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (form) form.reset();
	renderApplicationsView();
	const companyInput = form?.elements.namedItem("company");
	if (companyInput instanceof HTMLInputElement) companyInput.focus();
}

/** Close the create form pane (discards the draft). */
function closeCreateForm() {
	const slot = JD.state.applications;
	slot.creating = false;
	slot.createError = "";
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (form) form.reset();
	renderApplicationsView();
}

/**
 * Create a job from the create form (POST /applications). `company` is
 * required (a local error, not an invented default); optional text/number
 * fields are sent ONLY when non-empty (absent = NULL on create), and the
 * status flags are sent explicitly (checked = true, unchecked = false).
 * On success the returned id appears in the list.
 * @param {SubmitEvent} e
 */
async function handleAppsCreate(e) {
	e.preventDefault();
	const slot = JD.state.applications;

	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (!form) return;

	const company = readAppFieldText(form, "company").trim();
	if (company === "") {
		slot.createError = "Company is required.";
		renderApplicationsView();
		return;
	}

	const body = /** @type {Record<string, unknown>} */ ({ company });
	for (const f of APPS_TEXT_FIELDS) {
		if (f === "company") continue;
		const value = readAppFieldText(form, f);
		if (value !== "") body[f] = value;
	}
	for (const f of APPS_NUMBER_FIELDS) {
		const value = readAppFieldText(form, f).trim();
		if (value === "") continue;
		const n = Number(value);
		if (!Number.isInteger(n)) {
			slot.createError = `Invalid number for ${f}: "${value}" (integers only).`;
			renderApplicationsView();
			return;
		}
		body[f] = n;
	}
	for (const f of APPS_BOOL_FIELDS) {
		const el = form.elements.namedItem(f);
		body[f] = el instanceof HTMLInputElement && el.checked;
	}

	slot.createError = "";
	const submitBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("apps-create-submit-btn")
	);
	if (submitBtn) submitBtn.disabled = true;

	try {
		const response = await fetch(api("/applications"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.createError = `POST /applications failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDApplicationCreateResponse} */ (
				await response.json()
			);
			slot.creating = false;
			slot.notice = `Created application ${data.id}.`;
			// The returned id appears in the list — refetch it.
			await fetchApplications();
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.createError = `POST /applications failed: ${msg}`;
	} finally {
		if (submitBtn) submitBtn.disabled = false;
	}
	renderApplicationsView();
}

// --- Inline edit (PUT /applications/:id, partial update) ---

/**
 * Enter inline-edit mode: prefill the edit form from the authoritative row
 * (GET result) and show it in place of the read-only detail. The prefill
 * happens HERE (not in the idempotent render) so a view switch can never
 * wipe a draft mid-edit.
 */
function enterEditMode() {
	const slot = JD.state.applications;
	const detail = slot.detail;
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (!detail || !form || slot.detailStatus !== "done") return;

	for (const f of [...APPS_TEXT_FIELDS, ...APPS_NUMBER_FIELDS]) {
		const input = form.elements.namedItem(f);
		if (
			input instanceof HTMLInputElement ||
			input instanceof HTMLTextAreaElement
		) {
			input.value = detail[f] == null ? "" : String(detail[f]);
		}
	}
	for (const f of APPS_BOOL_FIELDS) {
		const input = form.elements.namedItem(f);
		if (input instanceof HTMLInputElement) input.checked = detail[f] === true;
	}

	slot.editing = true;
	slot.editError = "";
	slot.detailError = "";
	renderApplicationsView();
}

/** Leave inline-edit mode (discards the draft; the row is untouched). */
function exitEditMode() {
	const slot = JD.state.applications;
	slot.editing = false;
	slot.editError = "";
	renderApplicationsView();
}

/**
 * Save the edit form (PUT /applications/:id). Sends ONLY the fields the user
 * actually changed — a field equal to the prefilled value is omitted (absent
 * = unchanged, per the backend partial-update contract). Text: empty sets the
 * column to the empty string. Numeric: empty CANNOT be expressed (absent or
 * null both mean unchanged) and is reported, not silently dropped. Booleans:
 * the checkbox state is sent when it differs from the stored flag.
 * On success the detail is re-fetched (authoritative).
 * @param {Event} e
 */
async function handleAppsSave(e) {
	e.preventDefault();
	const slot = JD.state.applications;
	const original = slot.detail;
	const id = slot.selectedId;
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (!original || !id || !form) return;

	const body = /** @type {Record<string, unknown>} */ ({});
	const clearedNumeric = [];
	for (const f of APPS_TEXT_FIELDS) {
		const input = form.elements.namedItem(f);
		const value =
			input instanceof HTMLInputElement || input instanceof HTMLTextAreaElement
				? input.value
				: String(original[f] ?? "");
		if (value !== (original[f] ?? "")) body[f] = value;
	}
	for (const f of APPS_NUMBER_FIELDS) {
		const input = form.elements.namedItem(f);
		const value =
			input instanceof HTMLInputElement
				? input.value.trim()
				: original[f] == null
					? ""
					: String(original[f]);
		const shown = original[f] == null ? "" : String(original[f]);
		if (value === shown) continue; // unchanged — omit
		if (value === "") {
			// The API cannot clear a number (absent or null = unchanged).
			clearedNumeric.push(f);
			continue;
		}
		const n = Number(value);
		if (!Number.isInteger(n)) {
			slot.editError = `Invalid number for ${f}: "${value}" (integers only).`;
			renderApplicationsView();
			return;
		}
		body[f] = n;
	}
	for (const f of APPS_BOOL_FIELDS) {
		const input = form.elements.namedItem(f);
		const checked = input instanceof HTMLInputElement && input.checked;
		if (checked !== (original[f] === true)) body[f] = checked;
	}

	if (Object.keys(body).length === 0) {
		slot.editError =
			clearedNumeric.length > 0
				? `No fields to save: the only change was clearing ${clearedNumeric.join(", ")} — numeric fields cannot be cleared via the API and are left unchanged.`
				: "No fields changed.";
		renderApplicationsView();
		return;
	}

	slot.editError = "";
	const saveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("apps-save-btn")
	);
	if (saveBtn) saveBtn.disabled = true;
	slot.detailStatus = "pending";
	slot.detailError = "";

	try {
		const response = await fetch(api(`/applications/${id}`), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			// The row is unchanged — keep it displayed (status back to done).
			slot.detailStatus = "done";
			slot.detailError = `PUT /applications/${id} failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDApplicationUpdateResponse} */ (
				await response.json()
			);
			slot.notice = `Updated ${data.fields_updated} field(s).`;
			if (clearedNumeric.length > 0) {
				slot.notice += ` Note: ${clearedNumeric.join(
					", ",
				)} were cleared locally, but numeric fields cannot be cleared via the API and were left unchanged.`;
			}
			slot.editing = false;
			// Authoritative re-fetch: the detail shows what the PUT actually wrote.
			await loadAppDetail(id);
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailStatus = "done";
		slot.detailError = `PUT /applications/${id} failed: ${msg}`;
	} finally {
		if (saveBtn) saveBtn.disabled = false;
	}
	renderApplicationsView();
}

// --- Delete (DELETE /applications/:id, cascade warning) ---

/**
 * Delete the selected job. BEFORE the DELETE, BOTH counts are verified with
 * FRESH reads: the linked-conversation count (GET /applications/:id/conversations
 * — the 0044 m2m) AND the calibration Q&A count (GET
 * /calibration/questions?application_id=). Deleting a job removes its
 * `conversation_applications` link rows (the linked conversations SURVIVE) and
 * cascade-deletes only its calibration Q&A. The confirm dialog names exactly
 * what is removed, by count; if either verification fails, the delete is
 * aborted (no guessing the count). After the DELETE the response's
 * `links_removed` is the authoritative link count — a disagreement with the
 * pre-delete client count is surfaced, never silently reconciled.
 */
async function handleAppsDelete() {
	const slot = JD.state.applications;
	const id = slot.selectedId;
	if (!id || slot.detailStatus === "pending") return;
	const label = slot.detail ? slot.detail.company : id;

	// 1. Verify the counts client-side (fresh reads).
	let linked = /** @type {Array<JDJobConversationItem>} */ ([]);
	let qa = /** @type {Array<CalibrationQuestion>} */ ([]);
	try {
		const convResponse = await fetch(api(`/applications/${id}/conversations`));
		if (!convResponse.ok)
			throw new Error(await extractErrorMessage(convResponse));
		linked = /** @type {Array<JDJobConversationItem>} */ (
			await convResponse.json()
		);

		const qaResponse = await fetch(
			api(`/calibration/questions?application_id=${encodeURIComponent(id)}`),
		);
		if (!qaResponse.ok) throw new Error(await extractErrorMessage(qaResponse));
		qa = /** @type {Array<CalibrationQuestion>} */ (await qaResponse.json());
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailError = `Cannot verify the counts (GET /applications/${id}/conversations or GET /calibration/questions failed: ${msg}) — delete aborted.`;
		renderApplicationsView();
		return;
	}
	const count = linked.length;
	const qaCount = qa.length;
	const names =
		count > 0
			? linked
					.map(
						(c) =>
							`  - ${c.title && c.title.trim() !== "" ? c.title : "Untitled"} (${c.id.slice(0, 8)})`,
					)
					.join("\n")
			: "";
	const qaNames =
		qaCount > 0 ? qa.map((q) => `  - ${q.question}`).join("\n") : "";
	const ok = confirm(
		`Delete application "${label}"?\n\nThis will remove:\n  - ${count} link(s) to conversation(s) (the conversations themselves survive)\n  - ${qaCount} calibration question(s).${names ? `\n\nLinked conversations (unlinked, not deleted):\n${names}` : ""}${qaNames ? `\n\nCalibration questions (deleted):\n${qaNames}` : ""}`,
	);
	if (!ok) return;

	// 2. DELETE.
	try {
		const response = await fetch(api(`/applications/${id}`), {
			method: "DELETE",
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.detailError = `DELETE /applications/${id} failed (HTTP ${response.status}): ${errMsg}`;
			renderApplicationsView();
			return;
		}
		const data = /** @type {JDApplicationDeleteResponse} */ (
			await response.json()
		);
		let notice = `Deleted application ${id}; the backend removed ${data.links_removed} link(s) (authoritative link count).`;
		if (data.links_removed !== count) {
			// Surface the disagreement — do not silently reconcile.
			notice = `COUNT MISMATCH: the backend removed ${data.links_removed} link(s), but the pre-delete client-side count was ${count}. ${notice}`;
		}
		slot.notice = notice;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailError = `DELETE /applications/${id} failed: ${msg}`;
		renderApplicationsView();
		return;
	}

	// 3. If the deleted job was linked to the OPEN conversation, its link
	// row is gone (0044: the conversation SURVIVES the delete — only the
	// link rows are removed). Remove just that id from the conversation's
	// linked-job SET and write the remainder back — NOT a full reset (the
	// conversation is still valid) and NOT a clear to [] (any sibling links
	// survive). Groundwork for a conversation carrying multiple jobs: the
	// chip reflects all remaining links, not just "gone or empty".
	if (JD.state.currentConversationApplicationIds.includes(id)) {
		JD.state.currentConversationApplicationIds =
			JD.state.currentConversationApplicationIds.filter((aid) => aid !== id);
		await window.updateConversationJobDisplay(
			JD.state.currentConversationApplicationIds,
		);
		window.updateJobPicker();
	}
	backToList();
	window.fetchConversations();
	await fetchApplications();
}

// --- Render (idempotent: safe on every view switch and slot update) ---

/**
 * Build the linked-conversation list for the detail (click opens the
 * conversation in the existing conversation view).
 * @param {HTMLElement} listEl
 */
function renderLinkedConvsList(listEl) {
	const slot = JD.state.applications;
	listEl.innerHTML = "";
	if (slot.linkedConvsStatus === "done" && slot.linkedConvs.length === 0) {
		const li = document.createElement("li");
		li.className = "view-empty";
		li.innerText = "No conversations linked to this job yet.";
		listEl.appendChild(li);
		return;
	}
	for (const conv of slot.linkedConvs) {
		const li = document.createElement("li");
		li.className = "apps-conv-item";
		const title =
			conv.title && conv.title.trim() !== "" ? conv.title : "Untitled";
		li.innerText = title;
		li.title = `Open conversation ${conv.id}`;
		li.onclick = () => {
			window.showConversation(conv.id, conv.model_id || "");
		};
		listEl.appendChild(li);
	}
}

/**
 * Render the Applications view from its held state slot (JD.state.applications).
 * Idempotent: safe to call on every view switch and after each slot update.
 * Drives pane visibility (list / create / detail), pending indicators, error
 * slots, the notice banner, and the action buttons entirely from the slot
 * (single source of truth). The edit form's DRAFT is never rebuilt here (see
 * enterEditMode).
 */
function renderApplicationsView() {
	const slot = JD.state.applications;
	const inDetail = slot.selectedId !== null;

	// Panes: list / create / detail are mutually exclusive.
	const createForm = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-create-form")
	);
	const listPane = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-list-pane")
	);
	const detailPane = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-pane")
	);
	if (createForm) createForm.hidden = !slot.creating;
	if (listPane) listPane.hidden = slot.creating || inDetail;
	if (detailPane) detailPane.hidden = !inDetail || slot.creating;

	// Notice banner (create/delete outcomes, cascade mismatch).
	const noticeEl = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-notice")
	);
	if (noticeEl) {
		noticeEl.hidden = slot.notice === "";
		if (slot.notice !== "") noticeEl.innerText = slot.notice;
	}

	// Action buttons.
	const newBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-new-btn")
	);
	if (newBtn) newBtn.hidden = slot.creating || inDetail;
	const backBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-back-btn")
	);
	if (backBtn) backBtn.hidden = !inDetail;
	const editBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-edit-btn")
	);
	if (editBtn)
		editBtn.hidden = !inDetail || slot.editing || slot.detailStatus !== "done";
	const saveBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-save-btn")
	);
	if (saveBtn) saveBtn.hidden = !slot.editing;
	const cancelEditBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-cancel-edit-btn")
	);
	if (cancelEditBtn) cancelEditBtn.hidden = !slot.editing;
	const deleteBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-delete-btn")
	);
	if (deleteBtn) deleteBtn.hidden = !inDetail || slot.editing;
	// 0036: "Calibrate this job" — visible on a loaded, non-editing detail.
	const calibrateBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-calibrate-btn")
	);
	if (calibrateBtn)
		calibrateBtn.hidden =
			!inDetail || slot.editing || slot.detailStatus !== "done";

	// Create pane.
	const createErr = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-create-error")
	);
	if (createErr) {
		createErr.hidden = slot.createError === "";
		if (slot.createError !== "") createErr.innerText = slot.createError;
	}

	// List pane.
	const pendingEl = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-pending")
	);
	if (pendingEl) pendingEl.hidden = slot.listStatus !== "pending";
	const listErr = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-error")
	);
	if (listErr) {
		listErr.hidden = slot.listStatus !== "error";
		if (slot.listStatus === "error") listErr.innerText = slot.listError;
	}
	const listEl = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-list")
	);
	if (listEl && !slot.creating && !inDetail) renderAppsList(listEl);

	// Detail pane.
	const detailPending = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-pending")
	);
	if (detailPending) detailPending.hidden = slot.detailStatus !== "pending";
	const detailErr = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-error")
	);
	if (detailErr) {
		detailErr.hidden = slot.detailError === "";
		if (slot.detailError !== "") detailErr.innerText = slot.detailError;
	}
	const readonlyEl = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-readonly")
	);
	if (readonlyEl) {
		const showReadonly = slot.detailStatus === "done" && !slot.editing;
		readonlyEl.hidden = !showReadonly;
		if (showReadonly && slot.detail) {
			readonlyEl.innerHTML = "";
			readonlyEl.appendChild(buildAppDetailReadonly(slot.detail));
		}
	}
	const editForm = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (editForm) editForm.hidden = !slot.editing;
	const editErr = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-edit-error")
	);
	if (editErr) {
		editErr.hidden = slot.editError === "";
		if (slot.editError !== "") editErr.innerText = slot.editError;
	}

	// Linked conversations (rendered for a loaded, non-editing detail).
	const convsErr = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-linked-convs-error")
	);
	if (convsErr) {
		convsErr.hidden = slot.linkedConvsStatus !== "error";
		if (slot.linkedConvsStatus === "error")
			convsErr.innerText = slot.linkedConvsError;
	}
	const convsList = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-linked-convs-list")
	);
	if (convsList) {
		if (slot.detailStatus === "done" && !slot.editing) {
			renderLinkedConvsList(convsList);
		} else {
			convsList.innerHTML = "";
		}
	}
}

// --- Job link: composer picker + conversation header (0035 section 3) ---

/**
 * Populate the composer's job select from the shared cache: an "unlinked"
 * default plus one option per job ("Company — Job title"). The current
 * selection is preserved when it is still a valid id.
 * @param {HTMLSelectElement} select
 */
function populateJobPickerSelect(select) {
	const previous = select.value;
	const fragment = document.createDocumentFragment();
	const none = document.createElement("option");
	none.value = "";
	none.innerText = "unlinked";
	fragment.appendChild(none);
	for (const item of JD.state.applications.items) {
		const opt = document.createElement("option");
		opt.value = item.id;
		opt.innerText = item.job_title
			? `${item.company} — ${item.job_title}`
			: item.company;
		fragment.appendChild(opt);
	}
	select.innerHTML = "";
	select.appendChild(fragment);
	if (
		previous !== "" &&
		JD.state.applications.items.some((i) => i.id === previous)
	) {
		select.value = previous;
	}
}

/**
 * Refresh the composer's job picker from the cross-module id channel:
 * - NEW conversation (no current-conversation-id): an enabled select — the
 *   picked job's application_id is sent on the first POST / (link at birth).
 * - Open conversation: the link is IMMUTABLE — the select is hidden and a
 *   read-only "Job: ..." display is shown (all linked jobs comma-separated —
 *   0044 m2m, M:N; the raw id when a job is not in the cache — no
 *   obfuscation).
 */
async function updateJobPicker() {
	const select = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("job-picker")
	);
	const linkEl = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job-link")
	);
	const labelEl = /** @type {HTMLElement | null} */ (
		document.getElementById("job-picker-label")
	);
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!select || !linkEl || !convIdInput) return;

	if (convIdInput.value !== "") {
		// Open conversation: immutable link — read-only display.
		select.hidden = true;
		if (labelEl) labelEl.hidden = true;
		linkEl.hidden = false;
		const appIds = JD.state.currentConversationApplicationIds;
		if (appIds.length === 0) {
			linkEl.innerText = "Job: — (unlinked)";
			linkEl.title = "This conversation is not linked to a job.";
			return;
		}
		await ensureApplicationsLoaded();
		const labels = appIds.map((id) => getApplicationLabel(id) ?? id);
		linkEl.innerText = `Job: ${labels.join(", ")}`;
		const missing = appIds.filter((id) => getApplicationLabel(id) === null);
		linkEl.title =
			missing.length === 0
				? appIds.join(", ")
				: `Jobs ${missing.join(", ")} were not in the GET /applications cache — showing the raw id.`;
		return;
	}

	// New conversation: the picker is live.
	select.hidden = false;
	if (labelEl) labelEl.hidden = false;
	linkEl.hidden = true;
	populateJobPickerSelect(select);
}

/**
 * Show the open conversation's linked jobs (0044 m2m, M:N — several jobs
 * comma-separated, degrading to one in the common link-at-birth case) in
 * the conversation header; clears the display when the id list is empty
 * (unlinked). Labels come from the shared job cache (fetched when
 * idle/on error); a done cache that lacks an id shows the RAW id for that
 * entry (no obfuscation, no invented label).
 * @param {string[]} applicationIds
 */
async function updateConversationJobDisplay(applicationIds) {
	const el = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (!el) return;
	if (applicationIds.length === 0) {
		el.innerText = "";
		el.title = "";
		return;
	}
	await ensureApplicationsLoaded();
	const labels = applicationIds.map((id) => getApplicationLabel(id) ?? id);
	el.innerText = `Job: ${labels.join(", ")}`;
	const missing = applicationIds.filter(
		(id) => getApplicationLabel(id) === null,
	);
	el.title =
		missing.length === 0
			? applicationIds.join(", ")
			: `Jobs ${missing.join(", ")} were not in the GET /applications cache — showing the raw id.`;
}

// --- Wiring (view-internal buttons; defer scripts run after the DOM is
// parsed, so these elements exist). The sidebar nav button is wired in app.js. ---

const appsNewBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-new-btn")
);
if (appsNewBtn) appsNewBtn.onclick = openCreateForm;

const appsBackBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-back-btn")
);
if (appsBackBtn) appsBackBtn.onclick = backToList;

const appsEditBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-edit-btn")
);
if (appsEditBtn) appsEditBtn.onclick = enterEditMode;

const appsSaveBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-save-btn")
);
if (appsSaveBtn) appsSaveBtn.onclick = handleAppsSave;

const appsCancelEditBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-cancel-edit-btn")
);
if (appsCancelEditBtn) appsCancelEditBtn.onclick = exitEditMode;

const appsDeleteBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-delete-btn")
);
if (appsDeleteBtn) appsDeleteBtn.onclick = handleAppsDelete;

// 0036: "Calibrate this job" — open the Calibration view scoped to the
// selected job. The button is only visible on a loaded detail (selectedId is
// set), but read it at click time and guard anyway (no invented id).
const appsCalibrateBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-calibrate-btn")
);
if (appsCalibrateBtn)
	appsCalibrateBtn.onclick = () => {
		const selectedId = JD.state.applications.selectedId;
		if (selectedId !== null) window.openCalibration(selectedId);
	};

const appsCreateCancelBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-create-cancel-btn")
);
if (appsCreateCancelBtn) appsCreateCancelBtn.onclick = closeCreateForm;

const appsCreateForm = /** @type {HTMLFormElement | null} */ (
	document.getElementById("apps-create-form")
);
if (appsCreateForm) appsCreateForm.onsubmit = handleAppsCreate;

const appsEditForm = /** @type {HTMLFormElement | null} */ (
	document.getElementById("apps-detail-edit-form")
);
if (appsEditForm) appsEditForm.onsubmit = handleAppsSave;

// --- Window globals (file:// pattern: no ES modules) ---
window.renderApplicationsView = renderApplicationsView;
window.fetchApplications = fetchApplications;
window.chatForApplication = chatForApplication;
window.updateJobPicker = updateJobPicker;
window.updateConversationJobDisplay = updateConversationJobDisplay;
window.getApplicationLabel = getApplicationLabel;
