/**
 * conversation_validation.d.ts — read-only conversation validation
 * (conversation_validation.js).
 *
 * The `GET /conversations/:id/validate` report types (0051/0055) and the
 * openValidation entry point. Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

// --- Conversation validation (0051) ---

/**
 * One violation reported by `GET /conversations/:id/validate` (0051,
 * rescope 0055 Inc 1). `type` is a SEMANTIC KEY with three live kinds:
 * `invariant` (structural safety net — indicates a backend bug),
 * `misplaced_notice` (a staleness notice attached to an assistant message
 * instead of a user message — a non-optimal legacy ordering, not a blocker),
 * `notice_leaf` (a synthetic run-boundary notice whose run was deleted,
 * leaving it a leaf — the conversation cannot continue from here; blocks
 * generation on the active path). All English copy is frontend-owned
 * (`VIOLATION_COPY`, keyed by `type`) — the backend sends no display text.
 * The backend collapses IDENTICAL violations (same `type` + `level` +
 * `on_active_path`) into one entry carrying `count` (0112 item 8) — so the
 * panel's total must SUM the counts, and `node_id` is the first
 * (representative) node of the collapsed group.
 */
/**
 * Severity of a validation violation (0082 Stage 2): `error` is a real
 * structural problem, `warning` is non-blocking — the conversation still
 * renders and works normally.
 */
type Severity = "error" | "warning";
interface JDViolation {
	type: "invariant" | "misplaced_notice" | "notice_leaf";
	node_id: string;
	/** True when the violating node sits on the active path (the urgent one). */
	on_active_path: boolean;
	/** Severity level surfaced as an additive badge in the validation panel. */
	level: Severity;
	/**
	 * How many identical violations (same `type` + `level` + `on_active_path`)
	 * were collapsed into this entry (0112 item 8); 1 when not collapsed.
	 */
	count: number;
}

/**
 * One entry of `VIOLATION_COPY` (0055 Inc 1): the frontend-owned English
 * copy for one violation type — the row's `label`, the `description`, and
 * the `solutions` list. Each solution is `{ text, available }`: `text` is
 * the line the user reads and acts on via the normal UI (the panel offers
 * no fix actions), and `available: false` means the UI can't do it yet —
 * the line is still shown, but dimmed with a "(not yet)" marker.
 */
interface JDViolationCopy {
	label: string;
	description: string;
	solutions: Array<{ text: string; available: boolean }>;
}

/**
 * `GET /conversations/:id/validate` (0051) response — report-only, applies
 * nothing. A clean conversation returns `violations: []`; an empty
 * conversation is NOT a violation and also returns `violations: []`.
 */
interface JDValidateResponse {
	violations: Array<JDViolation>;
}

// Validation
/**
 * Read-only validation (0055 Inc 1): GET /conversations/:id/validate and
 * render the violations in a `.validation-panel` (refreshed in place when
 * already open — never stacked): translated label + node snippet +
 * translated description + solutions as plain text (no fix actions).
 */
declare function openValidation(): Promise<void>;

// --- Window augmentation (conversation validation) ---
declare interface Window {
	// Validation
	openValidation(): Promise<void>;
}
