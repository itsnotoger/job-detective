/// <reference path="./global.d.ts" />

/**
 * Entry point: DOM refs, fetch models, init.
 */

const { models } = JD.state;

const messageInput = /** @type {HTMLInputElement} */ (
	document.getElementById("message-input")
);
const sendBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("send-btn")
);
const newConvBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("new-conv-btn")
);
const settingsBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("settings-btn")
);
const settingsPanel = /** @type {HTMLDivElement} */ (
	document.getElementById("settings-panel")
);

/**
 * Fetch available models from the backend and update the dropdown.
 */
async function fetchModels() {
	try {
		const response = await fetch(api("/models"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			const statusText = document.getElementById("status-text");
			if (statusText) {
				statusText.innerText = `Models: ${errMsg}`;
			}
			console.error("fetchModels failed:", errMsg);
			return;
		}
		const data = await response.json();
		if (!data.models || !Array.isArray(data.models)) {
			const badResp = JSON.stringify(data).slice(0, 200);
			const statusText = document.getElementById("status-text");
			if (statusText) {
				statusText.innerText = "Models: unexpected response format";
			}
			console.error(
				"fetchModels failed: missing models array in response:",
				badResp,
			);
			return;
		}
		models.length = 0;
		for (const m of data.models) {
			models.push(m);
		}
		updateModelDropdown();
		const statusText = document.getElementById("status-text");
		if (statusText) {
			statusText.innerText = "Ready";
		}
	} catch (err) {
		const statusText = document.getElementById("status-text");
		if (statusText) {
			statusText.innerText = `Models: ${err instanceof Error ? err.message : "unknown error"}`;
		}
		console.error("fetchModels failed:", err);
	}
}

/**
 * Update the model dropdown with available models.
 */
function updateModelDropdown() {
	const modelSelect = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	if (!modelSelect) return;
	modelSelect.innerHTML = "";
	for (const m of models) {
		const opt = document.createElement("option");
		opt.value = m.id;
		opt.innerText = m.name;
		modelSelect.appendChild(opt);
	}
}

/**
 * Handle sending a message.
 * Defers input clearing to after success so text is preserved on failure.
 */
async function handleSendMessage() {
	const text = messageInput.value.trim();
	if (!text) return;

	// Disable button and show progress while waiting.
	sendBtn.disabled = true;
	sendBtn.innerText = "Sending...";

	try {
		const ok = await sendMessage(text);
		if (ok) {
			// Clear input only after confirmed success.
			messageInput.value = "";
		}
	} finally {
		// Always restore button state.
		sendBtn.disabled = false;
		sendBtn.innerText = "Send";
	}
}

/**
 * Handle keyboard input.
 * @param {KeyboardEvent} e
 */
function handleKeyDown(e) {
	if (e.key === "Enter" && !e.shiftKey) {
		e.preventDefault();
		handleSendMessage();
	}
}

/**
 * Initialize the application.
 */
async function init() {
	// Load user settings.
	loadUserBackground();

	// Fetch models and conversations.
	await fetchModels();
	await fetchConversations();

	// Wire sidebar to conversation module.
	setOnConversationSelected(showConversation);

	// Set up event listeners.
	sendBtn.onclick = handleSendMessage;
	messageInput.onkeydown = handleKeyDown;
	settingsBtn.onclick = () => {
		settingsPanel.style.display =
			settingsPanel.style.display === "block" ? "none" : "block";
	};
	newConvBtn.onclick = createNewConversation;
}

/**
 * Unselect the current conversation: clear selection, reset state, refresh sidebar.
 * Sending a message without a conversation selected will auto-create one on the backend.
 */
function createNewConversation() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	const headerInfo = document.getElementById("header-info");

	// Clear the hidden inputs.
	if (convIdInput) convIdInput.value = "";
	if (modelIdInput) modelIdInput.value = "";

	// Reset conversation state.
	for (const key in JD.state.messageById) {
		delete JD.state.messageById[key];
	}
	JD.state.activePath.length = 0;
	JD.state.childrenByParent.clear();
	// A fresh conversation has no viewed-child map yet — the first chat POST
	// sends an empty bvcv (the backend seeds it from the new root).
	JD.state.bvcv = {};

	if (headerInfo) headerInfo.innerText = "New Conversation";

	// Clear messages area.
	const messagesEl = document.getElementById("messages");
	if (messagesEl) messagesEl.innerHTML = "";

	// Refresh sidebar to remove any stale active highlight.
	window.fetchConversations();
}
window.createNewConversation = createNewConversation;

// Run init.
(async () => {
	await init();
})();
