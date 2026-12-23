/// <reference path="./global.d.ts" />

async function fetchApplications() {
	const slot = JD.state.applications;
	if (slot.listStatus === "pending") return;

	slot.listStatus = "pending";
	renderApplicationsView();

	try {
		const response = await jdFetch(api("/applications"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.listStatus = "error";
			slot.listError = `GET /applications failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = await response.json();
			if (!Array.isArray(data)) {
				slot.listStatus = "error";
				slot.listError = `GET /applications returned an unexpected shape (no array): ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				slot.items = /** @type {Array<Application>} */ (data);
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
 * @param {string} state
 * @returns {string}
 */
function appStateBadgeClass(state) {
	if (state === "to_apply") return " apps-state-toapply";
	if (state === "our_turn") return " apps-state-active";
	if (state === "their_turn") return " apps-state-awaiting";
	if (state === "reopened") return " apps-state-reopened";
	if (state === "closed") return " apps-state-closed";
	return "";
}

/**
 * @param {string} state
 * @returns {HTMLSpanElement}
 */
function buildAppStateBadge(state) {
	const badge = document.createElement("span");
	badge.className = `apps-state${appStateBadgeClass(state)}`;
	badge.innerText = state;
	badge.title = `action_state: ${state}`;
	return badge;
}

/**
 * @param {string | null} outcome
 * @returns {string}
 */
function appOutcomeBadgeClass(outcome) {
	if (outcome === "offer_accepted") return " apps-outcome-accepted";
	if (outcome === "offer_declined") return " apps-outcome-declined";
	if (outcome === "rejected") return " apps-outcome-rejected";
	if (outcome === "ghosted") return " apps-outcome-ghosted";
	if (outcome === "withdrawn") return " apps-outcome-withdrawn";
	return "";
}

/**
 * @param {string | null} outcome
 * @returns {HTMLSpanElement}
 */
function buildAppOutcomeBadge(outcome) {
	const badge = document.createElement("span");
	if (outcome === null || outcome === undefined || outcome === "") {
		badge.innerText = "—";
		return badge;
	}
	badge.className = `apps-outcome${appOutcomeBadgeClass(outcome)}`;
	badge.innerText = outcome;
	badge.title = `outcome: ${outcome}`;
	return badge;
}

/**
 * @param {string | null} value
 * @returns {string}
 */
function appStageCellClass(value) {
	if (value === "scheduled") return " apps-stage-scheduled";
	if (value === "passed") return " apps-stage-passed";
	if (value === "failed") return " apps-stage-failed";
	if (value === "not_applicable") return " apps-stage-na";
	return "";
}

/**
 * @param {Application} app
 * @returns {HTMLSpanElement}
 */
function buildAppStageStrip(app) {
	const wrap = document.createElement("span");
	wrap.className = "apps-stages";
	for (const field of APPS_STAGE_COLUMNS) {
		const value = /** @type {string | null} */ (app[field]);
		const cell = document.createElement("span");
		cell.className = `apps-stage-cell${appStageCellClass(value)}`;
		cell.innerText = formatAppStageGlyph(value);
		const name = field.slice("stage_".length).replace("_", " ");
		cell.title = `${name}: ${formatAppStage(value)}`;
		wrap.appendChild(cell);
	}
	return wrap;
}

/**
 * @param {Application} app
 * @param {keyof Application} field
 * @returns {string}
 */
function appDetailValue(app, field) {
	const value = app[field];
	if (APPS_SCORE_FIELDS.has(field)) {
		return formatAppScore(/** @type {number | null} */ (value));
	}
	if (APPS_STAGE_COLUMNS.includes(field)) {
		return formatAppStage(/** @type {string | null} */ (value));
	}
	return formatAppFieldValue(value);
}

/**
 * Grid cells are flex containers (vertical centering), and an anonymous text
 * item cannot ellipsize from the cell, so elastic-column text rides in this
 * clipping span instead. Flex items are blockified, so the span's own
 * overflow/text-overflow take effect.
 * @param {string} text
 * @returns {HTMLSpanElement}
 */
function buildCellClipSpan(text) {
	const span = document.createElement("span");
	span.className = "apps-cell-clip";
	span.innerText = text;
	return span;
}

/**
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
	const grid = document.createElement("div");
	grid.className = "apps-grid";
	const headRow = document.createElement("div");
	headRow.className = "apps-grid-row apps-grid-head";
	const caretHead = document.createElement("div");
	caretHead.className = "apps-caret";
	headRow.appendChild(caretHead);
	for (const label of APPS_LIST_COLUMNS) {
		const headCell = document.createElement("div");
		headCell.innerText = label;
		headRow.appendChild(headCell);
	}
	const actionsHead = document.createElement("div");
	actionsHead.className = "apps-actions";
	actionsHead.innerText = "Actions";
	headRow.appendChild(actionsHead);
	grid.appendChild(headRow);
	for (const item of slot.items) {
		const row = document.createElement("div");
		row.className = "apps-grid-row";
		const isExpanded = slot.expandedId === item.id;
		const caret = document.createElement("div");
		caret.className = "apps-caret";
		caret.innerText = isExpanded ? "▾" : "▸";
		caret.setAttribute("aria-label", isExpanded ? "Collapse" : "Expand");
		caret.onclick = (e) => {
			e.stopPropagation();
			slot.expandedId = isExpanded ? null : item.id;
			renderApplicationsView();
		};
		const company = document.createElement("div");
		company.className = "apps-cell-company";
		company.appendChild(buildCellClipSpan(item.company_name));
		const title = document.createElement("div");
		title.className = "apps-cell-title";
		title.appendChild(buildCellClipSpan(item.job_title));
		const stateCell = document.createElement("div");
		stateCell.className = "apps-cell-state";
		stateCell.appendChild(buildAppStateBadge(item.action_state));
		const outcomeCell = document.createElement("div");
		outcomeCell.className = "apps-cell-outcome";
		outcomeCell.appendChild(buildAppOutcomeBadge(item.outcome));
		const stagesCell = document.createElement("div");
		stagesCell.className = "apps-cell-stages";
		stagesCell.appendChild(buildAppStageStrip(item));
		const verdictCell = document.createElement("div");
		verdictCell.className = "apps-cell-score";
		verdictCell.innerText = formatAppScore(item.verdict_score);
		const when = document.createElement("div");
		when.className = "apps-cell-created";
		when.innerText = formatAppDate(item.created_at);
		const actionsCell = document.createElement("div");
		actionsCell.className = "apps-actions";
		const chatBtn = document.createElement("button");
		chatBtn.className = "btn-sm";
		chatBtn.innerText = "Chat";
		chatBtn.title =
			"Chat: reopen this job's most recent conversation, or start a fresh one and ask the model (the job links in when the conversation touches it)";
		chatBtn.onclick = (e) => {
			e.stopPropagation();
			chatForApplication(item.id);
		};
		actionsCell.append(chatBtn);
		row.append(
			caret,
			company,
			title,
			verdictCell,
			stateCell,
			stagesCell,
			outcomeCell,
			when,
			actionsCell,
		);
		row.onclick = () => selectApplication(item.id);
		grid.appendChild(row);
		if (isExpanded) {
			const expandRow = document.createElement("div");
			expandRow.className = "apps-expand-row";
			const expandCell = document.createElement("div");
			expandCell.className = "apps-expand-detail";
			expandCell.appendChild(buildAppDetailReadonly(item));
			const expandActions = document.createElement("div");
			expandActions.className = "apps-expand-actions";
			const expandDetailsBtn = document.createElement("button");
			expandDetailsBtn.type = "button";
			expandDetailsBtn.className = "apps-action-btn";
			expandDetailsBtn.innerText = "Details";
			expandDetailsBtn.onclick = (e) => {
				e.stopPropagation();
				selectApplication(item.id);
			};
			const expandEditBtn = document.createElement("button");
			expandEditBtn.type = "button";
			expandEditBtn.className = "apps-action-btn";
			expandEditBtn.innerText = "Edit";
			expandEditBtn.onclick = (e) => {
				e.stopPropagation();
				openApplicationEdit(item.id);
			};
			const expandDeleteBtn = document.createElement("button");
			expandDeleteBtn.type = "button";
			expandDeleteBtn.className = "apps-action-btn danger-btn";
			expandDeleteBtn.innerText = "Delete";
			expandDeleteBtn.onclick = (e) => {
				e.stopPropagation();
				deleteApplicationById(item.id, item.company_name);
			};
			expandActions.append(expandDetailsBtn, expandEditBtn, expandDeleteBtn);
			expandCell.appendChild(expandActions);
			expandRow.appendChild(expandCell);
			grid.appendChild(expandRow);
		}
	}
	listEl.appendChild(grid);
}

/**
 * @param {Application} app
 * @returns {DocumentFragment}
 */
function buildAppDetailReadonly(app) {
	const frag = document.createDocumentFragment();
	for (const group of APPS_DETAIL_GROUPS) {
		const title = document.createElement("p");
		title.className = "apps-detail-group-title";
		title.innerText = group.title;
		frag.appendChild(title);
		const dl = document.createElement("dl");
		dl.className = "apps-detail-dl";
		for (const [label, field] of group.fields) {
			const dt = document.createElement("dt");
			dt.innerText = label;
			const dd = document.createElement("dd");
			if (field === "job_posting_url") {
				// Real anchor node (never raw HTML).
				const url = app.job_posting_url;
				if (typeof url === "string" && url !== "") {
					const a = document.createElement("a");
					a.href = url;
					a.target = "_blank";
					a.rel = "noopener";
					a.innerText = url;
					dd.appendChild(a);
				} else {
					dd.innerText = formatAppFieldValue(url);
				}
			} else {
				dd.innerText = appDetailValue(app, field);
			}
			dl.append(dt, dd);
		}
		frag.appendChild(dl);
	}
	return frag;
}

/**
 * @param {string} id
 */
async function loadAppDetail(id) {
	const slot = JD.state.applications;
	try {
		const response = await jdFetch(api(`/applications/${id}`));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.detailStatus = "error";
			slot.detail = null;
			slot.detailError = `GET /applications/${id} failed (HTTP ${response.status}): ${errMsg}`;
			return;
		}
		const data = /** @type {Application} */ (await response.json());
		if (typeof data.company_name !== "string") {
			slot.detailStatus = "error";
			slot.detail = null;
			slot.detailError = `application ${id} returned an unexpected shape: ${JSON.stringify(data).slice(0, 500)}`;
			return;
		}
		slot.detailStatus = "done";
		slot.detail = data;
		slot.detailError = "";
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailStatus = "error";
		slot.detail = null;
		slot.detailError = `GET /applications/${id} failed: ${msg}`;
	}
}

/**
 * @param {string} id
 */
async function loadLinkedConversations(id) {
	const slot = JD.state.applications;
	try {
		const response = await jdFetch(api(`/applications/${id}/conversations`));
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
 * Raw cache-miss diagnostic shared by the two optimistic-seed sites (selectApplication,
 * openApplicationEdit): both seed from the list cache, then fetch fresh server state,
 * because the edit form's save baseline (observed_revision, dirty-check) must be server
 * state, not cache state.
 *
 * @param {string} id
 * @returns {string}
 */
function cacheMissError(id) {
	const slot = JD.state.applications;
	return `application ${id} is not in the GET /applications list cache (${slot.items.length} item(s): ${slot.items
		.map((item) => item.id)
		.join(", ")
		.slice(0, 500)}); verifying against GET /applications/${id}`;
}

/**
 * @param {string} id
 */
async function selectApplication(id) {
	const slot = JD.state.applications;
	if (slot.detailStatus === "pending") return;

	slot.selectedId = id;
	slot.detailStatus = "pending";
	slot.detailError = "";
	const cached = slot.items.find((item) => item.id === id);
	if (cached === undefined) {
		slot.detail = null;
		slot.detailStatus = "error";
		slot.detailError = cacheMissError(id);
	} else {
		slot.detail = cached;
	}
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
 * @param {string} id
 */
async function openApplicationEdit(id) {
	const slot = JD.state.applications;
	if (slot.detailStatus === "pending") return;

	slot.selectedId = id;
	slot.detailStatus = "pending";
	slot.detailError = "";
	slot.editError = "";
	slot.editEntry = "expanded-row";
	slot.linkedConvsStatus = "pending";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	slot.notice = "";
	const cached = slot.items.find((item) => item.id === id);
	if (cached === undefined) {
		slot.detail = null;
		slot.detailStatus = "error";
		slot.detailError = cacheMissError(id);
	} else {
		slot.detail = cached;
	}
	slot.editing = false;
	enterEditMode();
	renderApplicationsView();

	await loadAppDetail(id);
	await loadLinkedConversations(id);
	enterEditMode();
	renderApplicationsView();
}

function backToList() {
	const slot = JD.state.applications;
	if (
		slot.editing &&
		isAppsEditFormDirty() &&
		!confirm("Unsaved changes will be lost. Discard them?")
	) {
		return;
	}
	slot.selectedId = null;
	slot.detailStatus = "idle";
	slot.detail = null;
	slot.detailError = "";
	slot.editing = false;
	slot.editError = "";
	slot.linkedConvsStatus = "idle";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	slot.notice = "";
	renderApplicationsView();
}

function openCreateForm() {
	const slot = JD.state.applications;
	if (slot.selectedId !== null) return;
	slot.createFormOpen = true;
	slot.createError = "";
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (form) form.reset();
	renderApplicationsView();
	const companyInput = form?.elements.namedItem("company_name");
	if (companyInput instanceof HTMLInputElement) companyInput.focus();
}

function isAppsCreateFormDirty() {
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (!form) return false;
	for (const f of [
		...APPS_CREATE_REQUIRED_TEXT,
		...APPS_CREATE_OPTIONAL_TEXT,
		...APPS_CREATE_SCORE_FIELDS,
		...APPS_CREATE_COUNT_FIELDS,
	]) {
		if (readAppFieldText(form, f).trim() !== "") return true;
	}
	for (const f of [
		...APPS_CREATE_LIFECYCLE_SELECTS,
		...APPS_CREATE_REQUIRED_SELECTS,
		...APPS_CREATE_OPTIONAL_SELECTS,
	]) {
		if (readAppFieldSelect(form, f) !== "") return true;
	}
	return false;
}

/**
 * @returns {boolean}
 */
function closeCreateForm() {
	const slot = JD.state.applications;
	if (
		isAppsCreateFormDirty() &&
		!confirm("Unsaved information will be lost. Discard the form?")
	) {
		return false;
	}
	slot.createFormOpen = false;
	slot.createError = "";
	slot.notice = "";
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (form) form.reset();
	renderApplicationsView();
	return true;
}

/**
 * @param {SubmitEvent} e
 */
async function handleAppsCreate(e) {
	e.preventDefault();
	const slot = JD.state.applications;

	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (!form) return;

	const body = /** @type {Record<string, unknown>} */ ({});
	for (const f of APPS_CREATE_REQUIRED_TEXT) {
		const value = readAppFieldText(form, f).trim();
		if (value === "") {
			slot.createError = `${f} is required.`;
			renderApplicationsView();
			return;
		}
		body[f] = value;
	}
	const actionState = readAppFieldSelect(form, "action_state");
	if (actionState === "") {
		slot.createError = "action_state is required.";
		renderApplicationsView();
		return;
	}
	body.action_state = actionState;
	const outcome = readAppFieldSelect(form, "outcome");
	const lifecycleError = appLifecycleValidationError(actionState, outcome);
	if (lifecycleError !== "") {
		slot.createError = lifecycleError;
		renderApplicationsView();
		return;
	}
	if (outcome !== "") body.outcome = outcome;
	if (
		actionState === "their_turn" &&
		readAppFieldText(form, "next_action").trim() !== ""
	) {
		slot.createError =
			"next_action is not stored when action_state is 'their_turn' - the backend forces it to NULL at insert. Clear the field or choose a different state.";
		renderApplicationsView();
		return;
	}
	for (const f of APPS_CREATE_REQUIRED_SELECTS) {
		const value = readAppFieldSelect(form, f);
		if (value === "") {
			slot.createError = `${f} is required.`;
			renderApplicationsView();
			return;
		}
		body[f] = value;
	}
	for (const f of APPS_CREATE_OPTIONAL_SELECTS) {
		const value = readAppFieldSelect(form, f);
		if (value !== "") body[f] = value;
	}
	for (const f of APPS_CREATE_SCORE_FIELDS) {
		const raw = readAppFieldText(form, f).trim();
		const err = appScoreValidationError(raw);
		if (err !== "") {
			slot.createError = `Invalid ${f}: ${err}.`;
			renderApplicationsView();
			return;
		}
		if (raw !== "") body[f] = Number(raw);
	}
	for (const f of APPS_CREATE_COUNT_FIELDS) {
		const raw = readAppFieldText(form, f).trim();
		const err = appCountValidationError(raw);
		if (err !== "") {
			slot.createError = `Invalid ${f}: ${err}.`;
			renderApplicationsView();
			return;
		}
		if (raw !== "") body[f] = Number(raw);
	}
	for (const f of APPS_CREATE_OPTIONAL_TEXT) {
		const value = readAppFieldText(form, f).trim();
		if (value !== "") body[f] = value;
	}

	slot.createError = "";
	const submitBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("apps-create-submit-btn")
	);
	if (submitBtn) submitBtn.disabled = true;

	try {
		const response = await jdFetch(api("/applications"), {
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
			slot.createFormOpen = false;
			slot.notice = `Created application ${data.id}.`;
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

/**
 * Display-only controls (id, revision, activity_log) mirror stored state but are
 * never sent on save; keep them in sync with the detail record.
 * @param {HTMLFormElement} form
 * @param {Application} detail
 */
function refreshEditDisplayControls(form, detail) {
	/** @type {Array<keyof Application>} */
	const displayFields = ["id", "revision", "activity_log"];
	for (const f of displayFields) {
		const el = form.elements.namedItem(f);
		if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
			let value = detail[f] == null ? "" : String(detail[f]);
			// Display-only trim: strip any trailing newline(s) from the activity_log
			// shown in the edit form. Stored data untouched.
			if (f === "activity_log") value = value.replace(/[\r\n]+$/, "");
			el.value = value;
		}
	}
}

function enterEditMode() {
	const slot = JD.state.applications;
	const detail = slot.detail;
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (!detail || !form) return;

	for (const f of APPS_EDIT_TEXT_FIELDS) {
		const input = form.elements.namedItem(f);
		if (
			input instanceof HTMLInputElement ||
			input instanceof HTMLTextAreaElement
		) {
			input.value = detail[f] == null ? "" : String(detail[f]);
		}
	}
	for (const f of APPS_EDIT_SELECT_FIELDS) {
		const el = form.elements.namedItem(f);
		if (!(el instanceof HTMLSelectElement)) continue;
		// Empty select value ("(not set)" / "(not yet reached)") mirrors a NULL column;
		// the tristate wire splits untouched (key omitted) from cleared (explicit null) at save time.
		el.value = detail[f] == null ? "" : String(detail[f]);
	}
	for (const f of APPS_EDIT_NUMERIC_FIELDS) {
		const input = form.elements.namedItem(f);
		if (input instanceof HTMLInputElement) {
			input.value = detail[f] == null ? "" : String(detail[f]);
		}
	}
	refreshEditDisplayControls(form, detail);
	// activity_note is an append-only channel, not a mirrored column: it opens empty
	// and each save appends exactly one server-dated line backend-side - the form
	// must never display or rewrite the stored log.
	const noteInput = form.elements.namedItem("activity_note");
	if (noteInput instanceof HTMLInputElement) noteInput.value = "";

	slot.editing = true;
	slot.editError = "";
	slot.detailError = "";
	renderApplicationsView();
}

function openDetailEdit() {
	JD.state.applications.editEntry = "detail";
	enterEditMode();
}

function isAppsEditFormDirty() {
	const slot = JD.state.applications;
	const detail = slot.detail;
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (!detail || !form) return false;
	for (const f of APPS_EDIT_TEXT_FIELDS) {
		if (readAppFieldText(form, f) !== (detail[f] ?? "")) return true;
	}
	for (const f of APPS_EDIT_SELECT_FIELDS) {
		if (readAppFieldSelect(form, f) !== (detail[f] ?? "")) return true;
	}
	for (const f of APPS_EDIT_NUMERIC_FIELDS) {
		const input = form.elements.namedItem(f);
		const raw = input instanceof HTMLInputElement ? input.value.trim() : "";
		const shown = detail[f] == null ? "" : String(detail[f]);
		if (raw !== shown) return true;
	}
	const noteInput = form.elements.namedItem("activity_note");
	if (noteInput instanceof HTMLInputElement && noteInput.value.trim() !== "") {
		return true;
	}
	return false;
}

function exitEditMode() {
	const slot = JD.state.applications;
	if (
		isAppsEditFormDirty() &&
		!confirm("Unsaved changes will be lost. Discard them?")
	) {
		return;
	}
	if (slot.editEntry === "expanded-row") {
		slot.selectedId = null;
		slot.detailStatus = "idle";
		slot.detail = null;
		slot.detailError = "";
		slot.linkedConvsStatus = "idle";
		slot.linkedConvs = [];
		slot.linkedConvsError = "";
	}
	slot.editing = false;
	slot.editError = "";
	slot.editEntry = "detail";
	slot.notice = "";
	renderApplicationsView();
}

/**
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

	slot.notice = "";

	// Tristate wire (Option<Option<T>>): a field whose form value differs from the
	// stored one is sent; a field the user emptied sends explicit null, clearing the
	// column; untouched fields are omitted entirely.
	const body = /** @type {Record<string, unknown>} */ ({});
	let changed = 0;
	for (const f of APPS_EDIT_TEXT_FIELDS) {
		const value = readAppFieldText(form, f);
		const stored = original[f] == null ? "" : String(original[f]);
		if (value === stored) continue;
		body[f] = value === "" ? null : value;
		changed += 1;
	}
	for (const f of APPS_EDIT_SELECT_FIELDS) {
		const value = readAppFieldSelect(form, f);
		const stored = original[f] == null ? "" : String(original[f]);
		if (value === stored) continue;
		body[f] = value === "" ? null : value;
		changed += 1;
	}
	for (const f of APPS_EDIT_NUMERIC_FIELDS) {
		const input = form.elements.namedItem(f);
		const raw = input instanceof HTMLInputElement ? input.value.trim() : "";
		const shown = original[f] == null ? "" : String(original[f]);
		if (raw === shown) continue;
		if (raw === "") {
			body[f] = null;
			changed += 1;
			continue;
		}
		const err = APPS_SCORE_FIELDS.has(f)
			? appScoreValidationError(raw)
			: appCountValidationError(raw);
		if (err !== "") {
			slot.editError = `Invalid ${f}: ${err}.`;
			renderApplicationsView();
			return;
		}
		body[f] = Number(raw);
		changed += 1;
	}

	const note = readAppFieldText(form, "activity_note").trim();
	if (note !== "") {
		body.activity_note = note;
		changed += 1;
	}

	if (changed === 0) {
		slot.editError = "No fields changed.";
		renderApplicationsView();
		return;
	}

	// Lifecycle cross-column CHECK, validated client-side so a violation surfaces as a
	// friendly editError instead of a raw backend error. Effective values blend the
	// submitted body with the untouched stored ones.
	const effectiveActionState =
		body.action_state == null
			? original.action_state
			: String(body.action_state);
	const effectiveOutcome = body.outcome == null ? "" : String(body.outcome);
	const lifecycleErr = appLifecycleValidationError(
		effectiveActionState,
		effectiveOutcome,
	);
	if (lifecycleErr !== "") {
		slot.editError = lifecycleErr;
		renderApplicationsView();
		return;
	}

	// Write guard: present the revision observed when the form opened. A stale save
	// (the row changed meanwhile, e.g. via a chat tool path) is rejected with a 400
	// naming both revisions; the user cancels and reopens to resync. No auto-reload:
	// silently rebasing the baseline would let stale form values revert concurrent updates.
	body.observed_revision = original.revision;

	slot.editError = "";
	const saveBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("apps-save-btn")
	);
	if (saveBtn) saveBtn.disabled = true;
	slot.detailStatus = "pending";
	slot.detailError = "";

	try {
		const response = await jdFetch(api(`/applications/${id}`), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.detailStatus = "done";
			slot.editError = `PUT /applications/${id} failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDApplicationUpdateResponse} */ (
				await response.json()
			);
			slot.notice = `Updated ${data.fields_updated} field(s).`;
			const noteInput = form.elements.namedItem("activity_note");
			if (noteInput instanceof HTMLInputElement) noteInput.value = "";
			await loadAppDetail(id);
			await fetchApplications();
			// Server state advanced (revision bumped, note line appended); mirror it
			// into the display-only controls while the form stays open.
			if (slot.detail) refreshEditDisplayControls(form, slot.detail);
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailStatus = "done";
		slot.editError = `PUT /applications/${id} failed: ${msg}`;
	} finally {
		if (saveBtn) saveBtn.disabled = false;
	}
	renderApplicationsView();
}

async function handleAppsDelete() {
	const slot = JD.state.applications;
	const id = slot.selectedId;
	if (!id || slot.detailStatus === "pending") return;
	const label = slot.detail ? slot.detail.company_name : id;
	await deleteApplicationById(id, label);
}

/**
 * @param {string} id
 * @param {string} label
 */
async function deleteApplicationById(id, label) {
	const slot = JD.state.applications;

	let linked = /** @type {Array<JDJobConversationItem>} */ ([]);
	try {
		const convResponse = await jdFetch(
			api(`/applications/${id}/conversations`),
		);
		if (!convResponse.ok)
			throw new Error(await extractErrorMessage(convResponse));
		linked = /** @type {Array<JDJobConversationItem>} */ (
			await convResponse.json()
		);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailError = `Cannot verify the count (GET /applications/${id}/conversations failed: ${msg}) — delete aborted.`;
		renderApplicationsView();
		return;
	}
	const count = linked.length;
	const names =
		count > 0
			? linked
					.map(
						(c) =>
							`  - ${c.title && c.title.trim() !== "" ? c.title : "Untitled"} (${c.id.slice(0, 8)})`,
					)
					.join("\n")
			: "";
	const ok = confirm(
		`Delete application "${label}"?\n\nThis will remove:\n  - ${count} link(s) to conversation(s) (the conversations themselves survive).${names ? `\n\nLinked conversations (unlinked, not deleted):\n${names}` : ""}`,
	);
	if (!ok) return;

	let deleteNotice = "";
	try {
		const response = await jdFetch(api(`/applications/${id}`), {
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
		deleteNotice = `Deleted application ${id}; the backend removed ${data.links_removed} link(s) (authoritative link count).`;
		if (data.links_removed !== count) {
			deleteNotice = `COUNT MISMATCH: the backend removed ${data.links_removed} link(s), but the pre-delete client-side count was ${count}. ${deleteNotice}`;
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.detailError = `DELETE /applications/${id} failed: ${msg}`;
		renderApplicationsView();
		return;
	}

	if (JD.state.currentConversationApplicationIds.includes(id)) {
		JD.state.currentConversationApplicationIds =
			JD.state.currentConversationApplicationIds.filter((aid) => aid !== id);
		await window.updateConversationJobDisplay(
			JD.state.currentConversationApplicationIds,
		);
	}
	if (slot.expandedId === id) slot.expandedId = null;
	backToList();
	slot.notice = deleteNotice;
	renderApplicationsView();
	window.fetchConversations();
	await fetchApplications();
}

async function handleAppsDeleteAll() {
	const slot = JD.state.applications;
	const count = slot.items.length;
	if (slot.listStatus === "pending" || count === 0) return;

	const ok = confirm(
		`Delete all ${count} application(s)?\n\nThis will remove:\n  - all ${count} application(s)\n  - every conversation link to them (the conversations themselves survive)\n\nThis cannot be undone.`,
	);
	if (!ok) return;

	let deleteNotice;
	try {
		const response = await jdFetch(api("/applications"), {
			method: "DELETE",
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.listStatus = "error";
			slot.listError = `DELETE /applications failed (HTTP ${response.status}): ${errMsg}`;
			renderApplicationsView();
			return;
		}
		const data = /** @type {JDApplicationDeleteAllResponse} */ (
			await response.json()
		);
		deleteNotice = `Deleted ${data.applications_deleted} application(s); the backend removed ${data.links_removed} link(s).`;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.listStatus = "error";
		slot.listError = `DELETE /applications failed: ${msg}`;
		renderApplicationsView();
		return;
	}

	if (JD.state.currentConversationApplicationIds.length > 0) {
		JD.state.currentConversationApplicationIds = [];
		await window.updateConversationJobDisplay(
			JD.state.currentConversationApplicationIds,
		);
	}
	slot.expandedId = null;
	slot.notice = deleteNotice;
	renderApplicationsView();
	window.fetchConversations();
	await fetchApplications();
}

/**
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
	const rows = [...slot.linkedConvs].sort((a, b) =>
		a.created_at < b.created_at ? 1 : a.created_at > b.created_at ? -1 : 0,
	);
	for (const conv of rows.slice(0, JOB_LINK_DISPLAY_CAP)) {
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

function renderApplicationsView() {
	const slot = JD.state.applications;
	const inDetail = slot.selectedId !== null;

	const createForm = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-create-form")
	);
	const listPane = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-list-pane")
	);
	const detailPane = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-pane")
	);
	if (createForm) createForm.hidden = !slot.createFormOpen;
	if (listPane) listPane.hidden = slot.createFormOpen || inDetail;
	if (detailPane) detailPane.hidden = !inDetail || slot.createFormOpen;

	/** @param {string} id */
	const renderNotice = (id) => {
		const el = /** @type {HTMLElement | null} */ (document.getElementById(id));
		if (!el) return;
		el.hidden = slot.notice === "";
		if (slot.notice !== "") el.innerText = slot.notice;
	};
	renderNotice("apps-notice-list");
	renderNotice("apps-notice-edit");

	const newBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-new-btn")
	);
	if (newBtn) newBtn.hidden = slot.createFormOpen || inDetail;
	const importBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-import-btn")
	);
	if (importBtn) importBtn.hidden = inDetail;
	const backBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-back-btn")
	);
	if (backBtn) backBtn.hidden = !inDetail;
	const editBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-edit-btn")
	);
	if (editBtn)
		editBtn.hidden = !inDetail || slot.editing || slot.detail === null;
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
	const deleteAllBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("apps-delete-all-btn")
	);
	if (deleteAllBtn) {
		deleteAllBtn.hidden = slot.createFormOpen || inDetail;
		deleteAllBtn.disabled =
			slot.listStatus === "pending" || slot.items.length === 0;
	}
	const detailActionsRow = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-actions")
	);
	if (detailActionsRow) detailActionsRow.hidden = !inDetail || slot.editing;

	const createErr = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-create-error")
	);
	if (createErr) {
		createErr.hidden = slot.createError === "";
		if (slot.createError !== "") createErr.innerText = slot.createError;
	}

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
	if (listEl && !slot.createFormOpen && !inDetail) renderAppsList(listEl);

	const detailPending = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-pending")
	);
	if (detailPending)
		detailPending.hidden =
			slot.detailStatus !== "pending" || slot.detail !== null;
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
		const showReadonly = slot.detail !== null && !slot.editing;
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
if (appsEditBtn) appsEditBtn.onclick = openDetailEdit;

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

const appsDeleteAllBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-delete-all-btn")
);
if (appsDeleteAllBtn) appsDeleteAllBtn.onclick = handleAppsDeleteAll;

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

/**
 * Start a new IMPORT conversation. pendingConversationKind must be set AFTER
 * createNewConversation, whose reset would otherwise wipe it (silent downgrade
 * to 'chat'). Re-renders the toggles immediately so the kind's forced bags
 * show checked + disabled.
 */
function startImportConversation() {
	window.createNewConversation();
	JD.state.pendingConversationKind = "import";
	updateToolToggles();
}

const appsImportBtn = /** @type {HTMLElement | null} */ (
	document.getElementById("apps-import-btn")
);
if (appsImportBtn) appsImportBtn.onclick = startImportConversation;

// confirm() is synchronous and blocks rendering: a discard prompt fired in the same task as a
// view switch pops over the old view. One macrotask is enough - the browser paints between tasks.
function yieldToPaint() {
	return new Promise((resolve) => setTimeout(resolve, 0));
}

/**
 * @param {string} id
 */
async function openApplication(id) {
	const slot = JD.state.applications;
	window.switchView("applications");
	const promptPending =
		(slot.createFormOpen && isAppsCreateFormDirty()) ||
		(slot.editing && isAppsEditFormDirty());
	if (promptPending) await yieldToPaint();
	if (slot.createFormOpen && !closeCreateForm()) return;
	if (
		slot.editing &&
		isAppsEditFormDirty() &&
		!confirm("Unsaved changes will be lost. Discard them?")
	) {
		return;
	}
	await selectApplication(id);
}

window.renderApplicationsView = renderApplicationsView;
window.fetchApplications = fetchApplications;
window.openApplication = openApplication;
