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

const { models, toolBags } = JD.state;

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
/**
 * Switch the active view in the main pane. Views are `.view` sections in
 * `#main-pane`; only `.active` is shown. The stateful views (background,
 * insights, data-explorer) re-render their held state when shown — a completed
 * result stays, a pending request keeps spinning, and the in-flight request is
 * NEVER cancelled on switch (the promise resolves and updates its state slot).
 * @param {"conversation" | "applications" | "background" | "insights" | "data-explorer"} viewId
 */
function switchView(viewId) {
	const views = document.querySelectorAll("#main-pane .view");
	for (const v of views) {
		v.classList.toggle("active", v.id === `${viewId}-view`);
	}
	// Load the background on demand when its page is shown, then render the
	// page (main/questions panes + derive/draft overlay) from its held state
	// (0048 inc 2 D7: the user background page hosts the questions subpage; the
	// derive draft is in-memory only — persisted only by an explicit Save).
	// 0109 D1: re-showing a VISIBLE questions subpage is a fresh open — run the
	// open path (reset slot + render + fetch) instead of re-rendering stale
	// held state; the open path renders itself, so it replaces the plain render.
	if (viewId === "background") {
		loadBackground();
		if (JD.state.calibrationQuestions.visible) {
			window.openCalibrationQuestions();
		} else {
			window.renderBackgroundView();
		}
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
	// The calibration questions subpage (0036; 0048 inc 2 D7) is an in-view pane
	// of the background page (no view of its own) — it is entered via
	// openCalibrationQuestions() and rendered by renderBackgroundView.
}
window.switchView = switchView;

/**
 * The id of the currently active view section in the main pane (switchView
 * toggles `.active` on the `.view` sections, so at most one is active).
 * @returns {string} e.g. "insights-view" — "" when none is active (pre-init).
 */
function getActiveViewId() {
	const active = document.querySelector("#main-pane .view.active");
	return active ? /** @type {HTMLElement} */ (active).id : "";
}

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
 * Fetch the tool registry (GET /tools) and render the top-bar bag toggles.
 * The registry is provider-independent (the per-provider encoding happens
 * server-side in llm.rs). The response is the BAG TREE (plan 0047 D2):
 * `{"bags": [JDToolBag, ...]}`, parsed into `JD.state.toolBags`. On load,
 * `JD.state.enabledTools` is initialized to ALL flattened tool names
 * (default-on, plan 0047 D3). The checked subset is sent dense-in as `tools`
 * on every POST /.
 */
async function fetchTools() {
	try {
		const response = await fetch(api("/tools"));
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
		// Default-on (plan 0047 D3): every bag starts checked — enabledTools
		// initializes to all flattened (bag-tree) names.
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

/**
 * Render one checkbox row per bag in the top-bar toggle area (plan 0047 D4).
 * A bag row is checked iff ALL its members are enabled in
 * `JD.state.enabledTools` (partial state is unreachable — the bag toggle is
 * the sole writer of the enabled set). The row's `title` carries the bag's
 * description, a blank line, and the member list (`Tools: name, name, …`).
 */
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
 * Apply a top-bar bag toggle (plan 0047 D6): add/remove the bag's member
 * names, then rebuild `JD.state.enabledTools` in FLATTENED (bag-tree) order
 * (not checkbox order). The backend resolves the names order-preserving, so
 * a stable wire order keeps the prompt-cache key stable when an unrelated
 * bag is toggled.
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
	// 0089 D3: a bag toggle re-evaluates the Insights launcher gate — re-render
	// the Insights view while it is the visible one (its render is idempotent
	// and re-reads the enabled set, so the warning/buttons flip immediately).
	if (getActiveViewId() === "insights-view") {
		renderInsightsView();
	}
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
 *
 * 0112 item 5 (as amended by 0112 Increment 7): the toggle never DETACHES
 * the attached generation stream (it keeps running); renderTree's
 * clearMessages wipe may drop the in-pane "…", but the eager re-add was
 * removed — the ellipsis is sourced solely from relayed rows
 * (placeRelayedRow) and self-heals on the next relayed row. 0112 item 7:
 * dev mode off no longer redirects the
 * data-explorer view back to the conversation view — the user simply stays
 * put (the dev-only button is the only entry to it).
 * @param {boolean} enabled — the checkbox's new state.
 */
function handleDeveloperModeToggle(enabled) {
	JD.state.developerMode = enabled;
	buildTree();
	renderTree();
	syncValidateButton();
	syncDataExplorerButton();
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
 * Show the Data explorer button (insights page; moved from the sidebar in
 * 0112 item 7) only in developer mode (0089 D4): it is a power-user view,
 * gated like the Validate button (syncValidateButton) — but the button is
 * static markup, so it is hidden (attribute) rather than removed from the
 * DOM. Idempotent.
 */
function syncDataExplorerButton() {
	dataExplorerBtn.hidden = !JD.state.developerMode;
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
 * Authoritatively recompute the Send button's state (plan 0111 D2 + Inc 4
 * Send→Stop morph): while the OPEN conversation (the #current-conversation-id
 * input) has a generation in flight, the button IS the Stop button (always
 * enabled — there is a generation to stop; the click calls the explicit stop).
 * Plan 0115 multi-mode: while the multi input bar is active (the visible run
 * is paused on ask_calibration call(s)), it's the Send button — the ONE
 * global (batched) submit, enabled only when EVERY tab is answered (the
 * model-availability predicate does not apply — a continue needs no model
 * client-side). Otherwise it's the Send button, enabled iff a model is
 * available AND the open conversation is not in flight. Re-evaluated on model
 * changes, on navigation (showConversation), on every poll tick, and at every
 * generation's start and finally — so a late-finishing generation can never
 * re-enable the button while the newly-open conversation is itself in flight
 * (and a navigation onto a busy conversation morphs it to Stop).
 * @param {boolean} enabled — model availability.
 */
function setSendEnabled(enabled) {
	// Plan 0113 R0: the card write-button chrome (edit / delete / branch /
	// continue / "Branch here") mirrors the open conversation's busy state —
	// refreshed HERE, the central state re-evaluation point, before any early
	// return (a no-op when the pane is not rendered yet).
	window.refreshCardActionChrome();
	// Plan 0111 Inc 4: the Send→Stop morph. The open conversation's generation
	// is in flight (server active set OR this session's in-flight set) → Stop.
	if (window.isOpenConversationGenerating()) {
		sendBtn.innerText = "Stop";
		sendBtn.disabled = false;
		return;
	}
	// Plan 0115 multi-mode: the bar's ONE global (batched) submit — enabled
	// only when EVERY tab is answered.
	if (window.isMultiInputBarActive()) {
		sendBtn.innerText = "Send";
		sendBtn.disabled = !window.isMultiInputBarReady();
		return;
	}
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	// Plan 0126: the DISABLE reads the op-concurrency bit (ANY write op —
	// edit/delete included); the Stop morph above reads the generation bit.
	const inFlight =
		convIdInput !== null && JD.state.inflightOps[convIdInput.value] === true;
	sendBtn.innerText = "Send";
	sendBtn.disabled = !enabled || inFlight;
}
window.setSendEnabled = setSendEnabled;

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

	// The Send→Stop morph (plan 0111 Inc 4): sendMessage sets the open
	// conversation's in-flight bit and calls setSendEnabled at its start, which
	// morphs the button to "Stop" (always enabled) for the duration of the run
	// — no separate "Sending..." state. A click then stops the run (D5).
	try {
		const ok = await sendMessage(text);
		if (ok) {
			// Clear input only after confirmed success.
			messageInput.value = "";
		}
	} finally {
		// Always restore the button (respecting the no-models state AND the
		// in-flight state of the conversation that is OPEN now — plan 0111
		// D2: this finally may land after a navigation, so it re-evaluates
		// against the open conversation, never the one this send started in).
		// setSendEnabled re-morphs (back to "Send") when the open conversation
		// is no longer in flight.
		setSendEnabled(models.length > 0);
	}
}

/**
 * The Send button's mode-aware ACTION (plan 0111 Inc 4, Send→Stop morph):
 * while the OPEN conversation has a generation in flight (the button is
 * morphed to "Stop" — server-active set OR this session's in-flight set),
 * it STOPS that generation (the explicit stop, D5); while the multi input
 * bar is active (plan 0115 — the visible run is paused on ask_calibration
 * call(s)), it fires the ONE global (batched) continue submit (NOT a chat
 * send, NOT a stop — a paused run is not generating); otherwise it sends a
 * message. Shared by the button click AND the Enter key — Enter must go
 * through the same dispatch, or a server-owned in-flight generation (e.g.
 * after a reload-resume) would get a POSTed chat (a 409) instead of a stop.
 * The button's LABEL + enabled state are kept in sync by setSendEnabled.
 */
function handleSendOrStop() {
	if (window.isOpenConversationGenerating()) {
		const openId = /** @type {HTMLInputElement | null} */ (
			document.getElementById("current-conversation-id")
		);
		if (openId?.value) window.stopGeneration(openId.value);
		return;
	}
	// Plan 0115 multi-mode: the bar's ONE global (batched) submit.
	if (window.isMultiInputBarActive()) {
		window.submitMultiInputBar();
		return;
	}
	handleSendMessage();
}

/**
 * Handle keyboard input.
 * @param {KeyboardEvent} e
 */
function handleKeyDown(e) {
	if (e.key === "Enter" && !e.shiftKey) {
		e.preventDefault();
		// Same mode-aware dispatch as the button click (plan 0111 Inc 4):
		// Enter on a morphed "Stop" button stops the generation — it must
		// never bypass the stop branch.
		handleSendOrStop();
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
	// 0089 D4: same for the developer-mode-gated Data explorer entry (the
	// `hidden` attribute in the markup is only the pre-init default).
	syncDataExplorerButton();
	await fetchConversations();

	// Plan 0111 Inc 4 (D6/D7): boot discovery — the first `GET /generations`
	// (spinners for every active conversation) + the start of the continuous
	// status poll. At a cold boot no conversation is open, so the open-attach
	// is a no-op; opening a conversation later attaches via showConversation.
	// Not awaited: it runs the first poll, arms the poll timer, and (only if a
	// conversation were open AND active) attaches — none of which blocks init.
	window.discoverActiveGenerations();

	// Applications (0035): load the job cache up front — it feeds the
	// conversation header's member chips.
	await window.fetchApplications();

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
	saveBackgroundBtn.onclick = saveBackground;
	// Plan 0111 Inc 4 (Send→Stop morph): the mode-aware dispatch — while the
	// open conversation has a generation in flight the click STOPS it (the
	// explicit stop, D5); otherwise it sends a message. Shared with the Enter
	// key (handleKeyDown → handleSendOrStop).
	sendBtn.onclick = handleSendOrStop;
	messageInput.onkeydown = handleKeyDown;
	// Plan 0124 Inc 2 (pagehide): durably flush the pending navigation view
	// on page hide/unload (the last ◀/▶ change would otherwise die with the
	// debounced timer — reopening would land on the previous view).
	window.addEventListener("pagehide", () => {
		window.flushViewOnPagehide();
	});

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
	// Plan 0124 Inc 2 (S3): a fresh conversation has no just-revealed nodes.
	JD.state.justSeenNodeIds = [];
	// No conversation open → nothing to persist; drop any pending navigation
	// flush (and invalidate in-flight ones) and clear the prior view's
	// stale-child state (per-view session state).
	cancelViewFlush();
	// Plan 0111 Inc 4 (D7): the attached relay stream FOLLOWS THE VIEWPORT —
	// at most one, always the open conversation's. A reset means no
	// conversation is open, so the stream must not outlive the viewport
	// (idempotent: a no-op when none is attached; the generation itself
	// continues server-side, D6).
	window.detachActiveStream();
	// Plan 0115 defect #9: the multi input bar FOLLOWS THE VIEWPORT (exactly
	// like the attached relay stream above) — at most one, always the open
	// conversation's. A reset means no conversation is open, so the bar must not
	// outlive the viewport: clear it and restore `#message-input` (idempotent: a
	// no-op when none is showing). The send button's chat-mode state is handled
	// by setSendEnabled below; the bar's own submit gate no longer applies once
	// it is cleared.
	window.hideMultiInputBar();
	JD.state.staleChildren = {};

	// Plan 0111 D2: a "New Chat" is a navigation — re-evaluate the send gate
	// against the now-empty open conversation, so the button is not left
	// disabled by the previous conversation's in-flight state.
	setSendEnabled(models.length > 0);

	if (headerInfo) headerInfo.innerText = "New Conversation";
	// No conversation open → no per-conversation model to show.
	updateConversationModelDisplay("");

	// No conversation open → no linked jobs (0044 m2m / 0045 membership):
	// clear the header's member chips.
	JD.state.currentConversationApplicationIds = [];
	const jobDisplay = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (jobDisplay) {
		jobDisplay.innerHTML = "";
		jobDisplay.title = "";
	}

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

	// A "New Chat" is a chat — clear any pending insight kind (the Insights
	// launcher sets it again AFTER calling this, so the launcher still wins).
	JD.state.pendingConversationKind = undefined;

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
