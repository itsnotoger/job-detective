/// <reference path="./global.d.ts" />
/**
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
 * @param {Array<Record<string, unknown>>} rows
 * @param {number | null} total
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
 * @param {string} text
 * @returns {{ rows: Array<Record<string, unknown>>, total: number | null } | null}
 */
function parseQuerySqlResult(text) {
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
		return null;
	}
	if (!Array.isArray(parsed)) return null;
	for (const row of parsed) {
		if (typeof row !== "object" || row === null || Array.isArray(row)) {
			return null;
		}
	}
	return { rows: parsed, total };
}

window.buildDataTable = buildDataTable;
window.parseQuerySqlResult = parseQuerySqlResult;
