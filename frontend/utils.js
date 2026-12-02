/// <reference path="./global.d.ts" />
/**
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

window.escapeHtml = escapeHtml;

/**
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
	} catch {}
	return trimmed;
}

window.extractErrorMessage = extractErrorMessage;

/**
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

class RunStoppedError extends Error {
	/**
	 * @param {number} seq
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
 * The run's stream ended in an ERROR line (a provider or transport failure
 * mid-run). Carries the error line's `conversation_id` (null when the line
 * predates the field) so the caller can key its U11 record to the REAL
 * conversation — for a new chat the minted id is only learned from this
 * line, not from the request.
 */
class RunFailedError extends Error {
	/**
	 * @param {string} detail - the error line's `error` detail (may be empty)
	 * @param {string | null} conversationId - the error line's conversation_id
	 */
	constructor(detail, conversationId) {
		super(`run failed: ${detail || "the error line carried no detail"}`);
		this.name = "RunFailedError";
		/** @type {string | null} the error line's conversation_id (null when absent) */
		this.conversationId = conversationId;
	}
}

window.RunFailedError = RunFailedError;

/**
 * A request timed out against the jdFetch helper's configured limit —
 * wall-clock for a plain request, idle (no data for `limit`) for a streaming
 * one. Carries raw detail (which request, elapsed, configured value) in its
 * `message`. `name` is "JDTimeoutError", distinct from "AbortError" so an
 * explicit user Stop (a plain AbortError) is never misreported as a timeout.
 */
class JDTimeoutError extends Error {
	/**
	 * @param {string} detail - raw detail: which request, elapsed, configured value.
	 */
	constructor(detail) {
		super(detail);
		this.name = "JDTimeoutError";
	}
}

window.JDTimeoutError = JDTimeoutError;

/**
 * Honest run-failure label (plan 0147): the run's OWN failure text, verbatim,
 * for the two error classes that already carry user-facing text
 * (RunFailedError: "run failed: <detail>"; JDTimeoutError: raw timeout
 * detail); every other error gets an "Error: " prefix so the record never
 * pretends to be the run's own words.
 * @param {unknown} err
 * @returns {string}
 */
function runFailureText(err) {
	if (err instanceof RunFailedError || err instanceof JDTimeoutError) {
		return err.message;
	}
	const msg = err instanceof Error ? err.message : String(err);
	return `Error: ${msg}`;
}

window.runFailureText = runFailureText;

/**
 * fetch wrapper that enforces the configured request timeout (REQUEST_TIMEOUT_SECS)
 * and composes with a caller-supplied AbortController (user Stop, relay detach).
 *
 * Two limit semantics, selected by `opts.streaming`:
 *  - plain (default): wall-clock — the limit spans the call to response headers.
 *  - streaming: idle — the limit is reset on every received body chunk, so a long
 *    but active stream is never capped on total wall-clock; only a stalled one
 *    (no data for `limit`) aborts.
 *
 * Timeout: rejects with a JDTimeoutError whose message carries raw detail (which
 * request, elapsed, configured value). `Promise.race` (not a bare controller
 * abort) guarantees the timeout fires even against a fetch that ignores the
 * signal — which is exactly what the Deno test stub does.
 *
 * User Stop / relay detach: the caller's signal is wired to an internal controller
 * that owns the signal actually passed to fetch. A caller abort fires
 * `controller.abort()` with NO reason, so the surfaced error is a plain
 * AbortError (name "AbortError") — never a JDTimeoutError — and the existing
 * isAbortError swallowers keep working unchanged.
 *
 * @param {RequestInfo | URL} input
 * @param {RequestInit} [init] - caller's init; its `signal` (if any) is composed,
 *   and a fresh internal signal is passed to fetch instead.
 * @param {{ streaming?: boolean }} [opts]
 * @returns {Promise<Response>} - for streaming, the body is a fresh ReadableStream
 *   wrapping the original one (idle-timed); `.ok`/`.status`/`.headers` are preserved.
 */
