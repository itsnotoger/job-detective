/// <reference path="./global.d.ts" />

/**
 * Model-scoping contract: the top-bar selector is the DEFAULT model for new
 * conversations and stateless flows; an open conversation's model is locked at
 * creation and never re-pointed.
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
 * One-time health ping of GET /. Never throws: every failure mode resolves
 * { ok: false, detail } carrying the raw error text (project policy: no
 * obfuscation). The detail is what the connection gate (gate.js) shows
 * verbatim; the chip wording is unchanged.
 * @returns {Promise<JDConnectivityResult>}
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
			return {
				ok: false,
				detail: `GET ${api("/")} — HTTP ${response.status}: ${errMsg}`,
			};
		}
		const data = /** @type {{ status: string, provider: string }} */ (
			await response.json()
		);
		if (data.status !== "ok") {
			setConnectivity("err", `backend unhealthy: ${JSON.stringify(data)}`);
			return {
				ok: false,
				detail: `GET ${api("/")} — backend unhealthy: ${JSON.stringify(data)}`,
			};
		}
		setConnectivity("ok", `Connected (${data.provider})`);
		return { ok: true, provider: data.provider };
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		setConnectivity("err", `backend unreachable (${msg})`);
		return { ok: false, detail: `GET ${api("/")} — ${msg}` };
	}
}
window.checkConnectivity = checkConnectivity;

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
 * A late-finishing generation can never re-enable the button while the
 * newly-open conversation is itself in flight.
 * @param {boolean} enabled — model availability.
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
		/* The landing retires the moment the send dispatches, not when the
		   reply lands: the user watches the provisional ellipsis in the
		   regular chat view. */
		const ok = await sendMessage(text, () => window.retireOnboardingLanding());
		return ok;
	} finally {
		setSendEnabled(models.length > 0);
	}
}

/**
 * Plan 0152: send path for the onboarding landing's SEND buttons and the
 * job-posting sheet. Mirrors handleSendMessage's models guard; the landing
 * retires as soon as the send dispatches.
 * @param {string} text message text to send
 * @returns {Promise<boolean>} true only when the send fully succeeded
 */
async function sendOnboardingMessage(text) {
	if (models.length === 0) {
		showTransientError("No models available — check your provider config.");
		return false;
	}
	try {
		return await sendMessage(text, () => window.retireOnboardingLanding());
	} finally {
		setSendEnabled(models.length > 0);
	}
}
window.sendOnboardingMessage = sendOnboardingMessage;

/**
 * Enter must route here too, or a server-owned in-flight generation would be
 * met with a chat POST instead of a stop.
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
}

/**
 * @param {string} value
 */
function setMessageInputValue(value) {
	messageInput.value = value;
}
window.setMessageInputValue = setMessageInputValue;

async function init() {
	// Plan 0159 State A: setup never ran (.jd-config.js absent/incomplete).
	// Static gate; init stops here - zero network calls (the port is unknown
	// until the config exists), recovery is the gate's Reload button.
	if (window.__JD_SETUP_MISSING__) {
		window.mountConnectionGate("setup-missing");
		return;
	}
	// Plan 0159 State B: the one-time health ping failed, so the backend is
	// confirmed unreachable. The gate mounts on confirmed failure only (never
	// as an initial-check flash), polls every 2s, and lifts itself; init
	// resumes below the await. The healthy path is unchanged: no gate, no new
	// timers, no added latency.
	const health = await checkConnectivity();
	if (!health.ok) {
		await window.mountConnectionGate("backend-down", health.detail);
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
		// Plan 0152 first-run gate: the conversations fetch SUCCEEDED and the
		// list is genuinely empty, so the onboarding landing takes over the
		// new-chat surface. Any conversation retires it. A failed fetch must
		// NOT look like a first run (false redirect), hence the boolean.
		switchView("conversation");
		window.mountOnboardingLanding();
	} else {
		switchView("applications");
	}
}

function resetConversationState() {
	// Every fresh new chat (New Chat button, job-link chat, post-delete reset)
	// starts scene-free; the badge is the only path that re-mounts it, and only
	// by explicitly calling mountOnboardingLanding after this reset.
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
	// detach is not a stop: aborts the relay fetch only; stopGeneration POSTs the stop.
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
}
window.resetConversationState = resetConversationState;

function createNewConversation() {
	resetConversationState();

	JD.state.pendingConversationKind = undefined;

	switchView("conversation");

	window.fetchConversations();
}
window.createNewConversation = createNewConversation;

(async () => {
	await init();
})();
