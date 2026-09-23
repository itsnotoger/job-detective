/// <reference path="./global.d.ts" />

/**
 * Entry point: DOM refs, model fetch, connectivity, view switching, init.
 *
 * Model-scoping contract: the top-bar `#model-select` is the DEFAULT model for
 * new conversations and stateless flows (Insights/Calibration, 0034+). An open
 * conversation keeps its OWN model, locked at creation (backend chat.rs:109 /
 * forking.rs:143); that model is shown read-only in `#conversation-model` and
 * is never re-pointed by the top-bar selector.
 */

const { models, tools } = JD.state;

const messageInput = /** @type {HTMLInputElement} */ (
	document.getElementById("message-input")
);
const sendBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("send-btn")
);
const newConvBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("new-conv-btn")
);
const backgroundBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("background-btn")
);
const toggleSidebarBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("toggle-sidebar-btn")
);
const saveBackgroundBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("save-background-btn")
);
const insightsBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("insights-btn")
);
const dataExplorerBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("data-explorer-btn")
);
const appsBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("apps-btn")
);
const calibrationBtn = /** @type {HTMLButtonElement} */ (
	document.getElementById("calibration-btn")
);

/**
 * Switch the active view in the main pane. Views are `.view` sections in
 * `#main-pane`; only `.active` is shown. The stateful views (background,
 * insights, data-explorer) re-render their held state when shown — a completed
 * result stays, a pending request keeps spinning, and the in-flight request is
 * NEVER cancelled on switch (the promise resolves and updates its state slot).
 * @param {"conversation" | "applications" | "background" | "insights" | "data-explorer" | "calibration"} viewId
 */
function switchView(viewId) {
	const views = document.querySelectorAll("#main-pane .view");
	for (const v of views) {
		v.classList.toggle("active", v.id === `${viewId}-view`);
	}
	// Load the background on demand when its view is shown, and (re)render the
	// transient "Draft (unsaved)" overlay from state (0036: Calibration's derive
	// hands its draft here; the draft is in-memory only — it survives view
	// switches but is lost on reload, and is persisted only by an explicit Save).
	if (viewId === "background") {
		loadBackground();
		window.renderBackgroundDraft();
	}
	// Render each stateful view's held state when shown (0034).
	if (viewId === "insights") {
		renderInsightsView();
	}
	if (viewId === "data-explorer") {
		renderDataExplorerView();
	}
	// Applications (0035): render the held list/detail state when shown, and
	// fetch the list if it has never been fetched (or its fetch failed).
	if (viewId === "applications") {
		renderApplicationsView();
		const s = JD.state.applications.listStatus;
		if (s === "idle" || s === "error") {
			window.fetchApplications();
		}
	}
	// Calibration (0036): render the held scope/questions state when shown, and
	// fetch the recorded Q&A if it has never been fetched (or its fetch failed)
	// for the current scope. openCalibration() resets scope-dependent state and
	// sets questionsStatus to "idle", so a scope change re-fetches on entry.
	if (viewId === "calibration") {
		window.renderCalibrationView();
		const s = JD.state.calibration.questionsStatus;
		if (s === "idle" || s === "error") {
			window.fetchCalibrationQuestions();
		}
	}
	// Conversation (0035): refresh the composer's job picker — an open
	// conversation shows its immutable linked job read-only; a new one shows
	// the live picker.
	if (viewId === "conversation") {
		window.updateJobPicker();
	}
}
window.switchView = switchView;

/**
 * Set the top-bar connectivity indicator.
 * @param {"checking" | "ok" | "err"} status
 * @param {string} detail — human-readable status text.
 */
function setConnectivity(status, detail) {
	const el = /** @type {HTMLElement | null} */ (
		document.getElementById("connectivity-status")
	);
	const text = document.getElementById("connectivity-text");
	if (!el || !text) return;
	el.classList.remove("checking", "ok", "err");
	el.classList.add(status);
	text.innerText = detail;
}

