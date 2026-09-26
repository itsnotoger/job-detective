/**
 * utils.d.ts — shared utilities (utils.js).
 *
 * The raw-error extractor. Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

// Utils
/**
 * Extract a raw error message from a failed fetch Response (utils.js): the
 * parsed JSON's `error` field when present and non-empty, else the raw
 * response body text, else the HTTP status. Never a generic fallback — the
 * caller shows the result verbatim (raw details, no obfuscation).
 */
declare function extractErrorMessage(response: Response): Promise<string>;

// --- Window augmentation (utils) ---
declare interface Window {
	// Utils
	extractErrorMessage(response: Response): Promise<string>;
}
