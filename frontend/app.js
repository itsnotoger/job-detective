/// <reference path="./global.d.ts" />

/**
 * Entry point: DOM refs, fetch models, init.
 */

/** @type {JDNamespace} */
// biome-ignore lint/style/noVar: required for safe global-scope redeclaration across <script> tags
var JD = window.JD;
const { models } = JD.state;

// biome-ignore lint/style/noVar: required for safe global-scope redeclaration across <script> tags
var messageById = JD.state.messageById;
// biome-ignore lint/style/noVar: required for safe global-scope redeclaration across <script> tags
var activePath = JD.state.activePath;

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
			let errMsg = `HTTP ${response.status}`;
			try {
				const data = await response.json();
				errMsg = data.details || data.error || errMsg;
			} catch {
				errMsg = (await response.text().then((t) => t.trim())) || errMsg;
			}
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
 */
async function handleSendMessage() {
	const text = messageInput.value.trim();
	if (!text) return;
	messageInput.value = "";
	await sendMessage(text);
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
 * Create a new conversation: POST to backend, clear state, refresh sidebar.
 */
async function createNewConversation() {
	try {
		const response = await fetch(api("/conversations"), {
			method: "POST",
		});
		const data = await response.json();
		setConversationId(data.id);
		// Clear state.
		for (const key in messageById) {
			delete messageById[key];
		}
		activePath.length = 0;
		// Re-fetch conversations.
		await fetchConversations();
	} catch (err) {
		console.error("Failed to create new conversation:", err);
	}
}
window.createNewConversation = createNewConversation;

// Run init.
(async () => {
	await init();
})();
