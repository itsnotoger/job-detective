/// <reference path="./global.d.ts" />
/**
 * Applications ↔ conversation membership (0035 section 3, reworked by 0045):
 * the conversation header's interactive member list (one chip per linked
 * job, × unlinks via DELETE /conversations/:id/applications/:application_id),
 * the per-row "Chat" action (0042 Inc 4), and the "Company — Job title"
 * label lookup for the shared job cache. The 0035 composer job picker
 * (link-at-birth) is gone: a conversation links jobs through the model's
 * tools (create/update/take_ownership), and the user soft-unlinks from the
 * header. Sibling of applications.js: reads the shared job cache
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
 * known but linked to no conversation, start a FRESH conversation and let
 * the user ask the model (0045: link-at-birth is gone — there is no way to
 * pre-select the job; the model links it via its tools when the
 * conversation touches it).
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
	// No linked conversation — start a FRESH conversation and let the user
	// ask the model (0045 decision: no composer prefill; the model links the
	// job via its tools when the conversation touches it).
	window.resetConversationState();
	switchView("conversation");
	window.fetchConversations();
}

/**
 * Render the open conversation's linked jobs (0045 membership) in the
 * conversation header (#conversation-job) as an interactive member list:
 * one chip per linked application (pill shape reuses the .branch-badge
 * convention, notices.css). Labels come from the shared job cache (fetched
 * when idle/on error); an id missing from a done cache shows the RAW id
 * (no obfuscation, no invented label) with a title explaining the cache
 * miss. Each chip's LABEL opens the job's edit page (0086 I2:
 * window.openApplication) and carries a × affordance that unlinks (see
 * unlinkConversationApplication) — two separate affordances. The element
 * stays empty when the id list is empty (no linked jobs).
 * @param {string[]} applicationIds
 */
async function updateConversationJobDisplay(applicationIds) {
	const el = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (!el) return;
	if (applicationIds.length === 0) {
		el.innerHTML = "";
		el.title = "";
		return;
	}
	await ensureApplicationsLoaded();
	el.innerHTML = "";
	for (const id of applicationIds) {
		const label = getApplicationLabel(id);
		const chip = document.createElement("span");
		chip.className = "conversation-job-chip";
		if (label === null) {
			chip.title = `Job ${id} was not in the GET /applications cache — showing the raw id.`;
		} else {
			// No obfuscation: the title always carries the raw id.
			chip.title = id;
		}
		const labelEl = document.createElement("span");
		labelEl.className = "chip-label";
		labelEl.innerText = label ?? id;
		// 0086 I2: the label is the chip's cross-view opener (the job's edit
		// page in the Applications view). The chip's title (the raw id, or
		// the cache-miss note) still covers the label hover. The × stays a
		// separate unlink affordance (sibling, not nested — no propagation).
		labelEl.onclick = () => {
			window.openApplication(id);
		};
		const x = document.createElement("span");
		x.className = "chip-x";
		x.innerText = "×";
		x.title = `Unlink this job from the conversation (DELETE /conversations/:id/applications/${id})`;
		x.onclick = () => {
			unlinkConversationApplication(id);
		};
		chip.appendChild(labelEl);
		chip.appendChild(x);
		el.appendChild(chip);
	}
}

/**
 * Soft-unlink a job from the OPEN conversation (0045): DELETE
 * /conversations/:id/applications/:application_id (the conversation id comes
 * from the cross-module #current-conversation-id channel). A network
 * failure or non-2xx (e.g. the loud 404 for a missing link) is surfaced
 * verbatim (status + raw body) in the message pane, logged, and local state
 * is left UNTOUCHED (no half-update). On success: drop the id from
 * JD.state.currentConversationApplicationIds and re-render the chips. If the
 * conversation later touches the job again (via the model's tools), the
 * backend re-links it — a soft unlink, not a pin.
 * @param {string} applicationId
 */
async function unlinkConversationApplication(applicationId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const conversationId = convIdInput ? convIdInput.value : "";
	if (conversationId === "") {
		const msg =
			"no open conversation — nothing to unlink from (the #current-conversation-id channel is empty)";
		appendError(`Unlink failed: ${msg}`);
		console.error(`unlinkConversationApplication: ${msg}`);
		return;
	}
	const url = window.api(
		`/conversations/${conversationId}/applications/${applicationId}`,
	);
	let response;
	try {
		response = await fetch(url, { method: "DELETE" });
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Unlink ${applicationId} failed: ${msg}`);
		console.error(
			`unlinkConversationApplication: DELETE ${url} failed: ${msg}`,
		);
		return;
	}
	if (!response.ok) {
		let body = "";
		try {
			body = await response.text();
		} catch (_err) {
			// The status is already surfaced; an unreadable body stays empty.
		}
		appendError(
			`Unlink ${applicationId} failed (HTTP ${response.status}): ${body}`,
		);
		console.error(
			`unlinkConversationApplication: DELETE ${url} failed (HTTP ${response.status}): ${body}`,
		);
		return;
	}
	// Success: drop the id from local state and re-render the chips.
	JD.state.currentConversationApplicationIds =
		JD.state.currentConversationApplicationIds.filter(
			(aid) => aid !== applicationId,
		);
	await updateConversationJobDisplay(
		JD.state.currentConversationApplicationIds,
	);
}

// --- Window globals (file:// pattern: no ES modules) ---
window.chatForApplication = chatForApplication;
window.updateConversationJobDisplay = updateConversationJobDisplay;
window.unlinkConversationApplication = unlinkConversationApplication;
window.getApplicationLabel = getApplicationLabel;
