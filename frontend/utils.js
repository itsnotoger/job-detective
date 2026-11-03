/// <reference path="./global.d.ts" />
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
 * Reads the body ONCE (the old read-then-reread — response.json() with a
 * catch that called response.text() on the SAME Response — threw a DOM
 * TypeError "body stream already read" on non-JSON bodies, masking the real
 * error): a single `await response.text()`, then a JSON.parse attempt on it.
 * A JSON-object body prefers `details` then `error` (the app's error shape),
 * else the trimmed raw text; a non-JSON body (e.g. axum's plain-text
 * extractor rejections) IS the message; an empty or unreadable body falls
 * back to `HTTP <status>`.
 * @param {Response} response
 * @returns {Promise<string>}
 */
async function extractErrorMessage(response) {
	const statusFallback = `HTTP ${response.status}`;
	let raw;
	try {
		raw = await response.text();
	} catch {
		return statusFallback;
	}
	const trimmed = raw.trim();
	if (trimmed === "") return statusFallback;
	try {
		const errData = JSON.parse(trimmed);
		if (typeof errData === "object" && errData !== null) {
			return errData.details || errData.error || trimmed;
		}
	} catch {
		// Not a JSON object — the raw text is the message (axum extractor
		// rejections, plain-text error bodies).
	}
	return trimmed;
}

window.extractErrorMessage = extractErrorMessage;

/**
 * Format a provenance (created_by / derived_from_model) value for a pill
 * (plan 0127 Inc 2; 0128 follow-up: moved here from calibration.js — the
 * shared window-export mechanism for file://). Used by the questions
 * panel's per-row pill and the background page's provenance pill. 'user'
 * and 'test' are raw literals (no mapping — the text already IS the raw
 * value, so no tooltip); anything else is a provider model id: the model's
 * name when known, else the raw id (fallback, mirroring
 * updateConversationModelDisplay, conversation.js:27-28), with the raw id
 * as the tooltip (conversation.js:30). Null is the caller's concern (no
 * pill at all — pre-column rows).
 * @param {string} createdBy
 * @returns {{ label: string, title: string }}
 */
function formatCalibrationProvenance(createdBy) {
	if (createdBy === "user" || createdBy === "test") {
		return { label: createdBy, title: "" };
	}
	const m = JD.state.models.find((x) => x.id === createdBy);
	return { label: m ? m.name : createdBy, title: createdBy };
}

window.formatCalibrationProvenance = formatCalibrationProvenance;

/**
 * Thrown by `readRunResponse` when the run stream terminated on a
 * `{"type":"stopped"}` line (plan 0111 Inc 4, D5): an EXPLICIT, user-initiated
 * stop — the in-flight LLM call was aborted and the run ended at a RESUMABLE
 * leaf (Continue resumes it). A distinguishable terminal, NOT a failure: the
 * caller must NOT surface an error bubble or restore input — it does the
 * in-flight cleanup + final sync (bvcv repair) and shows a neutral notice.
 * Distinguishing it matters: the type-less final COMPLETES the run (the
 * success path), the `error` line is a genuine failure (raw detail, error
 * bubble), and the `stopped` line is the explicit ending (neutral).
 */
class RunStoppedError extends Error {
	/**
	 * @param {number} seq — the terminal line's seq.
	 */
	constructor(seq) {
		super(
			`run stopped at seq ${seq} (an explicit stop — the run ended at a resumable leaf)`,
		);
		this.name = "RunStoppedError";
		/** @type {number} the terminal line's seq */
		this.seq = seq;
	}
}

window.RunStoppedError = RunStoppedError;

/**
 * Consume an NDJSON run-response stream to completion (the chat and branch
 * run endpoints, plan 0099). The stream carries zero or more
 * `{"type":"message",...}` lines (persisted message nodes), then exactly one
 * terminal shape (plan 0111 Inc 4, D5):
 * - a final line WITHOUT a `type` field: the full run response — the run
 *   COMPLETED (byte-equivalent to the old single-JSON body); resolves with
 *   it;
 * - a terminal `{"type":"error","error":...}` line: a mid-run FAILURE —
 *   after it the stream closes and NO completion line follows; throws a
 *   plain Error carrying the raw detail;
 * - a terminal `{"type":"stopped","seq":N}` line: an EXPLICIT user-initiated
 *   stop — the in-flight LLM call was aborted and the run ended at a
 *   resumable leaf; NO completion line follows; throws a
 *   `RunStoppedError` (distinguishable: a neutral ending, not a failure).
 *
 * Incremental rendering (plan 0099 increment 4): each relayed
 * `{"type":"message","message":<row>}` line is passed to the optional
 * `onMessage` callback (the caller maps the full persisted row into a
 * `messageById` entry and re-renders live). Fails loudly with raw details;
 * no fallbacks, no defaults.
 *
 * @template T
 * @param {Response} response — a 2xx run endpoint response
 * @param {(row: JDWireMessage) => void} [onMessage] - optional per-line
 *   callback for each relayed persisted row (plan 0099 O7-enrich: the full DB
 *   row, byte-equivalent to a `GET /conversations/:id` row)
 * @param {(status: JDGenerationStreamLine) => void} [onStatus] - optional
 *   callback fired on a `status` line (plan 0114 Inc 1, D2): the provider-
 *   activity signal — the dispatch is in flight / started (NEVER terminal,
 *   the run continues). The caller reacts per-op: chat / continue show the
 *   in-pane "…" (the provider-confirmed-active, no-content-yet case); branch
 *   adopts the backend's provisional `node` carried on the line (plan 0123
 *   Inc 4, Option B — the client-side mint is retired).
 * @returns {Promise<T>} the parsed completion line (endpoint-specific shape;
 *   the caller casts from `unknown`)
 */
async function readRunResponse(response, onMessage, onStatus) {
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
	// The `stopped` line's seq (plan 0111 Inc 4, D5): a distinguishable
	// terminal, recorded separately so the tail can throw RunStoppedError.
	let stoppedSeq = null;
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
		} else if (parsed.type === "status") {
			// The provider-activity signal (plan 0114 Inc 1, D2): the provider
			// call is in flight / started (the dispatch has been pending ≥
			// PROMPT_START_HINT_MS without a response). NEVER terminal — the
			// run continues (a final / stopped / error line still follows).
			// Surface the FULL line for the caller's per-op reaction: the in-
			// pane "…" for chat / continue; for branch (plan 0123 Inc 4,
			// Option B) the line carries the backend's provisional `node`,
			// which the op adopts by id (the client-side mint is retired).
			if (onStatus) onStatus(/** @type {JDGenerationStreamLine} */ (parsed));
		} else if (parsed.type === "stopped") {
			// An explicit stop (plan 0111 Inc 4, D5): the run ended at a
			// resumable leaf; NO completion line follows. Loud on a malformed
			// seq — no default.
			if (typeof parsed.seq !== "number") {
				throw new Error(
					`run stream line ${lineCount} is a stopped line with a ` +
						`non-numeric seq: ${line.slice(0, 200)}`,
				);
			}
			stoppedSeq = parsed.seq;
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

	// The backend emits exactly one terminal shape; order the tails so each
	// is reachable (final > stopped > error > loud-missing).
	if (final !== null) return /** @type {T} */ (final);
	if (stoppedSeq !== null) {
		// An explicit, user-initiated ending (plan 0111 Inc 4, D5): a
		// distinguishable terminal the caller treats as a neutral ending
		// (final sync + notice), never a failure.
		throw new RunStoppedError(stoppedSeq);
	}
	if (errorDetail !== null) {
		throw new Error(
			`run failed: ${errorDetail || "the error line carried no detail"}`,
		);
	}
	throw new Error(
		`run stream ended without a completion line (saw ${lineCount} line(s), no error or stopped line)`,
	);
}

window.readRunResponse = readRunResponse;
