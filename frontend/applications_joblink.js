/// <reference path="./global.d.ts" />
/**
 * Membership UI for the conversation header; link-at-birth is gone - the model
 * links jobs via its tools, the user soft-unlinks from the header.
 */

const JOB_LINK_DISPLAY_CAP = 20;
window.JOB_LINK_DISPLAY_CAP = JOB_LINK_DISPLAY_CAP;

/**
 * @param {string} applicationId
 * @returns {string | null} the label, or null when the id is not in the cache.
 */
function getApplicationLabel(applicationId) {
	const item = JD.state.applications.items.find((i) => i.id === applicationId);
	if (!item) return null;
	return item.job_title
		? `${item.company_name} — ${item.job_title}`
		: item.company_name;
}

async function ensureApplicationsLoaded() {
	const slot = JD.state.applications;
	if (slot.listStatus === "pending" || slot.listStatus === "done") return;
	await fetchApplications();
}

/**
 * A fresh conversation starts unlinked - the model links the job via its tools
 * during chat.
 * @param {string} applicationId
 */
async function chatForApplication(applicationId) {
	let response;
	try {
		response = await jdFetch(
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
		let body = "";
		try {
			body = await response.text();
		} catch (_err) {}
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
		await window.showConversation(conversationId, "");
		return;
	}
	window.resetConversationState();
	switchView("conversation");
	window.fetchConversations();
}

/**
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
	for (const id of applicationIds.slice(-JOB_LINK_DISPLAY_CAP)) {
		const label = getApplicationLabel(id);
		const chip = document.createElement("span");
		chip.className = "conversation-job-chip";
		if (label === null) {
			chip.title = `Job ${id} was not in the GET /applications cache — showing the raw id.`;
		} else {
			chip.title = id;
		}
		const labelEl = document.createElement("span");
		labelEl.className = "chip-label";
		labelEl.innerText = label ?? id;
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
 * Soft unlink: if the conversation touches the job again (model tools), the
 * backend re-links.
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
		showTransientError(`Unlink failed: ${msg}`);
		console.error(`unlinkConversationApplication: ${msg}`);
		return;
	}
	const url = window.api(
		`/conversations/${conversationId}/applications/${applicationId}`,
	);
	let response;
	try {
		response = await jdFetch(url, { method: "DELETE" });
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showTransientError(`Unlink ${applicationId} failed: ${msg}`);
		console.error(
			`unlinkConversationApplication: DELETE ${url} failed: ${msg}`,
		);
		return;
	}
	if (!response.ok) {
		let body = "";
		try {
			body = await response.text();
		} catch (_err) {}
		showTransientError(
			`Unlink ${applicationId} failed (HTTP ${response.status}): ${body}`,
		);
		console.error(
			`unlinkConversationApplication: DELETE ${url} failed (HTTP ${response.status}): ${body}`,
		);
		return;
	}
	JD.state.currentConversationApplicationIds =
		JD.state.currentConversationApplicationIds.filter(
			(aid) => aid !== applicationId,
		);
	await updateConversationJobDisplay(
		JD.state.currentConversationApplicationIds,
	);
}

window.chatForApplication = chatForApplication;
window.updateConversationJobDisplay = updateConversationJobDisplay;
window.unlinkConversationApplication = unlinkConversationApplication;
window.getApplicationLabel = getApplicationLabel;
