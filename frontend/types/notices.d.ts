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
 * U11: surface a generation error for `conversationId` in the right place —
 * ALWAYS record the raw text in JD.state.conversationErrors
 * (recordConversationError), and ALSO render the red bubble now when the
 * conversation is the open one (which marks the record viewed immediately —
 * the user is looking at it, so the sidebar stays clean). The record is
 * deleted by the next edit operation in that conversation or a sibling
 * switch (clearConversationError).
 * @param conversationId
 * @param text the raw error text (never a generic fallback)
 */
declare function appendConversationError(
	conversationId: string,
	text: string,
): void;
/**
 * U11: record a raw generation error for `conversationId` in
 * JD.state.conversationErrors as `{ text, viewed }` and refresh the sidebar.
 * `viewed` follows unseen-dot semantics: the sidebar error status (raw text
 * as a tooltip) is shown only while the conversation is not yet viewed — an
 * error arriving while the conversation is the open one is viewed
 * immediately. The record persists across navigation (opening the
 * conversation re-renders the bubble and marks it viewed WITHOUT deleting
 * it); the next edit operation in that conversation (send/continue/branch/
 * fork) or a sibling switch (navigateBranch) deletes it
 * (clearConversationError).
 * @param conversationId
 * @param text the raw error text
 */
declare function recordConversationError(
	conversationId: string,
	text: string,
): void;
/**
 * U11: clear the recorded generation error for `conversationId` — the
 * deferred clear moment: the next edit operation IN that conversation
 * (send/continue/branch/fork) calls this at operation start, and a sibling
 * switch (navigateBranch) calls it when the new path becomes active. When
 * the conversation is the open one, the rendered error bubble(s)
 * (`.conversation-error-bubble`) are removed from the live DOM too. No-op
 * when there is no record.
 * @param conversationId
 */
declare function clearConversationError(conversationId: string): void;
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
	appendConversationError(conversationId: string, text: string): void;
	recordConversationError(conversationId: string, text: string): void;
	clearConversationError(conversationId: string): void;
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
