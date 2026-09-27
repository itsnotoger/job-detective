/// <reference path="./global.d.ts" />
/**
 * Shared data table renderer (0046 D7). The app's ONLY table renderer:
 * the Data explorer (POST /query) and the in-chat `execute_sql` tool
 * results both render through `buildDataTable`. Window globals (file://
 * constraint — no ES modules).
 */

/**
 * Format one cell value for the data table. `null` renders distinctly
 * ("NULL"), an absent key (undefined) renders as the empty string, and
 * objects/arrays are JSON-stringified. Primitives are stringified as-is.
 * @param {unknown} value
 * @returns {string}
 */
function formatDataTableCell(value) {
	if (value === null) return "NULL";
	if (value === undefined) return "";
	if (typeof value === "object") return JSON.stringify(value);
	return String(value);
}

/**
 * Build the shared data table from the union of row keys (first-seen
 * order). One row per element. Cell content is written via innerText (no
 * HTML injection). Returns a wrapper div that carries, ABOVE the table,
 * the truncation banner when `total` (the full result count) exceeds the
 * row count — the Data explorer's `.truncation-banner` pattern, reading
 * "showing first N of M rows". Zero rows render a "0 rows" placeholder
 * instead of a table.
 * @param {Array<Record<string, unknown>>} rows
 * @param {number | null} total — the full result count (the backend's
 * total), or null when the result is complete (no banner).
 * @returns {HTMLDivElement}
 */
function buildDataTable(rows, total = null) {
	const wrap = document.createElement("div");

	if (rows.length === 0) {
		const empty = document.createElement("p");
		empty.className = "view-empty";
		empty.innerText = "0 rows";
		wrap.appendChild(empty);
		return wrap;
	}

	if (total !== null && total > rows.length) {
		const banner = document.createElement("div");
		banner.className = "truncation-banner";
		banner.innerText = `showing first ${rows.length} of ${total} rows`;
		wrap.appendChild(banner);
	}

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
			td.innerText = formatDataTableCell(row[col]);
			tr.appendChild(td);
		}
		tbody.appendChild(tr);
	}
	table.appendChild(tbody);
	wrap.appendChild(table);
	return wrap;
}

/**
 * Parse an `execute_sql` tool result (0046 D2): a compact JSON array of
 * row objects, optionally followed by the truncation marker
 * `// [truncated: showing first 100 of {total} rows]` (the backend
 * appends it after a space when the row cap is exceeded). Returns
 * `{ rows, total }` — `total` the full result count, null when the result
 * is complete — or null when the text is not that shape (a guard
 * rejection or error message: the raw text renders as-is, never a
 * fallback).
 * @param {string} text
 * @returns {{ rows: Array<Record<string, unknown>>, total: number | null } | null}
 */
function parseExecuteSqlResult(text) {
	const marker = / \/\/ \[truncated: showing first \d+ of (\d+) rows\]$/.exec(
		text,
	);
	let json = text;
	let total = null;
	if (marker) {
		total = Number(marker[1]);
		json = text.slice(0, marker.index);
	}
	let parsed;
	try {
		parsed = JSON.parse(json);
	} catch {
		return null; // not JSON — plain text (guard rejection / error)
	}
	if (!Array.isArray(parsed)) return null;
	for (const row of parsed) {
		// Row objects only — a bare primitive or nested array is not the
		// execute_sql result shape.
		if (typeof row !== "object" || row === null || Array.isArray(row)) {
			return null;
		}
	}
	return { rows: parsed, total };
}

// --- Window globals (file:// pattern: no ES modules) ---
window.buildDataTable = buildDataTable;
window.parseExecuteSqlResult = parseExecuteSqlResult;
