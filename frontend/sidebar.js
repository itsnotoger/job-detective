/// <reference path="./global.d.ts" />
/**
 * Sidebar management: toggle visibility, fetch and render conversation list.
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
 * Fetch conversations from the backend and render the sidebar list.
 */
async function fetchConversations() {
	const listEl = /** @type {HTMLDivElement} */ (
		document.getElementById("sidebar-list")
	);
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!listEl) return;
	try {
		const response = await fetch(api("/conversations"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			listEl.innerHTML = `<li class="empty" style="color:#dc2626">Conversations: ${escapeHtml(errMsg)}</li>`;
			console.error("fetchConversations failed:", errMsg);
			return;
		}
		const data = await response.json();
		// Store the full list in shared state — the sidebar renders from it and
		// the Insights view filters it client-side on kind (plan 0046 D4).
		if (Array.isArray(data)) {
			JD.state.conversations = data;
		}
		if (!Array.isArray(data) || data.length === 0) {
			listEl.innerHTML = '<li class="empty">No conversations yet</li>';
			return;
		}
		listEl.innerHTML = "";
		for (const conv of data) {
			const li = document.createElement("li");
			const title = conv.title?.trim() ? conv.title : "Untitled";
			li.innerHTML = `<span class="conv-title">${escapeHtml(title)}</span>`;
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
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		listEl.innerHTML = `<li class="empty" style="color:#dc2626">Conversations: ${escapeHtml(msg)}</li>`;
		console.error("fetchConversations failed:", err);
	}
}

window.toggleSidebar = toggleSidebar;
window.fetchConversations = fetchConversations;
