/// <reference path="./global.d.ts" />
/**
 * Insights + Data explorer views. Window globals (file:// constraint —
 * no ES modules).
 *
 * Insights (0046 D4): repurposed from the retired stateless /analyze prompt
 * form into a launcher + a historical list of insight conversations + an
 * example-question wizard. An insight conversation is a REGULAR conversation
 * with the execute_sql tool on (kind: 'insight') — the launcher starts one
 * (marking the pending kind so its creation POST is tagged) and the list opens
 * them in chat via the existing open-conversation path. No per-view request
 * slot: the list is a client-side filter of the shared conversation list
 * (JD.state.conversations), and the launcher/wizard are stateless actions.
 *
 * Data explorer (0034): a stateless POST /query form, developer-mode-gated in
 * the chrome (0089 D4 — the sidebar entry is hidden outside developer mode;
 * the POST /query flow itself is unchanged). Its request lifecycle is held in
 * a per-view slot in JD.state so a view switch never loses state: a completed
 * result stays, a pending request keeps spinning, and the in-flight request
 * is NEVER cancelled on switch (no fetch abort — the promise resolves and
 * updates the slot, and the view re-renders from it when shown).
 */

/**
 * Escape HTML to prevent XSS when rendering user-supplied conversation titles.
 * Local copy — mirrors utils.js/sidebar.js for view isolation (the window
 * export is not typed in the ambient program).
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

// --- Insights (0046 D4: launcher + list + wizard) ---

/**
 * The wizard's static example insight questions (natural language, not raw SQL
 * — the model translates each into a read-only query via execute_sql). Picking
 * one starts a new insight conversation with the question PREFILLED in the
 * composer, not auto-sent (the user may edit before sending).
 */
const INSIGHT_EXAMPLE_QUESTIONS = [
	"How many applications am I tracking, and what stage is each at?",
	"Which applications have I touched most recently?",
	"What's the distribution of my scores across applications?",
];

/**
 * Render the Insights view: the launcher, the wizard (static example
 * questions), and the list of insight conversations (a client-side filter of
 * the shared conversation list on kind === 'insight'). Idempotent: safe to call
 * on every view switch. Clicking a list item opens it in chat via the existing
 * open-conversation path (showConversation).
 *
 * Launcher gate (0089 D3): re-evaluates `JD.state.enabledTools` at render
 * time — when the Insights bag (`execute_sql`) is not enabled, the fat
 * warning shows and the launcher + wizard example buttons are disabled
 * (starting a new insight conversation without the tool is the 0046
 * hallucination flow). Existing insight conversations in the list stay
 * openable — they are just conversations. app.js re-invokes this render after
 * every bag toggle while the Insights view is visible.
 */
function renderInsightsView() {
	// Launcher gate (0089 D3): the enabled set is re-read at render time, so a
	// bag toggle that re-renders this view immediately flips the gate.
	const bagEnabled = JD.state.enabledTools.includes("execute_sql");
	const warningEl = /** @type {HTMLElement | null} */ (
		document.getElementById("insights-bag-off-warning")
	);
	if (warningEl) warningEl.hidden = bagEnabled;
	const newBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("insights-new-btn")
	);
	if (newBtn) newBtn.disabled = !bagEnabled;

	const listEl = /** @type {HTMLUListElement | null} */ (
		document.getElementById("insights-conv-list")
	);
	const wizardEl = /** @type {HTMLElement | null} */ (
		document.getElementById("insights-wizard")
	);

	// List: the insight conversations, filtered client-side from the shared
	// conversation list (no new endpoint — plan 0046 D4).
	if (listEl) {
		listEl.innerHTML = "";
		const insights = JD.state.conversations.filter((c) => c.kind === "insight");
		if (insights.length === 0) {
			const li = document.createElement("li");
			li.className = "empty";
			li.innerText = "No insight conversations yet";
			listEl.appendChild(li);
		} else {
			for (const conv of insights) {
				const li = document.createElement("li");
				const title = conv.title?.trim() ? conv.title : "Untitled";
				li.innerHTML = `<span class="conv-title">${escapeHtml(title)}</span>`;
				li.title = title;
				li.dataset.convId = conv.id;
				li.onclick = () => {
					// Open in chat via the existing open-conversation path.
					window.showConversation(conv.id, conv.model_id || "");
				};
				listEl.appendChild(li);
			}
		}
	}

	// Wizard: one button per static example question. Picking one starts a new
	// insight conversation with the question prefilled in the composer.
	// Disabled with the launcher while the Insights bag is off (0089 D3).
	if (wizardEl) {
		wizardEl.innerHTML = "";
		for (const question of INSIGHT_EXAMPLE_QUESTIONS) {
			const btn = document.createElement("button");
			btn.className = "insights-example-btn";
			btn.type = "button";
			btn.innerText = question;
			btn.disabled = !bagEnabled;
			btn.title =
				"Start a new insight conversation with this question prefilled";
			btn.onclick = () => {
				createInsightConversationWithExample(question);
			};
			wizardEl.appendChild(btn);
		}
	}
}

