/// <reference path="./global.d.ts" />
/**
 * Sidebar management: toggle visibility, fetch and render conversation list.
 */

/** @type {JDNamespace} */
// biome-ignore lint/style/noVar: required for safe global-scope redeclaration across <script> tags
var JD = window.JD;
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
 * Toggle sidebar visibility.
 */
function toggleSidebar() {
	const sidebar = /** @type {HTMLElement | null} */ (
		document.getElementById("sidebar")
	);
	const toggleBtn = /** @type {HTMLElement | null} */ (
		document.getElementById("toggle-sidebar")
	);
	sidebarVisible.value = !sidebarVisible.value;
	if (sidebar) {
		sidebar.style.display = sidebarVisible.value ? "" : "none";
	}
	if (toggleBtn) {
		toggleBtn.style.display = sidebarVisible.value ? "none" : "block";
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
			let errMsg = `HTTP ${response.status}`;
			try {
				const errData = await response.json();
				errMsg = errData.details || errData.error || errMsg;
			} catch {
				errMsg = await response
					.text()
					.then(
						/** @type {(t: string) => string} */ ((t) => t.trim() || errMsg),
					);
			}
			listEl.innerHTML = `<li class="empty" style="color:#dc2626">Conversations: ${escapeHtml(errMsg)}</li>`;
			console.error("fetchConversations failed:", errMsg);
			return;
		}
		const data = await response.json();
		if (!Array.isArray(data) || data.length === 0) {
			listEl.innerHTML = '<li class="empty">No conversations yet</li>';
			return;
		}
		listEl.innerHTML = "";
		for (const conv of data) {
			const li = document.createElement("li");
			const title = conv.title?.trim() ? conv.title : "Untitled";
			li.innerHTML = `<span class="conv-title">${escapeHtml(title)}</span>`;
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