async function jdFetch(input, init, opts) {
	const limitMs = window.REQUEST_TIMEOUT_SECS * 1000;
	const streaming = !!opts?.streaming;
	const controller = new AbortController();
	const requestUrl =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const startedAt = Date.now();

	/** @returns {string} raw detail: which request, elapsed, configured value */
	const makeDetail = () =>
		`request to ${requestUrl} timed out after ${Date.now() - startedAt} ms ` +
		`(limit: ${limitMs} ms${streaming ? " idle" : " wall-clock"})`;
	/** @returns {JDTimeoutError} */
	const makeErr = () => new JDTimeoutError(makeDetail());

	/** @type {ReturnType<typeof setTimeout> | null} */
	let timerId = null;
	/** @type {((err: Error) => void) | null} */
	let timeoutReject = null;
	/** @type {ReadableStreamDefaultController | null} */
	let wrappedCtrl = null;
	const timeoutPromise = /** @type {Promise<Response>} */ (
		new Promise((_, reject) => {
			timeoutReject = /** @type {((err: Error) => void)} */ (reject);
		})
	);

	/** Clear the pending timer, if any. */
	const disarm = () => {
		if (timerId !== null) {
			clearTimeout(timerId);
			timerId = null;
		}
	};
	/** (Re)start the timer; on fire, abort the request and surface the timeout. */
	const arm = () => {
		disarm();
		timerId = setTimeout(() => {
			const err = makeErr();
			controller.abort(err);
			if (wrappedCtrl) {
				try {
					wrappedCtrl.error(err);
				} catch {
					// already closed/errored — the consumer already saw it
				}
			}
			if (timeoutReject) timeoutReject(err);
		}, limitMs);
	};

	// Compose with the caller's signal: a caller abort (user Stop / relay detach)
	// fires the internal controller with NO reason → a plain AbortError, never a
	// JDTimeoutError.
	const callerSignal = init?.signal;
	if (callerSignal) {
		if (callerSignal.aborted) {
			controller.abort();
		} else {
			callerSignal.addEventListener("abort", () => controller.abort(), {
				once: true,
			});
		}
	}
	const initWithSignal = { ...(init || {}), signal: controller.signal };

	// Response phase: wall-clock (plain) up to the headers, or the first idle
	// window (streaming) once the headers arrive.
	let response;
	try {
		arm();
		response = await Promise.race([
			fetch(input, initWithSignal),
			timeoutPromise,
		]);
	} catch (err) {
		disarm();
		throw err;
	}

	if (!streaming) {
		disarm();
		return /** @type {Response} */ (response);
	}

	// Streaming: the headers arrived — switch to an idle timer that resets on
	// every body chunk. Wrap the body in a fresh ReadableStream carrying the
	// idle logic; the original reader is the source of truth for the chunks.
	arm();
	const originalBody = /** @type {Response} */ (response).body;
	if (!originalBody) {
		disarm();
		return /** @type {Response} */ (response);
	}
	const originalReader = originalBody.getReader();
	const wrapped = new ReadableStream({
		/** @param {ReadableStreamDefaultController} ctrl */
		start(ctrl) {
			wrappedCtrl = ctrl;
		},
		/** @param {ReadableStreamDefaultController} ctrl */
		async pull(ctrl) {
			try {
				const { done, value } = await originalReader.read();
				if (done) {
					disarm();
					ctrl.close();
				} else {
					arm(); // a chunk arrived — reset the idle window
					ctrl.enqueue(value);
				}
			} catch (err) {
				disarm();
				ctrl.error(err);
			}
		},
		/** @param {unknown} reason */
		cancel(reason) {
			disarm();
			return originalReader.cancel(reason);
		},
	});
	const newResponse = new Response(wrapped, {
		status: response.status,
		statusText: response.statusText,
		headers: response.headers,
	});
	return newResponse;
}

window.jdFetch = jdFetch;

/**
 * @template T
 * @param {Response} response
 * @param {(row: JDWireMessage) => void} [onMessage]
 * @param {(status: JDGenerationStreamLine) => void} [onStatus]
 * @returns {Promise<T>}
 */
