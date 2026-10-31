/// <reference path="./global.d.ts" />
/**
 * Applications view (0035): the jobs — list (GET /applications), create
 * (POST /applications), detail with inline edit (GET/PUT /applications/:id)
 * and delete (DELETE /applications/:id, with a cascade warning that names the
 * linked-conversation count). The field groups + display formatters live in
 * applications_fields.js, and the job link (the conversation header's
 * interactive member list + unlink) lives in applications_joblink.js (both
 * loaded before this file).
 *
 * Window globals (file:// constraint — no ES modules). Mirrors the insights.js
 * pattern: per-view state slot in JD.state, idempotent render from the slot,
 * pending/error/result driven entirely from the slot, raw error detail
 * surfaced verbatim (no obfuscation, no silent fallbacks).
 */

// --- List (GET /applications) ---

/**
 * Fetch GET /applications into the state slot. The slot's `items` doubles as
 * the shared job cache for the conversation header's member chips.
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
	// Trailing Actions column (the per-row Chat button; the redundant Open
	// button was removed in 0121 item 8 — the row click opens the detail).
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
		// Trailing actions cell (0042 Inc 4): Chat (chatForApplication).
		// stopPropagation so clicking the button does NOT also fire the row's
		// selectApplication handler (0121 item 8 removed the redundant Open
		// button — the row click already opens the detail).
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
			// 0121 item 9 / R5: two small actions at the end of the expanded row.
			// "Details" opens the detail view (the same effect as clicking the
			// row — selectApplication); "Edit" goes STRAIGHT to the edit form,
			// skipping the read-only detail (openApplicationEdit). Both are
			// small (0121 R4: .apps-action-btn). stopPropagation keeps the
			// button click out of the row's selectApplication / caret handlers.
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
 * Open the edit form for one job STRAIGHT from the list's expanded row —
 * skipping the read-only detail view (0121 R5). Loads the detail AND linked
 * conversations (mirrors selectApplication) so exiting edit mode back to the
 * read-only detail is correct. Stays in the read-only/pending state during the
 * load (spinner only — no empty form, no detail flash) and flips to edit mode
 * only AFTER the loads settle, via enterEditMode(), which prefills the form
 * from the authoritative GET row. If the detail load errors, enterEditMode
 * bails (editing stays false) and the final render shows the detail error pane.
 * @param {string} id
 */
async function openApplicationEdit(id) {
	const slot = JD.state.applications;
	// Never overlap: ignore a second open while a detail load is in flight.
	if (slot.detailStatus === "pending") return;

	slot.selectedId = id;
	slot.detailStatus = "pending";
	slot.detail = null;
	slot.detailError = "";
	// Stay read-only during the load (spinner only — no empty form, no detail
	// flash): enterEditMode flips to edit mode once the loads settle.
	slot.editing = false;
	slot.editError = "";
	// 0121 R12: entered edit straight from the list's expanded row (skipping the
	// detail view) — so Cancel returns to the list (row still expanded), not the
	// detail view.
	slot.editEntry = "expanded-row";
	slot.linkedConvsStatus = "pending";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	slot.notice = "";
	renderApplicationsView();

	await loadAppDetail(id);
	await loadLinkedConversations(id);
	// Prefill the form now that the authoritative row is loaded (enterEditMode
	// reads slot.detail, bails if the load did not settle to "done", and — on
	// success — sets slot.editing=true and renders).
	enterEditMode();
	// enterEditMode renders on success; render again so the detail error pane
	// shows when the load failed and enterEditMode bailed.
	renderApplicationsView();
}

/**
 * Leave the detail pane and return to the list (clears the held detail,
 * edit mode, and linked-conversation list). 0121 D6: when leaving mid-edit,
 * confirms first if the form deviates from the loaded values (an unedited
 * form just leaves); 0121 D8: clears the notice.
 */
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

/**
 * True when the create form has any content entered (0121 D6 unsaved-changes
 * gate for Cancel). The form is reset on open, so it is compared against empty:
 * any non-empty text/number field or any checked status flag counts as dirty.
 */
function isAppsCreateFormDirty() {
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-create-form")
	);
	if (!form) return false;
	for (const f of [...APPS_TEXT_FIELDS, ...APPS_NUMBER_FIELDS]) {
		if (readAppFieldText(form, f).trim() !== "") return true;
	}
	for (const f of APPS_BOOL_FIELDS) {
		const el = form.elements.namedItem(f);
		if (el instanceof HTMLInputElement && el.checked) return true;
	}
	return false;
}

