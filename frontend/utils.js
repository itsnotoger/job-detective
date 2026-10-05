/**
 * Escape HTML special characters to prevent XSS when inserting user content.
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

// @ts-expect-error [TS2339] escapeHtml is a custom window extension
window.escapeHtml = escapeHtml;

/**
 * Extract a human-readable error message from a fetch Response.
 * Attempts JSON parse first, falls back to trimmed plain text.
 * @param {Response} response
 * @returns {Promise<string>}
 */
async function extractErrorMessage(response) {
	let errMsg = `HTTP ${response.status}`;
	try {
		const errData = await response.json();
		errMsg = errData.details || errData.error || errMsg;
	} catch {
		errMsg = await response.text().then(
			/** @type {(t: string) => string} */
			((t) => t.trim() || errMsg),
		);
	}
	return errMsg;
}

window.extractErrorMessage = extractErrorMessage;

/**
 * Consume an NDJSON run-response stream to completion (the chat and branch
 * run endpoints, plan 0099). The stream carries zero or more
 * `{"type":"message",...}` lines (persisted message nodes), then either a
 * terminal `{"type":"error","error":...}` line (mid-run failure — after it
 * the stream closes and NO completion line follows) or a final line WITHOUT
 * a `type` field: the full run response, byte-equivalent to the old
 * single-JSON body.
 *
 * Incremental rendering (plan 0099 increment 4): each relayed
 * `{"type":"message","message":<row>}` line is passed to the optional
 * `onMessage` callback (the caller maps the full persisted row into a
 * `messageById` entry and re-renders live). The existing "return the final
 * (type-less) completion line" contract is unchanged. Fails loudly with raw
 * details; no fallbacks, no defaults.
 *
 * @template T
 * @param {Response} response — a 2xx run endpoint response
 * @param {(row: JDWireMessage) => void} [onMessage] - optional per-line
 *   callback for each relayed persisted row (plan 0099 O7-enrich: the full DB
 *   row, byte-equivalent to a `GET /conversations/:id` row)
 * @returns {Promise<T>} the parsed completion line (endpoint-specific shape;
 *   the caller casts from `unknown`)
 */
async function readRunResponse(response, onMessage) {
	if (!response.body) {
		throw new Error("run response has no readable body");
	}
	const reader = response.body.getReader();
	// stream:true keeps a multi-byte char split across chunk boundaries safe
	// (explicit label: the DOM lib types the first ctor param as label).
	const decoder = new TextDecoder("utf-8", { stream: true });
	let buffer = "";
	let lineCount = 0;
	let errorDetail = null;
	let final = null;

	/**
	 * Parse and route one complete stream line.
	 * @param {string} line
	 */
	const processLine = (line) => {
		lineCount++;
		let parsed;
		try {
			parsed = JSON.parse(line);
		} catch (e) {
			throw new Error(
				`run stream line ${lineCount} is not valid JSON: ` +
					`${e instanceof Error ? e.message : String(e)}; ` +
					`line: ${line.slice(0, 200)}`,
			);
		}
		if (parsed === null || typeof parsed !== "object") {
			throw new Error(
				`run stream line ${lineCount} is not a JSON object: ${line.slice(0, 200)}`,
			);
		}
		if (parsed.type === "error") {
			errorDetail = String(parsed.error ?? "");
		} else if (parsed.type === "message") {
			// A relayed persisted row (O7-enrich): surface it for live
			// placement. The callback maps it into messageById and re-renders.
			if (onMessage) onMessage(/** @type {JDWireMessage} */ (parsed.message));
		} else if (parsed.type === undefined) {
			// Absence of `type` is the completion marker: the full response.
			final = parsed;
		}
	};

	for (;;) {
		const { done, value } = await reader.read();
		if (done) break;
		buffer += decoder.decode(value);
		let nl = buffer.indexOf("\n");
		while (nl !== -1) {
			const line = buffer.slice(0, nl).trim();
			buffer = buffer.slice(nl + 1);
			if (line) processLine(line);
			nl = buffer.indexOf("\n");
		}
	}
	// Flush trailing multi-byte state, then a final line lacking a newline.
	buffer += decoder.decode();
	if (buffer.trim()) processLine(buffer.trim());

	if (final !== null) return /** @type {T} */ (final);
	if (errorDetail !== null) {
		throw new Error(
			`run failed: ${errorDetail || "the error line carried no detail"}`,
		);
	}
	throw new Error(
		`run stream ended without a completion line (saw ${lineCount} line(s), no error line)`,
	);
}

window.readRunResponse = readRunResponse;
