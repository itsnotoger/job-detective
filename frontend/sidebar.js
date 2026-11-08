/// <reference path="./global.d.ts" />
/**
 * Sidebar management: toggle visibility, fetch and render the conversation list.
 */

const { sidebarVisible } = JD.state;

/**
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

function toggleSidebar() {
	const sidebar = /** @type {HTMLElement | null} */ (
		document.getElementById("sidebar")
	);
	sidebarVisible.value = !sidebarVisible.value;
	if (sidebar) {
		sidebar.style.display = sidebarVisible.value ? "" : "none";
	}
}

/** @type {((convId: string, modelId: string) => void) | null} */
let onConversationSelected = null;

/**
 * @param {((convId: string, modelId: string) => void) | null} fn
 */
function setOnConversationSelected(fn) {
	onConversationSelected = fn;
}
window.setOnConversationSelected = setOnConversationSelected;

function renderConversationList() {
	const listEl = /** @type {HTMLDivElement | null} */ (
		document.getElementById("sidebar-list")
	);
	if (!listEl) return;
	const convs = JD.state.conversations;
	if (!Array.isArray(convs) || convs.length === 0) {
		listEl.innerHTML = '<li class="empty">No conversations yet</li>';
		return;
	}
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	listEl.innerHTML = "";
	for (const conv of convs) {
		const li = document.createElement("li");
		const title = conv.title?.trim() ? conv.title : "Untitled";

		const row1 = document.createElement("div");
		row1.className = "conv-row1";

		const titleSpan = document.createElement("span");
		titleSpan.className = "conv-title";
		titleSpan.textContent = title;
		row1.appendChild(titleSpan);

		// Spinner from isConversationGenerating (immediate on send, survives reload).
		const isGenerating = window.isConversationGenerating(conv.id);
		const status = document.createElement("span");
		if (isGenerating) {
			status.className = "conv-status conv-status-spinner";
		} else if (conv.unseen) {
			status.className = "conv-status conv-status-dot";
		} else {
			status.className = "conv-status";
		}
		row1.appendChild(status);

		const actions = document.createElement("div");
		actions.className = "conv-actions";
		if (isGenerating) {
			const stopBtn = document.createElement("button");
			stopBtn.type = "button";
			stopBtn.className = "conv-stop";
			stopBtn.innerText = "Stop";
			stopBtn.title = `Stop this conversation's generation`;
			stopBtn.onclick = (e) => {
				e.stopPropagation();
				window.stopGeneration(conv.id);
			};
			actions.appendChild(stopBtn);
		}
		row1.appendChild(actions);

		li.appendChild(row1);

		if (conv.kind === "insight") {
			const tag = document.createElement("span");
			tag.className = "conv-kind-tag";
			tag.innerText = "insight";
			li.appendChild(tag);
		}
		li.title = title;
		li.dataset.convId = conv.id;
		li.onclick = () => {
			if (onConversationSelected) {
				onConversationSelected(conv.id, conv.model_id || "");
			}
		};
		if (convIdInput && String(conv.id) === convIdInput.value) {
			li.classList.add("active");
		}
		listEl.appendChild(li);
	}
}

/**
 * @param {string} convId
 * @param {number} lastSeenRevision — the sync response's `last_seen_revision`
 * @param {string} updatedAt — the sync response's `updated_at`
 * @param {boolean} unseen — the re-derived conversation-level flag (any node
 *   unseen?), from the sync response's per-node `unseen`
 */
function patchConversationListEntry(
	convId,
	lastSeenRevision,
	updatedAt,
	unseen,
) {
	const convs = JD.state.conversations;
	if (!Array.isArray(convs)) return;
	const entry = convs.find((c) => c.id === convId);
	if (!entry) return;
	entry.unseen = unseen;
	entry.last_seen_revision = lastSeenRevision;
	entry.updated_at = updatedAt;
	convs.sort((a, b) =>
		a.updated_at < b.updated_at ? 1 : a.updated_at > b.updated_at ? -1 : 0,
	);
	renderConversationList();
}

/**
 * @param {string} endedConvId
 */
function refetchConversationsIfClosed(endedConvId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput && convIdInput.value === endedConvId) return;
	window.fetchConversations();
}

async function fetchConversations() {
	const listEl = /** @type {HTMLDivElement | null} */ (
		document.getElementById("sidebar-list")
	);
	if (!listEl) return;
	try {
		const response = await fetch(api("/conversations"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(errMsg)}</li>`;
			console.error("fetchConversations failed:", errMsg);
			return;
		}
		const data = await response.json();
		if (!Array.isArray(data)) {
			const bad = JSON.stringify(data).slice(0, 300);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: expected an array, got ${escapeHtml(bad)}</li>`;
			console.error("fetchConversations: non-array response:", bad);
			return;
		}
		// Full list in shared state — the Insights view filters it on kind.
		JD.state.conversations = data;
		renderConversationList();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(msg)}</li>`;
		console.error("fetchConversations failed:", err);
	}
}

window.toggleSidebar = toggleSidebar;
window.fetchConversations = fetchConversations;
window.renderConversationList = renderConversationList;
window.patchConversationListEntry = patchConversationListEntry;
window.refetchConversationsIfClosed = refetchConversationsIfClosed;