/**
 * Close the create form pane (discards the draft). 0121 D6: confirms first when
 * the form has content (an empty form just closes); 0121 D8: clears the notice.
 */
function closeCreateForm() {
	const slot = JD.state.applications;
	if (
		isAppsCreateFormDirty() &&
		!confirm("Unsaved information will be lost. Discard the form?")
	) {
		return;
	}
	slot.creating = false;
	slot.createError = "";
	slot.notice = "";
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

/**
 * Enter edit mode from the DETAIL view's Edit button (0121 R12). Records the
 * entry context as "detail" so Cancel (exitEditMode) returns to the detail view
 * (the user was looking at the detail and clicked Edit). The expanded-row Edit
 * button uses openApplicationEdit, which records "expanded-row" instead.
 */
function openDetailEdit() {
	JD.state.applications.editEntry = "detail";
	enterEditMode();
}

/**
 * True when the edit form deviates from the loaded (saved) values (0121 D6
 * unsaved-changes gate for Cancel / Back-to-list). Compares each form field
 * against `slot.detail` (the authoritative GET row): text/number by the
 * displayed string, booleans by checkbox state. A field equal to the loaded
 * value does not count as dirty (mirrors the save handler's diff logic).
 */
function isAppsEditFormDirty() {
	const slot = JD.state.applications;
	const detail = slot.detail;
	const form = /** @type {HTMLFormElement | null} */ (
		document.getElementById("apps-detail-edit-form")
	);
	if (!detail || !form) return false;
	for (const f of APPS_TEXT_FIELDS) {
		if (readAppFieldText(form, f) !== (detail[f] ?? "")) return true;
	}
	for (const f of APPS_NUMBER_FIELDS) {
		const input = form.elements.namedItem(f);
		const value =
			input instanceof HTMLInputElement
				? input.value.trim()
				: detail[f] == null
					? ""
					: String(detail[f]);
		const shown = detail[f] == null ? "" : String(detail[f]);
		if (value !== shown) return true;
	}
	for (const f of APPS_BOOL_FIELDS) {
		const input = form.elements.namedItem(f);
		const checked = input instanceof HTMLInputElement && input.checked;
		if (checked !== (detail[f] === true)) return true;
	}
	return false;
}

/**
 * Leave inline-edit mode (discards the draft; the row is untouched). 0121 D6:
 * confirms first when the form deviates from the loaded values (an unedited
 * form just leaves); 0121 D8: clears the notice. 0121 R12: returns to WHERE THE
 * USER CAME FROM — the detail view (entered via the detail's Edit button), or,
 * for the expanded-row Edit button, straight back to the list with the row
 * still expanded (slot.expandedId is untouched, so the row re-expands on render;
 * the list renders from the slot.items cache, not slot.detail, so clearing the
 * detail state we loaded to render the form is clean).
 */
function exitEditMode() {
	const slot = JD.state.applications;
	if (
		isAppsEditFormDirty() &&
		!confirm("Unsaved changes will be lost. Discard them?")
	) {
		return;
	}
	if (slot.editEntry === "expanded-row") {
		// Entered from the list's expanded row — return to the list (the row
		// stays expanded via slot.expandedId). Clear the detail state loaded to
		// render the form (mirrors backToList's clearing).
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
	slot.editEntry = "detail"; // reset for the next edit entry
	slot.notice = "";
	renderApplicationsView();
}

/**
 * Save the edit form (PUT /applications/:id). Sends ONLY the fields the user
 * actually changed — a field equal to the prefilled value is omitted (absent
 * = unchanged, per the backend partial-update contract). Text: empty sets the
 * column to the empty string. Numeric: empty clears the column — sent as an
 * explicit `null` (0121 D9 tri-state: absent = unchanged, null = clear, value
 * = set). Booleans: the checkbox state is sent when it differs from the stored
 * flag.
 * On success the detail AND the shared list cache are re-fetched
 * (authoritative; 0086 I1b — the detail-only re-fetch left the list row
 * stale after an edit), and the view re-renders.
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

	// 0121 D8: clear the previous notice before a save (success overwrites it
	// with "Updated N field(s)"; the no-op and failure paths leave it cleared).
	slot.notice = "";

	const body = /** @type {Record<string, unknown>} */ ({});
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
			// 0121 D9 tri-state: an explicit null clears the column to NULL.
			body[f] = null;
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
			// 0121 D7: stay in edit mode after a successful save — the form keeps
			// the values the user typed (which are now the saved values) so they can
			// keep editing and saving; the "Updated N field(s)" notice shows above.
			// Authoritative re-fetch: the detail (now the saved values) shows what
			// the PUT actually wrote.
			await loadAppDetail(id);
			// 0086 I1b: refresh the shared list cache too, so the list row
			// shows the post-edit values (fetchApplications re-renders the
			// view on settle — the view is mounted here).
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

// --- Delete (DELETE /applications/:id, link-removal warning) ---

/**
 * Delete the selected job. BEFORE the DELETE the linked-conversation count is
 * verified with a FRESH read (GET /applications/:id/conversations — the 0044
 * m2m). Deleting a job removes its `conversation_applications` link rows only
 * (the linked conversations SURVIVE); the calibration Q&A library is
 * durable/global (0048 inc 1) and is NOT touched by the delete. The confirm
 * dialog names exactly what is removed, by count; if the verification fails,
 * the delete is aborted (no guessing the count). After the DELETE the
 * response's `links_removed` is the authoritative link count — a disagreement
 * with the pre-delete client count is surfaced, never silently reconciled.
 */
async function handleAppsDelete() {
	const slot = JD.state.applications;
	const id = slot.selectedId;
	if (!id || slot.detailStatus === "pending") return;
	const label = slot.detail ? slot.detail.company : id;

	// 1. Verify the count client-side (fresh read).
	let linked = /** @type {Array<JDJobConversationItem>} */ ([]);
	try {
		const convResponse = await fetch(api(`/applications/${id}/conversations`));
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

	// 0121 D8: the delete outcome is set AFTER backToList() (which clears the
	// notice) so it survives to the list view — held in a local until then.
	let deleteNotice = "";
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
		deleteNotice = `Deleted application ${id}; the backend removed ${data.links_removed} link(s) (authoritative link count).`;
		if (data.links_removed !== count) {
			// Surface the disagreement — do not silently reconcile.
			deleteNotice = `COUNT MISMATCH: the backend removed ${data.links_removed} link(s), but the pre-delete client-side count was ${count}. ${deleteNotice}`;
		}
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
	}
	backToList();
	// 0121 D8/R7: the delete outcome is a FRESH notice — set it AFTER backToList()
	// (which clears the STALE notice on the way out), then render it explicitly.
	// #apps-notice-list is a render-time read of slot.notice (renderApplicationsView)
	// and lives in the now-visible list pane, so the outcome shows in the list view;
	// this flow owns the render that displays its own outcome — it does not rely on
	// fetchApplications' re-render (which may early-return while a fetch is already
	// pending). fetchApplications then refreshes the list rows.
	slot.notice = deleteNotice;
	renderApplicationsView();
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

	// 0121 R7: the outcome notice lives per-context (all render-time reads of the
	// SAME slot.notice — single source of truth, no partial state). The list copy
	// (#apps-notice-list) carries the create/delete outcomes in the list view; the
	// edit copy (#apps-notice-edit) carries the save outcome at the edit form's
	// bottom, by Save/Cancel (no more scrolling to the top). The panes are mutually
	// exclusive (list / create / detail), so at most one copy is ever on screen.
	/**
	 * Render one per-context copy of the outcome notice (a render-time read of
	 * slot.notice): hidden when slot.notice is empty, otherwise showing it.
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
	// 0121 D5: the detail view's action row (Edit + Delete) hides when empty —
	// in edit mode both buttons are hidden (Save/Cancel move to the form bottom),
	// so the row itself hides to avoid an empty gap. Mirrors the Delete rule
	// (the row's always-on button).
	const detailActionsRow = /** @type {HTMLElement | null} */ (
		document.getElementById("apps-detail-actions")
	);
	if (detailActionsRow) detailActionsRow.hidden = !inDetail || slot.editing;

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

// --- Cross-view entry point (0086 I2) ---

/**
 * Open the Applications view with this job's detail selected (the 0086 I2
 * cross-view opener: switch views, then select). Called from other views (the
 * conversation header's chip labels) — selectApplication loads the detail and
 * linked conversations for the newly visible view.
 * @param {string} id
 */
async function openApplication(id) {
	window.switchView("applications");
	await selectApplication(id);
}

// --- Window globals (file:// pattern: no ES modules) ---
window.renderApplicationsView = renderApplicationsView;
window.fetchApplications = fetchApplications;
window.openApplication = openApplication;
