/// <reference path="./global.d.ts" />

/**
 * Model-scoping contract: the top-bar selector is the DEFAULT model for new
 * conversations and stateless flows (the one instance: background.js
 * getCalibrationModelId). An open conversation's model is locked at creation
 * and never re-pointed - enforced backend-side, chat.rs ignores
 * payload.model_id for existing conversations.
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

function getActiveViewId() {
	const active = document.querySelector("#main-pane .view.active");
	return active ? /** @type {HTMLElement} */ (active).id : "";
}

/**
 * @param {"checking" | "ok" | "err"} status
 * @param {string} detail - human-readable status text.
 * @param {string} tooltip
 */
function setConnectivity(status, detail, tooltip) {
	const el = /** @type {HTMLElement | null} */ (
		document.getElementById("connectivity-status")
	);
	const text = document.getElementById("connectivity-text");
	if (!el || !text) return;
	el.classList.remove("checking", "ok", "err");
	el.classList.add(status);
	el.title = tooltip;
	text.textContent = detail;
}
window.setConnectivity = setConnectivity;

/**
 * @returns {Promise<JDConnectivityResult>}
 */
async function checkConnectivity() {
	setConnectivity("checking", "Checking…", "");
	try {
		const response = await jdFetch(api("/"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			const detail = `backend unreachable (HTTP ${response.status}: ${errMsg})`;
			setConnectivity("err", detail, detail);
			return {
				ok: false,
				detail: `GET ${api("/")} — HTTP ${response.status}: ${errMsg}`,
			};
		}
		const data = /** @type {{ status: string, provider: string }} */ (
			await response.json()
		);
		if (data.status !== "ok") {
			const detail = `backend unhealthy: ${JSON.stringify(data)}`;
			setConnectivity("err", detail, detail);
			return {
				ok: false,
				detail: `GET ${api("/")} — backend unhealthy: ${JSON.stringify(data)}`,
			};
		}
		setConnectivity("ok", `Connected (${data.provider})`, JSON.stringify(data));
		return { ok: true, provider: data.provider };
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		const detail = `backend unreachable (${msg})`;
		setConnectivity("err", detail, detail);
		return { ok: false, detail: `GET ${api("/")} — ${msg}` };
	}
}
window.checkConnectivity = checkConnectivity;

// Chip stays backend-only by design; the gate shows provider detail verbatim.
/** @returns {Promise<JDProviderProbeResult>} */
async function checkProviderConnectivity() {
	try {
		const response = await jdFetch(api("/models"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			return {
				ok: false,
				detail: `GET ${api("/models")} — HTTP ${response.status}: ${errMsg}`,
			};
		}
		return { ok: true };
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		return { ok: false, detail: `GET ${api("/models")} — ${msg}` };
	}
}
window.checkProviderConnectivity = checkProviderConnectivity;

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
		JD.state.enabledTools = toolBags
			.filter((bag) => !bag.default_off)
			.flatMap((bag) => bag.tools.map((t) => t.name));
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
	const forcedBags = forcedBagsForViewedKind();
	/** @type {Map<string, HTMLElement>} */
	const existing = new Map();
	for (const child of [...container.children]) {
		const el = /** @type {HTMLElement} */ (child);
		const name = el.dataset.bagName;
		if (name !== undefined) existing.set(name, el);
	}
	for (const bag of toolBags) {
		const names = bag.tools.map((t) => t.name);
		const forced = forcedBags.includes(bag.name);
		let label = existing.get(bag.name);
		if (!label) {
			label = document.createElement("label");
			label.className = "tool-bag-toggle";
			label.dataset.bagName = bag.name;
			const cb = document.createElement("input");
			cb.type = "checkbox";
			cb.onchange = () => handleToolBagToggle(bag.name, cb.checked);
			label.appendChild(cb);
			label.appendChild(document.createTextNode(` ${bag.name}`));
			container.appendChild(label);
		}
		existing.delete(bag.name);
		const cb = /** @type {HTMLInputElement} */ (label.querySelector("input"));
		// Forced bags render checked + disabled: a disabled checkbox cannot
		// fire handleToolBagToggle, keeping the UI in sync with the wire payload.
		cb.checked =
			forced || names.every((n) => JD.state.enabledTools.includes(n));
		cb.disabled = forced;
		const forcedNote = forced
			? "\n\nrequired tool for this conversation kind"
			: "";
		label.title = `${bag.description}\n\nTools: ${names.join(", ")}${forcedNote}`;
	}
	for (const stale of existing.values()) stale.remove();
}
window.updateToolToggles = updateToolToggles;

/**
 * @param {string} bagName - the toggled bag's name.
 * @param {boolean} enabled - the checkbox's new state.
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
 * @param {boolean} enabled - the checkbox's new state.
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
 * @param {JDCacheTtl} value - the select's new value.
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
 * @param {boolean} enabled - the checkbox's new state.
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
 * @param {boolean} enabled
 */
function setSendEnabled(enabled) {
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

	if (models.length === 0) {
		showTransientError("No models available — check your provider config.");
		return;
	}

	try {
		const ok = await sendMessage(text, () => window.retireOnboardingLanding());
		return ok;
	} finally {
		setSendEnabled(models.length > 0);
	}
}

/**
 * @param {string} text
 * @returns {Promise<boolean>}
 */
async function sendOnboardingMessage(text) {
	if (models.length === 0) {
		showTransientError("No models available — check your provider config.");
		return false;
	}
	JD.state.pendingConversationKind = "onboarding";
	try {
		return await sendMessage(text, () => window.retireOnboardingLanding());
	} finally {
		setSendEnabled(models.length > 0);
	}
}
window.sendOnboardingMessage = sendOnboardingMessage;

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
}

/**
 * @param {string} value
 */
function setMessageInputValue(value) {
	messageInput.value = value;
}
window.setMessageInputValue = setMessageInputValue;

async function init() {
	if (window.__JD_SETUP_MISSING__) {
		window.mountConnectionGate("setup-missing");
		return;
	}
	const health = await checkConnectivity();
	if (!health.ok) {
		await window.mountConnectionGate("backend-down", health.detail);
	}
	const provider = await checkProviderConnectivity();
	if (!provider.ok) {
		await window.mountConnectionGate("provider-unreachable", provider.detail);
	}
	await fetchModels();
	await fetchTools();
	updateReasoningToggle();
	updateCacheTtlSelect();
	updateDeveloperModeToggle();
	syncValidateButton();
	syncDataExplorerButton();
	syncCacheTtlArea();
	const conversationsOk = await fetchConversations();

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

	if (conversationsOk && JD.state.conversations.length === 0) {
		switchView("conversation");
		window.mountOnboardingLanding();
	} else {
		switchView("applications");
	}
}

function resetConversationState() {
	window.retireOnboardingLanding();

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
	window.detachActiveStream();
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

	updateToolToggles();
}
window.resetConversationState = resetConversationState;

function createNewConversation() {
	resetConversationState();

	JD.state.pendingConversationKind = undefined;

	updateToolToggles();

	switchView("conversation");

	window.fetchConversations();
}
window.createNewConversation = createNewConversation;

(async () => {
	await init();
})();
