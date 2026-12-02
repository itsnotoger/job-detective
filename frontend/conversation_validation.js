/// <reference path="./global.d.ts" />

async function openValidation() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdInput?.value;
	if (!convId) {
		showTransientError("Validation: no conversation is open.");
		return;
	}

	let data;
	try {
		const response = await jdFetch(
			window.api(`/conversations/${convId}/validate`),
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			showTransientError(`Failed to validate conversation:\n${errMsg}`);
			return;
		}
		const body = await response.text();
		try {
			data = /** @type {JDValidateResponse} */ (JSON.parse(body));
		} catch {
			showTransientError(
				`Validation endpoint returned unparseable JSON:\n${body.trim() || "(empty body)"}`,
			);
			return;
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showTransientError(`Failed to validate conversation:\n${msg}`);
		return;
	}

	if (!data || !Array.isArray(data.violations)) {
		showTransientError(
			`Validation endpoint returned unexpected format (missing "violations" array):\n${JSON.stringify(data).slice(0, 300)}`,
		);
		return;
	}

	const messagesDiv = /** @type {HTMLDivElement | null} */ (
		document.getElementById("messages")
	);
	if (!messagesDiv) {
		showTransientError("Internal error: missing #messages element.");
		return;
	}

	let panel = /** @type {HTMLElement | null} */ (
		messagesDiv.querySelector(".validation-panel")
	);
	if (panel) {
		panel.innerHTML = "";
	} else {
		panel = document.createElement("div");
		panel.className = "validation-panel";
		messagesDiv.appendChild(panel);
		// U11 (plan 0147): register the panel so the op-start transient sweep
		// removes it (a re-open after the op creates a fresh panel and
		// re-registers it; re-opening the SAME live panel keeps its one entry).
		registerTransientSurface(convId, panel, "Validation panel");
	}

	const header = document.createElement("div");
	header.className = "validation-header";
	const title = document.createElement("span");
	title.className = "validation-title";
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
			const copy = VIOLATION_COPY[violation.type];
			const hasCopy = copy !== undefined;

			const row = document.createElement("div");
			row.className = "validation-row";

			const typeTag = document.createElement("span");
			typeTag.className = "validation-type";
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
