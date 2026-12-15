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
 * @param {string} state
 * @returns {string}
 */
function appStateBadgeClass(state) {
	if (state === "reopened") return " apps-state-reopened";
	if (state === "ball_in_our_court" || state === "awaiting_reply") {
		return " apps-state-active";
	}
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
	const caretHead = document.createElement("th");
	caretHead.className = "apps-caret";
	headRow.appendChild(caretHead);
	for (const label of APPS_LIST_COLUMNS) {
		const th = document.createElement("th");
		th.innerText = label;
		headRow.appendChild(th);
	}
	const actionsHead = document.createElement("th");
	actionsHead.className = "apps-actions";
	actionsHead.innerText = "Actions";
	headRow.appendChild(actionsHead);
	thead.appendChild(headRow);
	const tbody = document.createElement("tbody");
	for (const item of slot.items) {
		const row = document.createElement("tr");
		const isExpanded = slot.expandedId === item.id;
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
		company.innerText = item.company_name;
		const title = document.createElement("td");
		title.innerText = item.job_title;
		const stateCell = document.createElement("td");
		stateCell.appendChild(buildAppStateBadge(item.action_state));
		const stagesCell = document.createElement("td");
		stagesCell.appendChild(buildAppStageStrip(item));
		const verdictCell = document.createElement("td");
		verdictCell.className = "apps-cell-score";
		verdictCell.innerText = formatAppScore(item.verdict_score);
		const when = document.createElement("td");
		when.className = "apps-cell-created";
		when.innerText = formatAppDateTime(item.created_at);
		const actionsCell = document.createElement("td");
		actionsCell.className = "apps-actions";
		const chatBtn = document.createElement("button");
		chatBtn.className = "apps-action-btn";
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
			stateCell,
			stagesCell,
			verdictCell,
			when,
			actionsCell,
		);
		row.onclick = () => selectApplication(item.id);
		tbody.appendChild(row);
		if (isExpanded) {
			const expandRow = document.createElement("tr");
			expandRow.className = "apps-expand-row";
			const expandCell = document.createElement("td");
			expandCell.className = "apps-expand-detail";
			expandCell.colSpan = APPS_LIST_COLUMNS.length + 2;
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
			expandActions.append(expandDetailsBtn, expandEditBtn);
			expandCell.appendChild(expandActions);
			expandRow.appendChild(expandCell);
			tbody.appendChild(expandRow);
		}
	}
	table.append(thead, tbody);
	listEl.appendChild(table);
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
			dd.innerText = appDetailValue(app, field);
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
 * @param {string} id
 */
async function selectApplication(id) {
	const slot = JD.state.applications;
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
 * @param {string} id
 */
async function openApplicationEdit(id) {
	const slot = JD.state.applications;
	if (slot.detailStatus === "pending") return;

	slot.selectedId = id;
	slot.detailStatus = "pending";
	slot.detail = null;
	slot.detailError = "";
	slot.editing = false;
	slot.editError = "";
	slot.editEntry = "expanded-row";
	slot.linkedConvsStatus = "pending";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	slot.notice = "";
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

function closeCreateForm() {
	const slot = JD.state.applications;
	if (
		isAppsCreateFormDirty() &&
		!confirm("Unsaved information will be lost. Discard the form?")
	) {
		return;
	}
	slot.createFormOpen = false;
	slot.createError = "";
	slot.notice = "";
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (form) form.reset();
	renderApplicationsView();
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
	// Backend forces next_action to NULL at insert when action_state is 'awaiting_reply'; refuse
	// loudly instead of letting the input vanish silently.
	if (
		actionState === "awaiting_reply" &&
		readAppFieldText(form, "next_action").trim() !== ""
	) {
		slot.createError =
			"next_action is not stored when action_state is 'awaiting_reply' - the backend forces it to NULL at insert. Clear the field or choose a different state.";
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
		if (raw === "") {
			slot.createError = `${f} is required.`;
			renderApplicationsView();
			return;
		}
		const err = appScoreValidationError(raw);
		if (err !== "") {
			slot.createError = `Invalid ${f}: ${err}.`;
			renderApplicationsView();
			return;
		}
		body[f] = Number(raw);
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

function enterEditMode() {
	const slot = JD.state.applications;
	const detail = slot.detail;
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (!detail || !form || slot.detailStatus !== "done") return;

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
		const stored = detail[f] == null ? "" : String(detail[f]);
		el.value = stored;
		// PUT treats null Option<String> as 'leave untouched', so '(not set)' cannot clear an existing value.
		const placeholder = el.querySelector('option[value=""]');
		if (placeholder instanceof HTMLOptionElement) {
			placeholder.disabled = stored !== "";
		}
	}
	for (const f of APPS_EDIT_TRISTATE_FIELDS) {
		const input = form.elements.namedItem(f);
		if (input instanceof HTMLInputElement) {
			input.value = detail[f] == null ? "" : String(detail[f]);
		}
	}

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
	for (const f of APPS_EDIT_TRISTATE_FIELDS) {
		const input = form.elements.namedItem(f);
		const raw = input instanceof HTMLInputElement ? input.value.trim() : "";
		const shown = detail[f] == null ? "" : String(detail[f]);
		if (raw !== shown) return true;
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

	const body = /** @type {Record<string, unknown>} */ ({});
	for (const f of APPS_EDIT_TEXT_FIELDS) {
		const value = readAppFieldText(form, f);
		if (value !== (original[f] ?? "")) body[f] = value;
	}
	for (const f of APPS_EDIT_SELECT_FIELDS) {
		const value = readAppFieldSelect(form, f);
		if (value !== (original[f] ?? "")) body[f] = value;
	}
	for (const f of APPS_EDIT_TRISTATE_FIELDS) {
		const input = form.elements.namedItem(f);
		const raw = input instanceof HTMLInputElement ? input.value.trim() : "";
		const shown = original[f] == null ? "" : String(original[f]);
		if (raw === shown) continue;
		if (raw === "") {
			// Numeric fields are Option<Option<T>> on the wire: empty input sends explicit null (clear); absent means untouched.
			body[f] = null;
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
	}

	if (Object.keys(body).length === 0) {
		slot.editError = "No fields changed.";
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
		const response = await jdFetch(api(`/applications/${id}`), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.detailStatus = "done";
			slot.detailError = `PUT /applications/${id} failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDApplicationUpdateResponse} */ (
				await response.json()
			);
			slot.notice = `Updated ${data.fields_updated} field(s).`;
			await loadAppDetail(id);
			await fetchApplications();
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

/**
 * Deletes the application row; linked conversations survive (only their link rows go).
 */
async function handleAppsDelete() {
	const slot = JD.state.applications;
	const id = slot.selectedId;
	if (!id || slot.detailStatus === "pending") return;
	const label = slot.detail ? slot.detail.company_name : id;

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
	backToList();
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

	/**
	 * @param {string} id the element id of the notice copy to render
	 */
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
 * @param {string} id
 */
async function openApplication(id) {
	window.switchView("applications");
	await selectApplication(id);
}

window.renderApplicationsView = renderApplicationsView;
window.fetchApplications = fetchApplications;
window.openApplication = openApplication;
