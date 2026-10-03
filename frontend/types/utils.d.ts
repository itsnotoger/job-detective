/**
 * utils.d.ts — shared utilities (utils.js).
 *
 * The raw-error extractor and the NDJSON run-stream consumer. Pulled into
 * the program by `global.d.ts` via a triple-slash reference.
 */

// Utils
/**
 * Extract a raw error message from a failed fetch Response (utils.js): the
 * parsed JSON's `error` field when present and non-empty, else the raw
 * response body text, else the HTTP status. Never a generic fallback — the
 * caller shows the result verbatim (raw details, no obfuscation).
 */
declare function extractErrorMessage(response: Response): Promise<string>;

/**
 * Consume an NDJSON run-response stream to completion (utils.js): the chat
 * and branch run endpoints stream `{"type":"message",...}` lines, then
 * either a terminal `{"type":"error","error":...}` line (no completion
 * follows) or a final line WITHOUT a `type` field — the full run response.
 * Returns the parsed completion line; throws with the raw error detail when
 * the stream terminated on an error line, or with the observed line count
 * when it ended without a completion. Never a generic fallback — the caller
 * shows the message verbatim.
 */
// biome-ignore lint/suspicious/noExplicitAny: completion line is endpoint-specific (chat vs branch); same untyped-JSON status as the prior response.json()
declare function readRunResponse(response: Response): Promise<any>;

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
	// biome-ignore lint/suspicious/noExplicitAny: see readRunResponse above
	readRunResponse(response: Response): Promise<any>;
}
