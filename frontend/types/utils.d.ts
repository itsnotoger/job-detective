/**
 * utils.d.ts — shared utilities (utils.js).
 *
 * The raw-error extractor and the NDJSON run-stream consumer. Pulled into
 * the program by `global.d.ts` via a triple-slash reference.
 */

// Utils
/**
 * Extract a raw error message from a failed fetch Response (utils.js):
 * reads the body ONCE (a single read — a double read throws a DOM TypeError
 * on an already-consumed body), preferring the parsed JSON object's
 * `details` then `error` field (the app's error shape), else the trimmed raw
 * body text (e.g. axum's plain-text extractor rejections), else the HTTP
 * status. Never a generic fallback — the caller shows the result verbatim
 * (raw details, no obfuscation).
 */
declare function extractErrorMessage(response: Response): Promise<string>;

/**
 * Format a provenance (created_by / derived_from_model) value for a pill
 * (utils.js; plan 0127 Inc 2, moved from calibration.js in the 0128
 * follow-up — shared with the background page's provenance pill): 'user'
 * and 'test' render raw (no tooltip); a provider model id renders the
 * model's name when known (raw id fallback) with the raw id as the
 * tooltip. Null is the caller's concern (no pill at all).
 */
declare function formatCalibrationProvenance(createdBy: string): {
	label: string;
	title: string;
};

/**
 * Thrown by `readRunResponse` on a `{"type":"stopped"}` terminal (utils.js,
 * plan 0111 Inc 4, D5): an EXPLICIT, user-initiated stop — the in-flight LLM
 * call was aborted and the run ended at a RESUMABLE leaf (Continue resumes
 * it). A distinguishable terminal, NOT a failure: the caller does the
 * in-flight cleanup + final sync (bvcv repair) and shows a neutral notice —
 * no error bubble, no input restore. (The type-less final COMPLETES the run
 * — the success path; the `error` line is a genuine failure — raw detail.)
 */
declare class RunStoppedError extends Error {
	/**
	 * The explicit constructor (matching utils.js). Without it the declared
	 * class would inherit `Error`'s `(message?: string)` ctor, and the
	 * `window.RunStoppedError = RunStoppedError` assignment in utils.js would
	 * fail the `typeof` compatibility check (TS2719 — two different types
	 * with the same name).
	 */
	constructor(seq: number);
	/** The terminal line's seq. */
	readonly seq: number;
}

/**
 * Consume an NDJSON run-response stream to completion (utils.js): the chat,
 * branch, and continue run endpoints stream `{"type":"message",...}` lines
 * (each relayed persisted row — plan 0099 O7-enrich), then exactly one
 * terminal shape (plan 0111 Inc 4, D5): a final line WITHOUT a `type` field
 * — the full run response (endpoint-specific; resolves), a terminal
 * `{"type":"error","error":...}` line (a mid-run failure; throws a plain
 * Error with the raw detail), or a terminal `{"type":"stopped","seq":N}`
 * line (an explicit stop; throws `RunStoppedError` — a neutral ending, not
 * a failure). Each relayed row is passed to the optional `onMessage`
 * callback (live incremental placement, plan 0099 increment 4). A
 * non-terminal `{"type":"status","stage":"started"}` line (plan 0114 Inc 1,
 * D2) — the provider-activity signal — fires the optional `onStatus`
 * callback, receiving the parsed status line (plan 0123 Inc 4, Option B: the
 * line carries the branch run's provisional `node`, which the branch op adopts
 * by id — the client-side mint is retired); the run CONTINUES after it.
 * Returns the parsed completion line (cast by the caller, which knows the
 * endpoint's shape); throws with the observed line count when the stream ended
 * without a terminal. Never a generic fallback — the caller shows the message
 * verbatim.
 */
declare function readRunResponse<T>(
	response: Response,
	onMessage?: (row: JDWireMessage) => void,
	onStatus?: (status: JDGenerationStreamLine) => void,
): Promise<T>;

// --- Web lib augmentation (utils) ---
// The Web spec defines `stream` on TextDecoderOptions (multi-byte-safe
// decoding across chunk boundaries); deno's lib types lag the spec.
declare interface TextDecoderOptions {
	stream?: boolean;
}

// --- Window augmentation (utils) ---
declare interface Window {
	// Utils
	extractErrorMessage(response: Response): Promise<string>;
	formatCalibrationProvenance(createdBy: string): {
		label: string;
		title: string;
	};
	readRunResponse<T>(
		response: Response,
		onMessage?: (row: JDWireMessage) => void,
		onStatus?: (status: JDGenerationStreamLine) => void,
	): Promise<T>;
	RunStoppedError: typeof RunStoppedError;
}