/**
 * Launcher: start a new INSIGHT conversation. Resets to a fresh conversation
 * (the "New Chat" flow) and marks the PENDING kind as 'insight' so the first
 * chat POST — which is what actually creates the conversation — is tagged
 * kind: 'insight'. The pending kind is consumed (cleared) by that creation.
 */
function createInsightConversation() {
	// Start a fresh conversation first (createNewConversation clears any prior
	// pending kind — a "New Chat" is a chat), then mark this one as an insight.
	window.createNewConversation();
	JD.state.pendingConversationKind = "insight";
}

/**
 * Wizard: start a new insight conversation (same as the launcher) with the
 * example question PREFILLED in the composer — not auto-sent, so the user may
 * edit it before sending.
 * @param {string} question — the example question to prefill.
 */
function createInsightConversationWithExample(question) {
	createInsightConversation();
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById("message-input")
	);
	if (input) {
		input.value = question;
		input.focus();
	}
}

// --- Data explorer (POST /query) ---
// The results table renders through the shared renderer (table.js, 0046
// D7) — the app's only table renderer; the 1000-row cap banner stays a
// view-local element (the /query response carries `truncated`, no total).

/**
 * Render the Data explorer view from its held state slot (JD.state.dataExplorer).
 * Idempotent. Shows the pending indicator, the truncation banner (never hidden
 * when the cap bites), the error slot, and the results table, and drives the
 * Run button.
 */
function renderDataExplorerView() {
	const slot = JD.state.dataExplorer;

	const pendingEl = /** @type {HTMLElement | null} */ (
		document.getElementById("data-explorer-pending")
	);
	const truncatedEl = /** @type {HTMLElement | null} */ (
		document.getElementById("data-explorer-truncated")
	);
	const errorEl = /** @type {HTMLElement | null} */ (
		document.getElementById("data-explorer-error")
	);
	const resultsEl = /** @type {HTMLElement | null} */ (
		document.getElementById("data-explorer-results")
	);
	const runBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("data-explorer-run-btn")
	);

	const isDone = slot.status === "done";

	if (pendingEl) pendingEl.hidden = slot.status !== "pending";
	if (truncatedEl) truncatedEl.hidden = !(isDone && slot.truncated);
	if (errorEl) {
		errorEl.hidden = slot.status !== "error";
		if (slot.status === "error") errorEl.innerText = slot.error;
	}
	if (resultsEl) {
		resultsEl.hidden = !isDone;
		if (isDone) {
			resultsEl.innerHTML = "";
			resultsEl.appendChild(buildDataTable(slot.rows));
		}
	}
	if (runBtn) runBtn.disabled = slot.status === "pending";
}

/**
 * Run the Data explorer query via POST /query {query}. Guard rejections
 * (non-SELECT, out-of-scope table, multi-statement) come back 400 with the
 * exact reason — surfaced verbatim. Never cancelled on view switch.
 */
async function handleDataExplorerRun() {
	const slot = JD.state.dataExplorer;
	if (slot.status === "pending") return;

	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("data-explorer-query")
	);
	const query = textarea ? textarea.value.trim() : "";
	if (!query) {
		slot.status = "error";
		slot.error = "Empty query — type a SELECT statement.";
		renderDataExplorerView();
		return;
	}

	slot.status = "pending";
	slot.rows = [];
	slot.truncated = false;
	slot.error = "";
	slot.query = query;
	renderDataExplorerView();

	try {
		const response = await fetch(api("/query"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ query }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.status = "error";
			slot.error = `query failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDQueryResponse} */ (await response.json());
			if (!Array.isArray(data.data)) {
				// No fallback / no obfuscation: surface the raw unexpected shape.
				slot.status = "error";
				slot.error = `query returned an unexpected shape (no data array): ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				slot.status = "done";
				slot.rows = data.data;
				slot.truncated = Boolean(data.truncated);
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.status = "error";
		slot.error = `query failed: ${msg}`;
	}
	renderDataExplorerView();
}

// --- Wiring (view-internal buttons; defer scripts run after the DOM is
// parsed, so these elements exist). The sidebar nav buttons are wired in
// app.js, and the wizard's example buttons are wired in renderInsightsView. ---

const insightsNewBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("insights-new-btn")
);
if (insightsNewBtn) insightsNewBtn.onclick = createInsightConversation;

const dataExplorerRunBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("data-explorer-run-btn")
);
if (dataExplorerRunBtn) dataExplorerRunBtn.onclick = handleDataExplorerRun;

// --- Window globals (file:// pattern: no ES modules) ---
window.renderInsightsView = renderInsightsView;
window.createInsightConversation = createInsightConversation;
window.createInsightConversationWithExample =
	createInsightConversationWithExample;
window.renderDataExplorerView = renderDataExplorerView;
window.handleDataExplorerRun = handleDataExplorerRun;
