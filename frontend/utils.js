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
		/** @type {number} */
		this.seq = seq;
	}
}

window.RunStoppedError = RunStoppedError;

class RunFailedError extends Error {
	/**
	 * @param {string} detail - the error line's `error` detail (may be empty)
	 * @param {string | null} conversationId - the error line's conversation_id
	 */
	constructor(detail, conversationId) {
		super(`run failed: ${detail || "the error line carried no detail"}`);
		this.name = "RunFailedError";
		/** @type {string | null} */
		this.conversationId = conversationId;
	}
}

window.RunFailedError = RunFailedError;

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

	const disarm = () => {
		if (timerId !== null) {
			clearTimeout(timerId);
			timerId = null;
		}
	};
	const arm = () => {
		disarm();
		timerId = setTimeout(() => {
			const err = makeErr();
			controller.abort(err);
			if (wrappedCtrl) {
				try {
					wrappedCtrl.error(err);
				} catch {}
			}
			if (timeoutReject) timeoutReject(err);
		}, limitMs);
	};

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
					arm();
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
	/** @type {string | null} */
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
		buffer += decoder.decode(value, { stream: true });
		let nl = buffer.indexOf("\n");
		while (nl !== -1) {
			const line = buffer.slice(0, nl).trim();
			buffer = buffer.slice(nl + 1);
			if (line) processLine(line);
			nl = buffer.indexOf("\n");
		}
	}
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

/** @type {Map<string, number>} endpoint label -> failure count in the current streak */
const failureStreaks = new Map();

/**
 * @param {string} endpoint - the label used in the log lines (e.g. "GET /generations")
 * @param {string} condition - the short condition string (e.g. "HTTP 500", "non-JSON response")
 * @param {unknown} detail - raw detail, logged only on the first failure of the streak
 * @param {boolean} silent - true when the browser already logged this failure (network level)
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
 * @param {string} endpoint - the same label passed to recordRequestFailure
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
