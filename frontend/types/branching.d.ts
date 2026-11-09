/** branching.d.ts — edit ops + navigation (branching.js). */

declare function setConversationId(id: string): void;
declare function branchMessage(messageId: string): Promise<void>;
declare function forkConversation(messageId: string): Promise<void>;
declare function navigateBranch(messageId: string, direction: number): void;
/**
 * Cancel any pending navigation view-flush and invalidate any in-flight one
 * (epoch), so a stale navigation write can't race the op's authoritative sync.
 */
declare function cancelViewFlush(): void;
/**
 * Persist the current navigation view immediately (PUT /view, no debounce),
 * invalidating any pending debounced flush first. Called at generation
 * terminals so the user's CURRENT navigation is stored before the
 * authoritative sync re-reads the stored view.
 */
declare function persistViewNow(convId: string): Promise<void>;
/**
 * Best-effort keepalive PUT flush of the current bvcv map on page hide —
 * durably persists the last navigation, which the debounced flushView may
 * not have landed yet (the reload-edge fix). Never throws (the page is
 * going away).
 */
declare function flushViewOnPagehide(): void;

declare interface Window {
	setConversationId(id: string): void;
	branchMessage(messageId: string): Promise<void>;
	forkConversation(messageId: string): Promise<void>;
	navigateBranch(messageId: string, direction: number): void;
	cancelViewFlush(): void;
	persistViewNow(convId: string): Promise<void>;
	flushViewOnPagehide(): void;
}
