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
/**
 * Run-failure (plan 0147): surface a generation failure for
 * `conversationId`. ALWAYS records the raw text in
 * JD.state.conversationErrors as `{ text, viewed }` — the ONLY persistent
 * error class (decision 3): `viewed` follows unseen-dot semantics (an error
 * arriving while the conversation is the open one is viewed immediately —
 * the sidebar stays clean). When the conversation is the open one, the red
 * bubble is ALSO rendered now. The record survives navigation (re-rendered
 * on open — rerenderRunFailure) and is deleted only at the explicit clear
 * moments: the next edit operation in that conversation (send/continue/
 * branch/fork op start) or a sibling switch (navigateBranch) —
 * clearRunFailure. A missing conversationId degrades to a transient red
 * bubble with no record.
 * @param conversationId
 * @param text the raw error text (never a generic fallback)
 */
declare function showRunFailure(conversationId: string, text: string): void;
/**
 * The 400 in-bubble action slot (plan 0147 D2): appended INTO the transient
 * error bubble by showTransientError — one surface, one lifecycle (the
 * wiggle covers the button too).
 */
declare interface JDErrorBubbleAction {
	label: string;
	title: string;
	onclick: () => void;
}
/**
 * Transient error (plan 0147): a red bubble for a synchronous/precondition
 * failure (a 400 rejection, a validation failure, a sync/delete/edit/stop
 * failure, a protocol error, an input precondition). NO record, never a
 * sidebar dot (decision 2). Registered under the open conversation, so the
 * next authoritative op start (clearTransientSurfaces) removes it by
 * identity, and any re-render wipes it.
 * @param text
 * @param action the 400 in-bubble action slot (appended INTO the bubble when
 * present)
 */
declare function showTransientError(
	text: string,
	action?: JDErrorBubbleAction,
): void;
/**
 * Hint (plan 0147): a neutral gray bubble for an explicit but NON-failure
 * ending (a stopped generation). NO record. Same lifecycle as a transient
 * error: cleared at op start, wiped by re-render.
 * @param text
 */
declare function showHint(text: string): void;
/**
 * Transient clear (plan 0147 + issue B): at every authoritative op start,
 * HOLD every TRANSIENT registered surface for `conversationId`
 * (transient-error, hint, validation, leftover guard bubbles) instead of
 * removing it — each stays in the DOM and the registry with a one-shot
 * grace-expiry clock (CLEAR_GRACE_MS) that fades it out and removes it. A
 * same-text re-issue within the window wiggles the held element (un-holding
 * it) rather than flashing clear→reappear; owner-side removals and re-renders
 * are still immediate. Then drop the in-progress ellipsis. No-op unless the
 * conversation is the open one. The record is NOT touched.
 * @param conversationId
 */
declare function clearTransientSurfaces(conversationId: string): void;
/**
 * Run-failure clear (plan 0147): delete the recorded generation error for
 * `conversationId` — the explicit clear moment: the next edit operation IN
 * that conversation (send/continue/branch/fork) calls this at operation
 * start, and a sibling switch (navigateBranch) calls it when the new path
 * becomes active — so a fresh failure from the operation re-records through
 * showRunFailure. Removes the recorded bubble BY IDENTITY and refreshes the
 * sidebar. No-op when there is no record.
 * @param conversationId
 */
declare function clearRunFailure(conversationId: string): void;
/**
 * Render-on-open (plan 0147): if `conversationId` has a recorded
 * run-failure, (re-)append its bubble, mark the record viewed (the sidebar
 * error status clears), and refresh the sidebar. The record is KEPT. No-op
 * when there is no record.
 * @param conversationId
 */
declare function rerenderRunFailure(conversationId: string): void;
/**
 * Register an EXISTING element as a clearable transient surface for
 * `conversationId` — the escape hatch for surfaces the framework does not
 * build itself (the validation panel, the in-flight guard bubble). A
 * leftover registered surface is swept at the next op start
 * (clearTransientSurfaces); unregistered elements are never swept
 * (identity-based clearing, decision 5). No-op without a conversation id.
 * @param conversationId null is a no-op (no open conversation)
 * @param el
 * @param text the surface's trimmed text (defaults to the element's own
 * textContent; the wiggle-on-duplicate key)
 */
declare function registerTransientSurface(
	conversationId: string | null,
	el: HTMLElement,
	text?: string,
): void;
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
	showRunFailure(conversationId: string, text: string): void;
	showTransientError(text: string, action?: JDErrorBubbleAction): void;
	showHint(text: string): void;
	clearTransientSurfaces(conversationId: string): void;
	clearRunFailure(conversationId: string): void;
	rerenderRunFailure(conversationId: string): void;
	registerTransientSurface(
		conversationId: string | null,
		el: HTMLElement,
		text?: string,
	): void;
	showInflightGuard(convId: string): void;
	clearInflightGuard(convId: string): void;
	showError(
		messageId: string,
		text: string,
		branchFn?: (() => void) | null,
	): void;
	hideError(messageId: string): void;
}
