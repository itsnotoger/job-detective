/**
 * Loud inline diagnostic for a failed conversation region. Always visible
 * (NOT dev-gated) — a repair signal for the real user — and report-only: it
 * shows what's there, it does not repair the region.
 * @param nodes
 * @param err
 */
declare function appendTurnDiagnostic(
	nodes: Array<Message | [string, number]>,
	err: unknown,
): void;
/**
 * Append one chat-flow synthetic staleness-notice node as a standalone block.
 * Rendered fully when `JD.state.developerMode` is true; no DOM is emitted at
 * all when false.
 * @param node
 * @returns the rendered node's id.
 */
declare function appendNotice(node: Message): string;
/**
 * Split a synthetic notice's text block into preamble and raw marker lines.
 * Shared call sites: the chat-flow standalone block (appendNotice, this
 * module) and the in-card branch-flow notice (render_turn.js, render_cards.js).
 * @param node
 */
declare function splitNoticeContent(node: Message): {
	preamble: string;
	markerLines: string[];
};
/**
 * Build the notice body element for a synthetic notice. Shared call sites:
 * the chat-flow standalone block (this module) and the in-card branch-flow
 * notice (render_turn.js, render_cards.js).
 * @param parts
 */
declare function buildNoticeBody(parts: {
	preamble: string;
	markerLines: string[];
}): HTMLDivElement | null;
declare function appendError(text: string): void;
/**
 * Append a neutral inline notice (gray, not red) for explicit but
 * non-failure endings; see the render_notices.js implementation.
 * @param text
 */
declare function appendInfo(text: string): void;
/**
 * Ensure the in-flight guard bubble is showing for `convId`; the at-most-one
 * invariant is tracked on `JD.state.guardBubbleFor` (state.js).
 */
declare function showInflightGuard(convId: string): void;
declare function clearInflightGuard(convId: string): void;
declare function showError(
	messageId: string,
	text: string,
	branchFn?: (() => void) | null,
): void;
declare function hideError(messageId: string): void;

declare interface Window {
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
