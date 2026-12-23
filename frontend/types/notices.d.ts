/**
 * @param nodes
 * @param err
 */
declare function appendTurnDiagnostic(
	nodes: Array<Message | [string, number]>,
	err: unknown,
): void;
/**
 * @param node
 * @returns the rendered node's id.
 */
declare function appendNotice(node: Message): string;
/**
 * @param node
 */
declare function splitNoticeContent(node: Message): {
	preamble: string;
	markerLines: string[];
};
/**
 * @param parts
 */
declare function buildNoticeBody(parts: {
	preamble: string;
	markerLines: string[];
}): HTMLDivElement | null;
/**
 * @param conversationId
 * @param text the raw error text (never a generic fallback)
 */
declare function showRunFailure(conversationId: string, text: string): void;
declare interface JDErrorBubbleAction {
	label: string;
	title: string;
	onclick: () => void;
}
/**
 * @param text
 * @param action the 400 in-bubble action slot (appended INTO the bubble when
 * present)
 */
declare function showTransientError(
	text: string,
	action?: JDErrorBubbleAction,
): void;
/**
 * @param text
 */
declare function showHint(text: string): void;
/**
 * @param conversationId
 */
declare function clearTransientSurfaces(conversationId: string): void;
/**
 * @param convId
 */
declare function armHoldExpiry(convId: string): void;
/**
 * @param conversationId
 */
declare function clearRunFailure(conversationId: string): void;
declare function clearRunFailureOnSuccess(conversationId: string): void;
/**
 * @param conversationId
 */
declare function rerenderRunFailure(conversationId: string): void;
/**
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
	armHoldExpiry(convId: string): void;
	clearRunFailure(conversationId: string): void;
	clearRunFailureOnSuccess(conversationId: string): void;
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
