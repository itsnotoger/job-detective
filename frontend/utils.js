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
	let errorDetail = null;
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
		throw new Error(
			`run failed: ${errorDetail || "the error line carried no detail"}`,
		);
	}
	throw new Error(
		`run stream ended without a completion line (saw ${lineCount} line(s), no error or stopped line)`,
	);
}

window.readRunResponse = readRunResponse;
