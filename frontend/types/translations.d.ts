/**
 * translations.d.ts — frontend-owned copy (translations.js).
 *
 * The validation violation copy table and the node-snippet formatter.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// Validation copy (0055 Inc 1)
/**
 * `window.VIOLATION_COPY` (translations.js): the frontend-owned English copy
 * for the read-only validation flow, keyed by the backend's semantic
 * violation `type`.
 */
declare const VIOLATION_COPY: {
	childless_u: JDViolationCopy;
	truncated_run: JDViolationCopy;
	invariant: JDViolationCopy;
	misplaced_notice: JDViolationCopy;
	notice_leaf: JDViolationCopy;
};
/**
 * Display snippet for a violating node (0055 Inc 1): the first 40 chars of
 * the message's plain text (plus a trailing "…" when the text was longer),
 * or the node id (uuid) itself when no such message exists or it has no
 * text.
 * @param nodeId — the violation's node id
 */
declare function violationSnippet(nodeId: string): string;

// --- Window augmentation (validation copy) ---
declare interface Window {
	// Validation copy (0055 Inc 1)
	VIOLATION_COPY: {
		childless_u: JDViolationCopy;
		truncated_run: JDViolationCopy;
		invariant: JDViolationCopy;
		misplaced_notice: JDViolationCopy;
		notice_leaf: JDViolationCopy;
	};
	violationSnippet(nodeId: string): string;
}
