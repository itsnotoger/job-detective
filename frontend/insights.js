/// <reference path="./global.d.ts" />
/**
 * Insights + Data explorer views. Window globals (file:// constraint —
 * no ES modules).
 */

/**
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

/**
 * The wizard's static example insight questions: natural language, not raw
 * SQL — the query_sql tool translates each into a read-only query.
 */
const INSIGHT_EXAMPLE_QUESTIONS = [
	"How many applications am I tracking, and what stage is each at?",
	"Which applications have I touched most recently?",
	"What's the distribution of my scores across applications?",
];

/**
 * Render the Insights view (launcher + wizard + the client-side list of
 * insight conversations). The launcher gate re-reads
 * `JD.state.enabledTools` at render because app.js re-invokes this render
 * after every bag toggle while the view is visible.
 */
function renderInsightsView() {
	const bagEnabled = JD.state.enabledTools.includes("query_sql");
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
					window.showConversation(conv.id, conv.model_id || "");
				};
				listEl.appendChild(li);
			}
		}
	}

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
 * Launcher: start a new INSIGHT conversation. Marks the PENDING kind
 * 'insight' so the first chat POST — which actually creates the conversation
 * — is tagged kind: 'insight' (consumed by that creation). Set AFTER
 * createNewConversation, which clears any prior pending kind.
 */
function createInsightConversation() {
	window.createNewConversation();
	JD.state.pendingConversationKind = "insight";
}

/**
 * @param {string} question — the example question to prefill.
 */
function createInsightConversationWithExample(question) {
	createInsightConversation();
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("message-input")
	);
	if (input) {
		window.setMessageInputValue(question);
		input.focus();
	}
}

// The results table renders through the shared buildDataTable; the 1000-row
// cap banner stays view-local (the /query response carries `truncated` but
// no total for the banner's "showing N of M").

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
 * exact reason — surfaced verbatim.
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
		const response = await jdFetch(api("/query"), {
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

const insightsNewBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("insights-new-btn")
);
if (insightsNewBtn) insightsNewBtn.onclick = createInsightConversation;

const dataExplorerRunBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("data-explorer-run-btn")
);
if (dataExplorerRunBtn) dataExplorerRunBtn.onclick = handleDataExplorerRun;

window.renderInsightsView = renderInsightsView;
window.createInsightConversation = createInsightConversation;
window.createInsightConversationWithExample =
	createInsightConversationWithExample;
window.renderDataExplorerView = renderDataExplorerView;
window.handleDataExplorerRun = handleDataExplorerRun;
