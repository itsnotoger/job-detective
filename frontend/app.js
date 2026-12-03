/// <reference path="./global.d.ts" />

/**
 * Model-scoping contract: the top-bar `#model-select` is the DEFAULT model for
 * new conversations and stateless flows. An open conversation keeps its OWN
 * model, locked at creation; that model is shown read-only in
 * `#conversation-model` and is never re-pointed by the top-bar selector.
 */

const { models, toolBags } = JD.state;

const messageInput = /** @type {HTMLTextAreaElement} */ (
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
/**
 * Switch the active view in the main pane. Views are `.view` sections in
 * `#main-pane`; only `.active` is shown.
 * @param {"conversation" | "applications" | "background" | "insights" | "data-explorer"} viewId
 */
function switchView(viewId) {
	const views = document.querySelectorAll("#main-pane .view");
	for (const v of views) {
		v.classList.toggle("active", v.id === `${viewId}-view`);
	}
	if (viewId === "background") {
		loadBackground();
		if (JD.state.calibrationQuestions.visible) {
			window.openCalibrationQuestions();
		} else {
			window.renderBackgroundView();
		}
	}
	if (viewId === "insights") {
		renderInsightsView();
	}
	if (viewId === "data-explorer") {
		renderDataExplorerView();
	}
	if (viewId === "applications") {
		renderApplicationsView();
		const s = JD.state.applications.listStatus;
		if (s === "idle" || s === "error") {
			window.fetchApplications();
		}
	}
}
window.switchView = switchView;

/**
 * @returns {string} e.g. "insights-view" — "" when none is active (pre-init).
 */
function getActiveViewId() {
	const active = document.querySelector("#main-pane .view.active");
	return active ? /** @type {HTMLElement} */ (active).id : "";
}

/**
 * Set the top-bar connectivity chip's state and text. The detail is flat —
 * `text.textContent = detail`, no spans, no parsing. When space gets tight
 * the text wraps because the chip is the sole elastic element of the top
 * bar (it absorbs the pressure by narrowing; shell.css).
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
	text.textContent = detail;
}
window.setConnectivity = setConnectivity;

/**
 * Health-check backend (GET /); a down backend reads as one coherent failure
 * rather than N scattered per-flow errors.
 * @returns {Promise<boolean>} true if the backend is reachable and healthy.
 */
async function checkConnectivity() {
	setConnectivity("checking", "Checking…");
	try {
		const response = await jdFetch(api("/"));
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

async function fetchModels() {
	try {
		const response = await jdFetch(api("/models"));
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
 * @param {string} text
 */
function showModelStatus(text) {
	const el = document.getElementById("model-status");
	if (el) el.innerText = text;
}

/**
 * Fetch the tool registry (GET /tools) and render the top-bar bag toggles.
 * The tool registry is provider-independent; per-provider encoding happens
 * server-side.
 */
async function fetchTools() {
	try {
		const response = await jdFetch(api("/tools"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			showToolStatus(`Tool bags: ${errMsg}`);
			console.error("fetchTools failed:", errMsg);
			return;
		}
		const data = await response.json();
		if (!data || !Array.isArray(data.bags)) {
			const badResp = JSON.stringify(data).slice(0, 200);
			showToolStatus("Tool bags: unexpected response format");
			console.error("fetchTools failed: expected {bags: [...]}, got:", badResp);
			return;
		}
		const bags = /** @type {Array<JDToolBag>} */ (data.bags);
		toolBags.length = 0;
		for (const bag of bags) {
			toolBags.push(bag);
		}
		JD.state.enabledTools = toolBags.flatMap((bag) =>
			bag.tools.map((t) => t.name),
		);
		updateToolToggles();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showToolStatus(`Tool bags: ${msg}`);
		console.error("fetchTools failed:", err);
	}
}

function updateToolToggles() {
	const container = /** @type {HTMLDivElement | null} */ (
		document.getElementById("tool-toggles")
	);
	if (!container) return;
	container.innerHTML = "";
	for (const bag of toolBags) {
		const names = bag.tools.map((t) => t.name);
		const label = document.createElement("label");
		label.className = "tool-bag-toggle";
		label.title = `${bag.description}\n\nTools: ${names.join(", ")}`;

		const cb = document.createElement("input");
		cb.type = "checkbox";
		cb.checked = names.every((n) => JD.state.enabledTools.includes(n));
		cb.onchange = () => handleToolBagToggle(bag.name, cb.checked);
		label.appendChild(cb);
		label.appendChild(document.createTextNode(` ${bag.name}`));

		container.appendChild(label);
	}
}

/**
 * @param {string} bagName — the toggled bag's name.
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleToolBagToggle(bagName, enabled) {
	const bag = toolBags.find((b) => b.name === bagName);
	if (!bag) {
		throw new Error(`handleToolBagToggle: unknown bag "${bagName}"`);
	}
	const set = new Set(JD.state.enabledTools);
	for (const t of bag.tools) {
		if (enabled) {
			set.add(t.name);
		} else {
			set.delete(t.name);
		}
	}
	JD.state.enabledTools = toolBags
		.flatMap((b) => b.tools.map((t) => t.name))
		.filter((n) => set.has(n));
	// A bag toggle re-renders the Insights view while it's visible (its
	// launcher gate re-reads the enabled set).
	if (getActiveViewId() === "insights-view") {
		renderInsightsView();
	}
}

function updateReasoningToggle() {
	const cb = /** @type {HTMLInputElement | null} */ (
		document.getElementById("reasoning-toggle")
	);
	if (!cb) return;
	cb.checked = JD.state.generateReasoning;
	cb.onchange = () => handleReasoningToggle(cb.checked);
}

/**
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleReasoningToggle(enabled) {
	JD.state.generateReasoning = enabled;
}

function updateCacheTtlSelect() {
	const sel = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("cache-ttl-select")
	);
	if (!sel) return;
	sel.value = JD.state.cacheTtl;
	sel.onchange = () =>
		handleCacheTtlChange(/** @type {JDCacheTtl} */ (sel.value));
}

/**
 * @param {JDCacheTtl} value — the select's new value.
 */
function handleCacheTtlChange(value) {
	JD.state.cacheTtl = value;
}

function updateDeveloperModeToggle() {
	const cb = /** @type {HTMLInputElement | null} */ (
		document.getElementById("developer-mode")
	);
	if (!cb) return;
	cb.checked = JD.state.developerMode;
	cb.onchange = () => handleDeveloperModeToggle(cb.checked);
}

/**
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleDeveloperModeToggle(enabled) {
	JD.state.developerMode = enabled;
	buildTree();
	renderTree();
	syncValidateButton();
	syncDataExplorerButton();
	syncCacheTtlArea();
}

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

function syncDataExplorerButton() {
	dataExplorerBtn.hidden = !JD.state.developerMode;
}

function syncCacheTtlArea() {
	const area = /** @type {HTMLElement | null} */ (
		document.getElementById("cache-ttl-area")
	);
	if (!area) return;
	area.hidden = !JD.state.developerMode;
}

/**
 * @param {string} text
 */
function showToolStatus(text) {
	const el = document.getElementById("tool-status");
	if (el) el.innerText = text;
}

/**
 * The multi branch ignores the model-availability param — a continue needs no
 * model client-side. Re-evaluated at every generation's start and finally —
 * so a late-finishing generation can never re-enable the button while the
 * newly-open conversation is itself in flight.
 * @param {boolean} enabled — model availability.
 */
function setSendEnabled(enabled) {
	// Refresh the card action-button chrome (mirrors the open conversation's
	// busy state) unconditionally, before any early return: this is the
	// central re-evaluation point; no-op if the pane isn't rendered.
	window.refreshCardActionChrome();
	if (window.isOpenConversationGenerating()) {
		sendBtn.innerText = "Stop";
		sendBtn.disabled = false;
		return;
	}
	if (window.isMultiInputBarActive()) {
		sendBtn.innerText = "Send";
		sendBtn.disabled = !window.isMultiInputBarReady();
		return;
	}
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const inFlight =
		convIdInput !== null && JD.state.inflightOps[convIdInput.value] === true;
	sendBtn.innerText = "Send";
	sendBtn.disabled = !enabled || inFlight;
}
window.setSendEnabled = setSendEnabled;

async function handleSendMessage() {
	const text = messageInput.value.trim();
	if (!text) return;

	// An empty model_id is a 400 when the POST creates the conversation —
	// bail before the request.
	if (models.length === 0) {
		showTransientError("No models available — check your provider config.");
		return;
	}

	// No separate "Sending..." state: the in-flight bit + setSendEnabled at
	// start morphs the button to Stop, whose click stops the run. The field
	// itself clears ONLY on the DB-confirmation U-node (sendMessage's relay),
	// never here.
	try {
		await sendMessage(text);
	} finally {
		// Re-evaluate the send gate against the conversation open NOW, not the
		// one this send started in (this finally may land after a navigation).
		setSendEnabled(models.length > 0);
	}
}

/**
 * The Send button's mode-aware action: stop (while the open conversation is
 * generating), the multi bar's batched continue (while the bar is active), or
 * a chat send. Shared by the button click AND the Enter key — Enter must route
 * here too, or a server-owned in-flight generation (e.g. reload-resume) would
 * be met with a chat POST instead of a stop. Label + enabled synced by
 * setSendEnabled.
 */
function handleSendOrStop() {
	if (window.isOpenConversationGenerating()) {
		const openId = /** @type {HTMLInputElement | null} */ (
			document.getElementById("current-conversation-id")
		);
		if (openId?.value) window.stopGeneration(openId.value);
		return;
	}
	if (window.isMultiInputBarActive()) {
		window.submitMultiInputBar();
		return;
	}
	handleSendMessage();
}

/**
 * @param {KeyboardEvent} e
 */
function handleKeyDown(e) {
	if (e.key === "Enter" && !e.shiftKey) {
		e.preventDefault();
		handleSendOrStop();
	}
	// Shift+Enter falls through: the textarea inserts the newline itself.
}

/**
 * The single write channel for the composer field: set the value. The
 * field's box resizes itself natively (chat.css `field-sizing: content`
 * with pinned line metrics), so a programmatic edit grows and shrinks the
 * field exactly like a user keystroke (the U-node clear, the Insights
 * prefill) with no JS height call.
 * @param {string} value
 */
function setMessageInputValue(value) {
	messageInput.value = value;
}
window.setMessageInputValue = setMessageInputValue;

async function init() {
	await checkConnectivity();
	await fetchModels();
	await fetchTools();
	updateReasoningToggle();
	updateCacheTtlSelect();
	updateDeveloperModeToggle();
	syncValidateButton();
	syncDataExplorerButton();
	syncCacheTtlArea();
	await fetchConversations();

	// Not awaited: the first poll, the timer arm, and the (conditional)
	// attach all run in the background — none of it blocks init.
	window.discoverActiveGenerations();

	await window.fetchApplications();

	setOnConversationSelected(showConversation);

	toggleSidebarBtn.onclick = toggleSidebar;
	newConvBtn.onclick = createNewConversation;
	backgroundBtn.onclick = () => switchView("background");
	insightsBtn.onclick = () => switchView("insights");
	dataExplorerBtn.onclick = () => switchView("data-explorer");
	appsBtn.onclick = () => switchView("applications");
	saveBackgroundBtn.onclick = saveBackground;
	sendBtn.onclick = handleSendOrStop;
	messageInput.onkeydown = handleKeyDown;
	window.addEventListener("pagehide", () => {
		window.flushViewOnPagehide();
	});

	switchView("applications");
}

function resetConversationState() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	const headerInfo = document.getElementById("header-info");

	if (convIdInput) convIdInput.value = "";
	if (modelIdInput) modelIdInput.value = "";

	for (const key in JD.state.messageById) {
		delete JD.state.messageById[key];
	}
	JD.state.activePath.length = 0;
	JD.state.childrenByParent.clear();
	JD.state.bvcv = {};
	JD.state.justSeenNodeIds = [];
	cancelViewFlush();
	// The attached relay stream follows the viewport (at most the open
	// conversation's); on reset there's no open conversation, so detach it —
	// the generation continues server-side (detach is not a stop).
	// Idempotent no-op when none is attached.
	window.detachActiveStream();
	// Clear the multi bar + restore #message-input (conversation-scoped UI;
	// follows the viewport like the stream). Idempotent.
	window.hideMultiInputBar();
	JD.state.staleChildren = {};

	setSendEnabled(models.length > 0);

	if (headerInfo) headerInfo.innerText = "New Conversation";
	updateConversationModelDisplay("");

	JD.state.currentConversationApplicationIds = [];
	const jobDisplay = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (jobDisplay) {
		jobDisplay.innerHTML = "";
		jobDisplay.title = "";
	}

	const messagesEl = document.getElementById("messages");
	if (messagesEl) messagesEl.innerHTML = "";
}
window.resetConversationState = resetConversationState;

/**
 * Unselect the current conversation: reset state, switch to the conversation
 * view, refresh the sidebar.
 */
function createNewConversation() {
	resetConversationState();

	// A "New Chat" is a chat — clear any pending insight kind (the Insights
	// launcher sets it again AFTER calling this, so the launcher still wins).
	JD.state.pendingConversationKind = undefined;

	switchView("conversation");

	window.fetchConversations();
}
window.createNewConversation = createNewConversation;

(async () => {
	await init();
})();
