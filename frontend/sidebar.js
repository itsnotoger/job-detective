/// <reference path="./global.d.ts" />
/**
 * Sidebar management: toggle visibility, fetch and render the conversation
 * list (plan 0111 Inc 3: the row-1 status icon + reserved action bar, the
 * list-entry patch, the finally-block refetch).
 */

const { sidebarVisible } = JD.state;

/**
 * Escape HTML to prevent XSS when rendering user-supplied strings.
 * Local copy — mirrors utils.js for sidebar isolation.
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

/**
 * Toggle sidebar visibility. The single working toggle (the always-visible ☰ in
 * the top bar) drives this; it flips `sidebarVisible` and shows/hides `#sidebar`.
 */
function toggleSidebar() {
	const sidebar = /** @type {HTMLElement | null} */ (
		document.getElementById("sidebar")
	);
	sidebarVisible.value = !sidebarVisible.value;
	if (sidebar) {
		sidebar.style.display = sidebarVisible.value ? "" : "none";
	}
}

/**
 * Register the callback for when a sidebar conversation item is clicked.
 * Breaks the circular dependency between sidebar.js and conversation.js.
 */
/** @type {((convId: string, modelId: string) => void) | null} */
let onConversationSelected = null;

/**
 * @param {((convId: string, modelId: string) => void) | null} fn
 */
function setOnConversationSelected(fn) {
	onConversationSelected = fn;
}
window.setOnConversationSelected = setOnConversationSelected;

/**
 * Render the sidebar list from `JD.state.conversations` (already in the
 * server's `updated_at DESC` order; a list-entry patch re-sorts stably —
 * equal timestamps keep their current order, so opening never jiggles the
 * list).
 *
 * Row 1: title + status icon (to the title's RIGHT — manual review finding 5)
 * + the reserved 2-slot action bar (plan 0111 D4 / Inc 3). Row 2: the kind
 * pill (unchanged).
 */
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

		// Row 1: title + status icon (to the title's RIGHT — manual review
		// finding 5) + reserved action bar. DOM order sets the flex layout.
		const row1 = document.createElement("div");
		row1.className = "conv-row1";

		const titleSpan = document.createElement("span");
		titleSpan.className = "conv-title";
		titleSpan.textContent = title;
		row1.appendChild(titleSpan);

		// D4 precedence: spinner (a generation in flight for THIS conversation)
		// > dot (the server's `unseen` flag) > empty. No client-side unseen
		// state — the dot renders from the list data alone. The spinner sources
		// from isConversationGenerating (Inc 4: the server's active set OR this
		// session's in-flight set), so it is immediate on send AND survives a
		// reload (server-driven).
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

		// The 2-slot action bar (stop = Inc 4, delete = future). The stop slot
		// is active for ANY conversation that has a generation in flight —
		// INCLUDING the open one (manual review finding 6, an explicit user
		// override of the Inc 4 "no duplicate affordance" design: the open
		// conversation keeps its morphed Send→Stop button AND gets the row's
		// stop button). Clicking it must not also trigger the row's select
		// (stopPropagation).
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

		// kind: 'insight' conversations get a small tag (plan 0046).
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
 * Patch ONE sidebar list entry from an authoritative sync response (plan
 * 0111 D4, re-based per-node by plan 0124 Inc 2): the view-GET marked the
 * VIEWED PATH's nodes seen in the same transaction as the snapshot it
 * returned, so the `unseen` argument (any node of the conversation unseen? —
 * derived by the caller from the snapshot's per-node flags) is the entry's
 * EXACT value, not an approximation: the dot clears for the viewed path but
 * PERSISTS while unseen nodes remain in non-viewed sibling subtrees (the
 * 0124 revisit fix — it no longer clears just because this path was opened).
 * The entry is re-sorted stably by `updated_at DESC` — equal timestamps keep
 * their current order, so opening a conversation never jiggles the list.
 *
 * No-op when the entry is missing: that means the list fetch never
 * succeeded (the list is in its error state — there is nothing rendered to
 * patch). The next successful fetchConversations rebuilds it; this is not a
 * fallback over data.
 * @param {string} convId
 * @param {number} lastSeenRevision — the sync response's `last_seen_revision`
 * @param {string} updatedAt — the sync response's `updated_at`
 * @param {boolean} unseen — the re-derived conversation-level flag (any node
 *   unseen?), computed by the caller from the sync response's per-node
 *   `unseen` (plan 0124 Inc 2)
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
	// Stable sort by `updated_at DESC` (ISO-lexicographic == chronological;
	// Array.prototype.sort is stable, so equal timestamps keep their order).
	convs.sort((a, b) =>
		a.updated_at < b.updated_at ? 1 : a.updated_at > b.updated_at ? -1 : 0,
	);
	renderConversationList();
}

/**
 * A generation just ended for `endedConvId` (its finally block): re-fetch
 * the conversation list iff the ended conversation is NOT the one open now —
 * the open conversation's entry was already patched by its final sync's
 * response (plan 0111 Inc 3). This is how the unseen dot appears for a
 * background conversation, before the Inc 4 poll exists.
 * @param {string} endedConvId
 */
function refetchConversationsIfClosed(endedConvId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput && convIdInput.value === endedConvId) return;
	window.fetchConversations();
}

/**
 * Fetch conversations from the backend and render the sidebar list.
 */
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
		// Store the full list in shared state — the sidebar renders from it and
		// the Insights view filters it client-side on kind (plan 0046 D4).
		// Server-ordered `updated_at DESC` (plan 0111 D4).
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