/**
 * Health-check the backend (GET / → {"status":"ok","provider":...}) and reflect
 * the result in the top-bar indicator. A down backend reads as one coherent
 * "backend unreachable" failure rather than N scattered per-flow errors.
 * @returns {Promise<boolean>} true if the backend is reachable and healthy.
 */
async function checkConnectivity() {
	setConnectivity("checking", "Checking…");
	try {
		const response = await fetch(api("/"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			setConnectivity(
				"err",
				`backend unreachable (HTTP ${response.status}: ${errMsg})`,
			);
			return false;
		}
		const data = /** @type {{ status: string, provider: string }} */ (
			await response.json()
		);
		if (data.status !== "ok") {
			setConnectivity("err", `backend unhealthy: ${JSON.stringify(data)}`);
			return false;
		}
		setConnectivity("ok", `Connected (${data.provider})`);
		return true;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setConnectivity("err", `backend unreachable (${msg})`);
		return false;
	}
}

/**
 * Fetch available models from the backend and update the top-bar dropdown.
 * On a fetch failure the connectivity indicator is left as set by
 * checkConnectivity (per-flow errors are surfaced in the console + model area).
 */
async function fetchModels() {
	try {
		const response = await fetch(api("/models"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			showModelStatus(`Models: ${errMsg}`);
			console.error("fetchModels failed:", errMsg);
			return;
		}
		const data = await response.json();
		if (!data.models || !Array.isArray(data.models)) {
			const badResp = JSON.stringify(data).slice(0, 200);
			showModelStatus("Models: unexpected response format");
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
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showModelStatus(`Models: ${msg}`);
		console.error("fetchModels failed:", err);
	}
}

/**
 * Update the "Default model" dropdown and the empty-model state.
 * Empty-model state (GET /models returned no models): show the no-models
 * message and disable Send — an empty model_id is a 400 (chat.rs:116).
 */
function updateModelDropdown() {
	const modelSelect = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	if (!modelSelect) return;
	modelSelect.innerHTML = "";
	if (models.length === 0) {
		modelSelect.disabled = true;
		showModelStatus("No models available — check your provider config");
		setSendEnabled(false);
		return;
	}
	modelSelect.disabled = false;
	showModelStatus("");
	setSendEnabled(true);
	for (const m of models) {
		const opt = document.createElement("option");
		opt.value = m.id;
		opt.innerText = m.name;
		modelSelect.appendChild(opt);
	}
}

/**
 * Set the text of the `#model-status` span (the empty-model / fetch-error line).
 * @param {string} text
 */
function showModelStatus(text) {
	const el = document.getElementById("model-status");
	if (el) el.innerText = text;
}

/**
 * Fetch the tool registry (GET /tools) and render the top-bar tool toggles.
 * The registry is provider-independent (the per-provider encoding happens
 * server-side in llm.rs); the checked subset is `JD.state.enabledTools`,
 * sent dense-in as `tools` on every POST /.
 */
async function fetchTools() {
	try {
		const response = await fetch(api("/tools"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			showToolStatus(`Tools: ${errMsg}`);
			console.error("fetchTools failed:", errMsg);
			return;
		}
		const data = /** @type {Array<JDTool>} */ (await response.json());
		if (!Array.isArray(data)) {
			const badResp = JSON.stringify(data).slice(0, 200);
			showToolStatus("Tools: unexpected response format");
			console.error("fetchTools failed: expected an array, got:", badResp);
			return;
		}
		tools.length = 0;
		for (const t of data) {
			tools.push(t);
		}
		updateToolToggles();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showToolStatus(`Tools: ${msg}`);
		console.error("fetchTools failed:", err);
	}
}

/**
 * Render one checkbox per registry tool in the top-bar toggle area. Checked
 * state comes from `JD.state.enabledTools` (the globally enabled names); the
 * label is the tool name and its title carries the tool's description.
 */
function updateToolToggles() {
	const container = /** @type {HTMLDivElement | null} */ (
		document.getElementById("tool-toggles")
	);
	if (!container) return;
	container.innerHTML = "";
	for (const t of tools) {
		const label = document.createElement("label");
		label.className = "tool-toggle";
		label.title = t.description;

		const cb = document.createElement("input");
		cb.type = "checkbox";
		cb.checked = JD.state.enabledTools.includes(t.name);
		cb.onchange = () => handleToolToggle(t.name, cb.checked);
		label.appendChild(cb);
		label.appendChild(document.createTextNode(` ${t.name}`));

		container.appendChild(label);
	}
}

/**
 * Apply a top-bar tool toggle: rebuild `JD.state.enabledTools` from the
 * REGISTRY order (not checkbox order). The backend resolves the names
 * order-preserving, so a stable wire order keeps the prompt-cache key stable
 * when an unrelated tool is toggled.
 * @param {string} name — the toggled tool's name.
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleToolToggle(name, enabled) {
	const set = new Set(JD.state.enabledTools);
	if (enabled) {
		set.add(name);
	} else {
		set.delete(name);
	}
	JD.state.enabledTools = tools.map((t) => t.name).filter((n) => set.has(n));
}

/**
 * Sync the top-bar reasoning toggle with `JD.state.generateReasoning`
 * (plan 0052). The checkbox is static markup in index.html; state is the
 * source of truth, and this wires the change handler back to state.
 */
function updateReasoningToggle() {
	const cb = /** @type {HTMLInputElement | null} */ (
		document.getElementById("reasoning-toggle")
	);
	if (!cb) return;
	cb.checked = JD.state.generateReasoning;
	cb.onchange = () => handleReasoningToggle(cb.checked);
}

/**
 * Apply the top-bar reasoning toggle to `JD.state.generateReasoning`.
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleReasoningToggle(enabled) {
	JD.state.generateReasoning = enabled;
}

/**
 * Sync the top-bar developer-mode toggle with `JD.state.developerMode`
 * (plan 0043). The checkbox is static markup in index.html; state is the
 * source of truth, and this wires the change handler back to state.
 */
function updateDeveloperModeToggle() {
	const cb = /** @type {HTMLInputElement | null} */ (
		document.getElementById("developer-mode")
	);
	if (!cb) return;
	cb.checked = JD.state.developerMode;
	cb.onchange = () => handleDeveloperModeToggle(cb.checked);
}

/**
 * Apply the top-bar developer-mode toggle to `JD.state.developerMode`
 * (plan 0043) and re-render the visible conversation: notices render from
 * this flag AT RENDER TIME (appendNotice), so the same full-rebuild entry
 * point as the sync path (buildTree + renderTree — clear + re-append every
 * turn) immediately shows or hides every synthetic notice.
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleDeveloperModeToggle(enabled) {
	JD.state.developerMode = enabled;
	buildTree();
	renderTree();
	syncValidateButton();
}

/**
 * Show the developer-mode-only Validate button at the right end of the
 * conversation-id bar; remove it in normal mode (no DOM, matching the
 * appendNotice dev-gate idiom). Idempotent.
 */
function syncValidateButton() {
	const bar = /** @type {HTMLElement | null} */ (
		document.getElementById("header-bar")
	);
	if (!bar) return;
	let btn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("validate-btn")
	);
	if (JD.state.developerMode) {
		if (!btn) {
			btn = document.createElement("button");
			btn.id = "validate-btn";
			btn.className = "validate-btn";
			btn.innerText = "Validate";
			btn.title =
				"Run the read-only validation check and show the result panel";
			btn.onclick = () => {
				openValidation();
			};
			bar.appendChild(btn);
		}
	} else if (btn) {
		btn.remove();
	}
}

/**
 * Set the text of the `#tool-status` span (the fetch-error line in the tool
 * toggle area).
 * @param {string} text
 */
function showToolStatus(text) {
	const el = document.getElementById("tool-status");
	if (el) el.innerText = text;
}

/**
 * Enable/disable the Send button based on model availability.
 * @param {boolean} enabled
 */
function setSendEnabled(enabled) {
	// Never enable mid-send; restore state happens in handleSendMessage's finally.
	if (enabled && !JD.state.isSending.value) sendBtn.disabled = false;
	if (!enabled) sendBtn.disabled = true;
}

/**
 * Handle sending a message.
 * Defers input clearing to after success so text is preserved on failure.
 */
async function handleSendMessage() {
	const text = messageInput.value.trim();
	if (!text) return;

	// Empty-model guard: an empty model_id is a 400 (chat.rs:116).
	if (models.length === 0) {
		appendError("No models available — check your provider config.");
		return;
	}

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
		// Always restore button state (respecting the no-models state).
		sendBtn.disabled = models.length === 0;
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
	// Check backend reachability (sets the top-bar indicator), then fetch
	// models and conversations.
	await checkConnectivity();
	await fetchModels();
	await fetchTools();
	// 0052: sync the static reasoning toggle to state (state is the source
	// of truth — the HTML `checked` is just the pre-init default).
	updateReasoningToggle();
	// 0043: sync the static developer-mode toggle to state (same pattern).
	updateDeveloperModeToggle();
	// 0082 Stage 2: reflect the initial developerMode state on the
	// dev-mode-only Validate button (created/removed in the header bar).
	syncValidateButton();
	await fetchConversations();

	// Applications (0035): load the job cache up front — it feeds the
	// composer's job picker and the conversation header's job label.
	await window.fetchApplications();
	window.updateJobPicker();

	// Wire sidebar to conversation module.
	setOnConversationSelected(showConversation);

	// Wire shell buttons — single source of truth (no inline handlers).
	toggleSidebarBtn.onclick = toggleSidebar;
	newConvBtn.onclick = createNewConversation;
	// 0042 Inc 6: Background lives in the sidebar now (was the top-bar button).
	backgroundBtn.onclick = () => switchView("background");
	insightsBtn.onclick = () => switchView("insights");
	dataExplorerBtn.onclick = () => switchView("data-explorer");
	appsBtn.onclick = () => switchView("applications");
	// Calibration (0036): the sidebar button opens the GLOBAL scope (no job);
	// a per-job entry point lives in the Applications detail pane
	// (window.openCalibration(applicationId)).
	calibrationBtn.onclick = () => window.openCalibration(null);
	saveBackgroundBtn.onclick = saveBackground;
	sendBtn.onclick = handleSendMessage;
	messageInput.onkeydown = handleKeyDown;

	// Default view: the front door (the applications view).
	switchView("applications");
}

/**
 * Reset the conversation view to a fresh (empty) state: clear the id/model
 * channels, the message tree, the bvcv map, stale-child tracking, and the
 * header displays (model + job link). Shared by "New Chat" and by flows that
 * lose the open conversation under them (e.g. 0035's delete cascade removing
 * a job's linked conversations). Does NOT switch views or refresh the sidebar.
 */
function resetConversationState() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	const headerInfo = document.getElementById("header-info");

	// Clear the hidden inputs (the conversation's model channel resets too).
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
	// No conversation open → nothing to persist; drop any pending navigation
	// flush (and invalidate in-flight ones) and clear the prior view's
	// stale-child state (per-view session state).
	cancelViewFlush();
	JD.state.staleChildren = {};

	if (headerInfo) headerInfo.innerText = "New Conversation";
	// No conversation open → no per-conversation model to show.
	updateConversationModelDisplay("");

	// No conversation open → no linked jobs (0044 m2m). The composer's job
	// picker returns to its live (new-conversation) mode.
	JD.state.currentConversationApplicationIds = [];
	const jobDisplay = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (jobDisplay) {
		jobDisplay.innerText = "";
		jobDisplay.title = "";
	}
	window.updateJobPicker();

	// Clear messages area.
	const messagesEl = document.getElementById("messages");
	if (messagesEl) messagesEl.innerHTML = "";
}
window.resetConversationState = resetConversationState;

/**
 * Unselect the current conversation: clear selection, reset state, refresh sidebar.
 * Sending a message without a conversation selected will auto-create one on the backend
 * using the top-bar DEFAULT model.
 */
function createNewConversation() {
	resetConversationState();

	// New chat is the conversation view.
	switchView("conversation");

	// Refresh sidebar to remove any stale active highlight.
	window.fetchConversations();
}
window.createNewConversation = createNewConversation;

// Run init.
(async () => {
	await init();
})();
