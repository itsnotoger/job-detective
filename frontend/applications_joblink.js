/// <reference path="./global.d.ts" />
/**
 * Applications job link (0035 section 3): the composer's job picker
 * (application_id on the first POST / of a NEW conversation), the
 * conversation header's linked-job display (0044 m2m), the per-row "Chat"
 * action (0042 Inc 4), and the "Company — Job title" label lookup for the
 * shared job cache. Sibling of applications.js: reads the shared job cache
 * (JD.state.applications.items) and calls applications.js's
 * `fetchApplications` to ensure it is loaded.
 */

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

// --- Window globals (file:// pattern: no ES modules) ---
window.chatForApplication = chatForApplication;
window.updateJobPicker = updateJobPicker;
window.updateConversationJobDisplay = updateConversationJobDisplay;
window.getApplicationLabel = getApplicationLabel;
