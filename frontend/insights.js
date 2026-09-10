/// <reference path="./global.d.ts" />
/**
 * Insights + Data explorer views (0034). Window globals (file:// constraint —
 * no ES modules). Both views POST to a stateless backend endpoint and hold
 * their request lifecycle in a per-view slot in JD.state so a view switch
 * never loses state: a completed result stays, a pending request keeps
 * spinning, and the in-flight request is NEVER cancelled on switch (no fetch
 * abort — the promise resolves and updates the slot, and the view re-renders
 * from it when shown).
 */

// --- Insights (POST /analyze) ---

/**
 * Render the Insights view from its held state slot (JD.state.insights).
 * Idempotent: safe to call on every view switch and after each slot update.
 * Drives the pending indicator, error slot, result panel, and the Send
 * button's enabled state entirely from the slot (single source of truth).
 */
function renderInsightsView() {
	const slot = JD.state.insights;

	const pendingEl = /** @type {HTMLElement | null} */ (
		document.getElementById("insights-pending")
	);
	const errorEl = /** @type {HTMLElement | null} */ (
		document.getElementById("insights-error")
	);
	const resultEl = /** @type {HTMLElement | null} */ (
		document.getElementById("insights-result")
	);
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("insights-send-btn")
	);

	if (pendingEl) pendingEl.hidden = slot.status !== "pending";
	if (errorEl) {
		errorEl.hidden = slot.status !== "error";
		if (slot.status === "error") errorEl.innerText = slot.error;
	}
	if (resultEl) {
		resultEl.hidden = slot.status !== "done";
		if (slot.status === "done") resultEl.innerText = slot.result;
	}
	if (sendBtn) sendBtn.disabled = slot.status === "pending";
}

/**
 * Send the Insights prompt via POST /analyze {prompt, model_id}.
 * Uses the top-bar DEFAULT model (`#model-select`); an empty selection is a
 * local error (no invented default). Never cancelled on view switch: the
 * promise updates the slot and re-renders whenever it settles.
 */
async function handleInsightsSend() {
	const slot = JD.state.insights;
	// Never overlap: ignore a second send while one is in flight.
	if (slot.status === "pending") return;

	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("insights-prompt")
	);
	const prompt = textarea ? textarea.value.trim() : "";
	if (!prompt) {
		slot.status = "error";
		slot.error = "Empty prompt — type something to mine.";
		renderInsightsView();
		return;
	}

	const modelSelect = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	const modelId = modelSelect ? modelSelect.value : "";
	if (!modelId) {
		// No invented default: surface the missing model locally.
		slot.status = "error";
		slot.error = "No default model selected — pick one in the top bar.";
		renderInsightsView();
		return;
	}

	// Enter pending: clear prior result/error, spin, disable Send.
	slot.status = "pending";
	slot.result = "";
	slot.error = "";
	renderInsightsView();

	try {
		const response = await fetch(api("/analyze"), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ prompt, model_id: modelId }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			slot.status = "error";
			slot.error = `analyze failed (HTTP ${response.status}): ${errMsg}`;
		} else {
			const data = /** @type {JDAnalyzeResponse} */ (await response.json());
			if (typeof data.insight !== "string") {
				// No fallback / no obfuscation: surface the raw unexpected shape.
				slot.status = "error";
				slot.error = `analyze returned an unexpected shape: ${JSON.stringify(data).slice(0, 500)}`;
			} else {
				slot.status = "done";
				slot.result = data.insight;
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		slot.status = "error";
		slot.error = `analyze failed: ${msg}`;
	}
	renderInsightsView();
}

// --- Data explorer (POST /query) ---

/**
 * Format one cell value for the Data explorer table. `null` renders distinctly
 * ("NULL"), an absent key (undefined) renders as the empty string, and
 * objects/arrays are JSON-stringified. Primitives are stringified as-is.
 * @param {unknown} value
 * @returns {string}
 */
function formatDataExplorerCell(value) {
	if (value === null) return "NULL";
	if (value === undefined) return "";
	if (typeof value === "object") return JSON.stringify(value);
	return String(value);
}

/**
 * Build the Data explorer results table from the union of row keys (first-seen
 * order). One row per element. Cell content is written via innerText (no HTML
 * injection).
 * @param {Array<Record<string, unknown>>} rows
 * @returns {HTMLTableElement}
 */
function buildDataExplorerTable(rows) {
	const columns = /** @type {string[]} */ ([]);
	for (const row of rows) {
		for (const key of Object.keys(row)) {
			if (!columns.includes(key)) columns.push(key);
		}
	}

	const table = document.createElement("table");
	table.className = "data-explorer-table";

	const thead = document.createElement("thead");
	const headRow = document.createElement("tr");
	for (const col of columns) {
		const th = document.createElement("th");
		th.innerText = col;
		headRow.appendChild(th);
	}
	thead.appendChild(headRow);
	table.appendChild(thead);

	const tbody = document.createElement("tbody");
	for (const row of rows) {
		const tr = document.createElement("tr");
		for (const col of columns) {
			const td = document.createElement("td");
			td.innerText = formatDataExplorerCell(row[col]);
			tr.appendChild(td);
		}
		tbody.appendChild(tr);
	}
	table.appendChild(tbody);
	return table;
}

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
			if (slot.rows.length === 0) {
				const empty = document.createElement("p");
				empty.className = "view-empty";
				empty.innerText = "0 rows";
				resultsEl.appendChild(empty);
			} else {
				resultsEl.appendChild(buildDataExplorerTable(slot.rows));
			}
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
// parsed, so these elements exist). The sidebar nav buttons are wired in app.js. ---

const insightsSendBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("insights-send-btn")
);
if (insightsSendBtn) insightsSendBtn.onclick = handleInsightsSend;

const dataExplorerRunBtn = /** @type {HTMLButtonElement | null} */ (
	document.getElementById("data-explorer-run-btn")
);
if (dataExplorerRunBtn) dataExplorerRunBtn.onclick = handleDataExplorerRun;

// --- Window globals (file:// pattern: no ES modules) ---
window.renderInsightsView = renderInsightsView;
window.handleInsightsSend = handleInsightsSend;
window.renderDataExplorerView = renderDataExplorerView;
window.handleDataExplorerRun = handleDataExplorerRun;
