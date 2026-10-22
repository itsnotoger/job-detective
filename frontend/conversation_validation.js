/// <reference path="./global.d.ts" />

/**
 * Read-only conversation validation (plan 0055 Inc 1): openValidation —
 * GET /conversations/:id/validate rendered as a `.validation-panel` in the
 * conversation view. The "Show validation" affordance button
 * (showValidationAffordance, conversation.js) opens the panel; the
 * VIOLATION_COPY copy table lives in translations.js. Loaded after
 * conversation.js (the flow ops).
 */

/**
 * Read-only validation (plan 0055 Inc 1): GET /conversations/:id/validate
 * and render the violations in a `.validation-panel` in the conversation
 * view — one row per violation (the backend collapses identical
 * violations into one entry carrying `count`, 0112 item 8, so one row per
 * collapsed group, with a "×N" suffix on the label when `count > 1`): the
 * translated label (VIOLATION_COPY, keyed by the backend's semantic
 * `type`), a snippet identifying the violating node (the representative
 * node of the collapsed group), the translated description, and the
 * solutions as PLAIN TEXT (the user reads them and acts via the normal UI
 * — no fix actions, no apply button).
 *
 * Contract: the backend sends semantic keys (`type`, `node_id`,
 * `on_active_path`) plus `count` (how many identical violations were
 * collapsed into the entry, 0112 item 8) — all English copy is
 * frontend-owned. If the backend
 * ever sends a type with no copy entry (contract drift), the raw type is
 * surfaced as the label plus an explicit error marker — never a generic
 * "unknown" note (no fallback that hides issues).
 *
 * Idempotent: when the panel is already open it is refreshed in place
 * (contents replaced), never stacked. A clean conversation shows the clean
 * note and the panel can be dismissed (the Close button).
 */
async function openValidation() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdInput?.value;
	if (!convId) {
		appendError("Validation: no conversation is open.");
		return;
	}

	let data;
	try {
		const response = await fetch(
			window.api(`/conversations/${convId}/validate`),
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to validate conversation:\n${errMsg}`);
			return;
		}
		// Parse via text so a malformed body is surfaced RAW (the body IS the
		// diagnostic — never a silent fallback).
		const body = await response.text();
		try {
			data = /** @type {JDValidateResponse} */ (JSON.parse(body));
		} catch {
			appendError(
				`Validation endpoint returned unparseable JSON:\n${body.trim() || "(empty body)"}`,
			);
			return;
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Failed to validate conversation:\n${msg}`);
		return;
	}

	// Validate the response shape — fail loudly if not (no fallback).
	if (!data || !Array.isArray(data.violations)) {
		appendError(
			`Validation endpoint returned unexpected format (missing "violations" array):\n${JSON.stringify(data).slice(0, 300)}`,
		);
		return;
	}

	const messagesDiv = /** @type {HTMLDivElement | null} */ (
		document.getElementById("messages")
	);
	if (!messagesDiv) {
		appendError("Internal error: missing #messages element.");
		return;
	}

	// Idempotent: refresh the open panel in place rather than stacking a
	// second one.
	let panel = /** @type {HTMLElement | null} */ (
		messagesDiv.querySelector(".validation-panel")
	);
	if (panel) {
		panel.innerHTML = "";
	} else {
		panel = document.createElement("div");
		panel.className = "validation-panel";
		messagesDiv.appendChild(panel);
	}

	const header = document.createElement("div");
	header.className = "validation-header";
	const title = document.createElement("span");
	title.className = "validation-title";
	// The backend collapses identical violations (same `type` + `level` +
	// `on_active_path`) into one entry carrying `count` (0112 item 8), so
	// the total is the SUM of the counts — `.length` would undercount.
	const total = data.violations.reduce((n, v) => n + v.count, 0);
	title.innerText = `Conversation validation (${total} violation${total === 1 ? "" : "s"})`;
	header.appendChild(title);
	const closeBtn = document.createElement("button");
	closeBtn.className = "validation-close-btn";
	closeBtn.innerText = "Close";
	closeBtn.title = "Dismiss the validation panel";
	closeBtn.onclick = () => {
		panel?.remove();
	};
	header.appendChild(closeBtn);
	panel.appendChild(header);

	if (data.violations.length === 0) {
		const clean = document.createElement("div");
		clean.className = "validation-clean";
		clean.innerText = "No violations — this conversation is clean.";
		panel.appendChild(clean);
	} else {
		for (const violation of data.violations) {
			// The backend sends a semantic key; the frontend owns the copy.
			// Contract drift (a type with no copy entry) is surfaced RAW —
			// never a generic "unknown" note (no fallback that hides issues).
			const copy = VIOLATION_COPY[violation.type];
			const hasCopy = copy !== undefined;

			const row = document.createElement("div");
			row.className = "validation-row";

			const typeTag = document.createElement("span");
			typeTag.className = "validation-type";
			// Collapsed duplicates (0112 item 8): a "×N" count suffix when
			// this entry stands for more than one identical violation;
			// `count === 1` renders exactly as before (no suffix).
			const countSuffix = violation.count > 1 ? ` ×${violation.count}` : "";
			typeTag.innerText = (hasCopy ? copy.label : violation.type) + countSuffix;
			if (violation.on_active_path) {
				typeTag.title = "On the active path — blocks generation";
				typeTag.classList.add("on-path");
			}
			row.appendChild(typeTag);

			const levelBadge = document.createElement("span");
			levelBadge.className = `validation-level ${violation.level}`;
			levelBadge.innerText = violation.level;
			levelBadge.title =
				violation.level === "warning"
					? "Warning — this conversation may be broken"
					: "Error — a real structural problem";
			row.appendChild(levelBadge);

			// Snippet: first 40 chars of the node's text, else its uuid.
			const snippet = document.createElement("span");
			snippet.className = "validation-snippet";
			snippet.title = violation.node_id;
			snippet.innerText = violationSnippet(violation.node_id);
			row.appendChild(snippet);

			if (hasCopy) {
				const desc = document.createElement("div");
				desc.className = "validation-desc";
				desc.innerText = copy.description;
				row.appendChild(desc);

				// Solutions — the user reads them and acts via the normal UI
				// (no fix actions in the panel). Each solution carries
				// `available`: when false the UI can't do it yet, so the line
				// is dimmed with a "(not yet)" marker — never dropped.
				const solutions = document.createElement("div");
				solutions.className = "validation-solutions";
				solutions.innerText = "Solutions:";
				const list = document.createElement("ul");
				list.className = "validation-solutions-list";
				for (const solution of copy.solutions) {
					const li = document.createElement("li");
					li.innerText = solution.available
						? solution.text
						: `${solution.text} (not yet)`;
					if (!solution.available) {
						li.classList.add("validation-solution-unavailable");
					}
					list.appendChild(li);
				}
				solutions.appendChild(list);
				row.appendChild(solutions);
			} else {
				// Explicit visible error marker: the raw type IS the label;
				// this names the gap precisely (the machine fields — snippet,
				// on-path — still show above).
				const missing = document.createElement("div");
				missing.className = "validation-missing-copy";
				missing.innerText = `no translation defined for type: "${violation.type}"`;
				row.appendChild(missing);
			}

			panel.appendChild(row);
		}
	}

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

window.openValidation = openValidation;
