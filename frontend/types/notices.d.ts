/**
 * notices.d.ts — staleness-notice rendering (render_notices.js).
 *
 * The synthetic staleness-notice block (chat-flow + branch-flow), the render
 * failure diagnostic, the per-message error display, and the in-flight guard
 * bubble (plan 0111 D3). Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

// Notices (render_notices.js)
/**
 * Render a loud inline diagnostic for a conversation region that failed to
 * render (plan 0082 Stage 1): the region's nodes — one row each with `id`,
 * `role`, `content_type`, and a short content snippet — plus the thrown error
 * VERBATIM (raw — never obfuscated). Always visible (NOT dev-gated) — a
 * repair signal for the real user. A "stray" like an error bubble
 * (`data-msg-id=""`): removed by `clearMessagesExcept` on the next
 * navigation. No repair — it shows what's there; it does not re-partition,
 * re-render the broken region "correctly", or make it branchable/editable. No
 * validation button (plan 0082 Stage 2).
 * @param nodes — the region's nodes in path order, or the active-path
 * [id, variant] pairs when the node objects are not fully available (a
 * path-resolution failure).
 * @param err — the thrown value, shown verbatim.
 */
declare function appendTurnDiagnostic(
	nodes: Array<Message | [string, number]>,
	err: unknown,
): void;
/**
 * Append ONE chat-flow synthetic staleness-notice node (run_id NULL, 0081
 * follow-up) as a STANDALONE amber block between the user card and the
 * assistant card — NOT a card: no chrome, no actions.
 * Rendered fully (preamble + the raw @@jd-app marker lines) when
 * `JD.state.developerMode` is true; no DOM is emitted at all when false
 * (hidden). The node's single text block carries a human-readable preamble
 * plus one marker line per stale/removed app. The branch-flow INTERIOR
 * notice (a run member hanging between the U node and the run head) does
 * NOT come through here — `appendTurn` renders it inside the assistant
 * card (plan 0078 F2).
 * @param node — the synthetic node (run_id NULL).
 * @returns the rendered node's id.
 */
declare function appendNotice(node: Message): string;
/**
 * Split a synthetic notice's single text block into the human-readable
 * preamble and the raw marker lines (plan 0078 F2: shared by the chat-flow
 * standalone block (0081 follow-up) and the in-card branch-flow notice).
 * Marker lines are exactly the lines whose trimmed form starts with
 * `@@jd-app `. (render_notices.js — also called from render.js's
 * `appendTurn` for the in-card branch-flow notice.)
 */
declare function splitNoticeContent(node: Message): {
	preamble: string;
	markerLines: string[];
};
/**
 * Build the notice BODY element (the preamble div + the raw marker-lines
 * block) for a synthetic notice; returns null when there is nothing to show.
 * (render_notices.js — also called from render.js's `appendTurn`.)
 */
declare function buildNoticeBody(parts: {
	preamble: string;
	markerLines: string[];
}): HTMLDivElement | null;
declare function appendError(text: string): void;
/**
 * Append a NEUTRAL inline notice — the same stray-bubble shape as
 * `appendError` (`data-msg-id=""`, wiped by `clearMessagesExcept` on the
 * next navigation), but gray — for endings that are explicit but NOT
 * failures (plan 0111 Inc 4, D5: a stopped generation). Callers append it
 * AFTER the re-sync that re-renders (a notice appended before the re-render
 * would be wiped by it).
 * @param text
 */
declare function appendInfo(text: string): void;
/**
 * Ensure the in-flight guard bubble is showing for `convId` (plan 0111 D3):
 * at most one such bubble exists at a time, scoped to the conversation it
 * refers to (`JD.state.guardBubbleFor`); no-op when a bubble for the same
 * conversation is already shown. A stray (`data-msg-id=""`): removed by
 * `clearMessagesExcept` on the next navigation, re-added on demand.
 */
declare function showInflightGuard(convId: string): void;
/**
 * Clear the in-flight guard bubble, but only when it refers to `convId`
 * (plan 0111 D3): each generation's finally calls this with its own
 * captured conversation id, so a late-finishing generation never removes a
 * bubble that now belongs to another conversation.
 */
declare function clearInflightGuard(convId: string): void;
declare function showError(
	messageId: string,
	text: string,
	branchFn?: (() => void) | null,
): void;
declare function hideError(messageId: string): void;

// --- Window augmentation (notices) ---
declare interface Window {
	// Notices (render_notices.js)
	appendTurnDiagnostic(
		nodes: Array<Message | [string, number]>,
		err: unknown,
	): void;
	appendNotice(node: Message): string;
	appendError(text: string): void;
	appendInfo(text: string): void;
	showInflightGuard(convId: string): void;
	clearInflightGuard(convId: string): void;
	showError(
		messageId: string,
		text: string,
		branchFn?: (() => void) | null,
	): void;
	hideError(messageId: string): void;
}