async function readRunResponse(response, onMessage, onStatus) {
	if (!response.body) {
		throw new Error("run response has no readable body");
	}
	const reader = response.body.getReader();
	const decoder = new TextDecoder("utf-8");
	let buffer = "";
	let lineCount = 0;
	/** @type {string | null} */
	let errorDetail = null;
	/** @type {string | null} the error line's conversation_id (absent on pre-field streams) */
	let errorConversationId = null;
	let stoppedSeq = null;
	let final = null;

	/**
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
			errorConversationId =
				typeof parsed.conversation_id === "string"
					? parsed.conversation_id
					: null;
		} else if (parsed.type === "message") {
			if (onMessage) onMessage(/** @type {JDWireMessage} */ (parsed.message));
		} else if (parsed.type === "status") {
			if (onStatus) onStatus(/** @type {JDGenerationStreamLine} */ (parsed));
		} else if (parsed.type === "stopped") {
			if (typeof parsed.seq !== "number") {
				throw new Error(
					`run stream line ${lineCount} is a stopped line with a ` +
						`non-numeric seq: ${line.slice(0, 200)}`,
				);
			}
			stoppedSeq = parsed.seq;
		} else if (parsed.type === undefined) {
			final = parsed;
		}
	};

	for (;;) {
		const { done, value } = await reader.read();
		if (done) break;
		// stream:true keeps a multi-byte char split across chunk boundaries safe.
		buffer += decoder.decode(value, { stream: true });
		let nl = buffer.indexOf("\n");
		while (nl !== -1) {
			const line = buffer.slice(0, nl).trim();
			buffer = buffer.slice(nl + 1);
			if (line) processLine(line);
			nl = buffer.indexOf("\n");
		}
	}
	// Flush the decoder's pending multi-byte buffer, then process the
	// leftover buffer as a final line lacking a trailing newline.
	buffer += decoder.decode();
	if (buffer.trim()) processLine(buffer.trim());

	if (final !== null) return /** @type {T} */ (final);
	if (stoppedSeq !== null) {
		throw new RunStoppedError(stoppedSeq);
	}
	if (errorDetail !== null) {
		throw new RunFailedError(errorDetail, errorConversationId);
	}
	throw new Error(
		`run stream ended without a completion line (saw ${lineCount} line(s), no error or stopped line)`,
	);
}

window.readRunResponse = readRunResponse;

/**
 * Console failure-streak accounting, per endpoint label. The first failure of
 * a streak is logged in full (status + body); every subsequent failure logs
 * one static line that is a pure function of endpoint + condition, so Chrome
 * stacks the repeats (×N) — a condition change (e.g. a status flip) changes
 * the string and starts a new stack. The first success after ≥1 failure logs
 * exactly one recovery line (with the count) and resets. Network-level
 * failures (fetch throws) are counted silently — the browser already logs the
 * stackable `GET <url> net::ERR_*` line at the fetch site, and a line of ours
 * between those would break the stack.
 */
/** @type {Map<string, number>} endpoint label -> failure count in the current streak */
const failureStreaks = new Map();

/**
 * @param {string} endpoint — the label used in the log lines (e.g. "GET /generations")
 * @param {string} condition — the short condition string (e.g. "HTTP 500", "non-JSON response")
 * @param {unknown} detail — raw detail, logged only on the first failure of the streak
 * @param {boolean} silent — true when the browser already logged this failure (network level)
 */
function recordRequestFailure(endpoint, condition, detail, silent) {
	let count = failureStreaks.get(endpoint);
	if (count === undefined) count = 0;
	if (!silent) {
		if (count === 0) {
			console.error(`${endpoint} failed (${condition}):`, detail);
		} else {
			console.error(`${endpoint} still failing: ${condition}`);
		}
	}
	failureStreaks.set(endpoint, count + 1);
}

/**
 * @param {string} endpoint — the same label passed to recordRequestFailure
 */
function recordRequestSuccess(endpoint) {
	const count = failureStreaks.get(endpoint);
	if (count === undefined || count === 0) return;
	console.error(
		`${endpoint}: recovered after ${count} failed request${count === 1 ? "" : "s"}`,
	);
	failureStreaks.set(endpoint, 0);
}

window.recordRequestFailure = recordRequestFailure;
window.recordRequestSuccess = recordRequestSuccess;
