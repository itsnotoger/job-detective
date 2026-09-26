/**
 * branching.d.ts — edit ops + navigation (branching.js).
 *
 * Branch/fork, sibling navigation, the conversation-id setter, and the
 * navigation view-flush cancel. Pulled into the program by `global.d.ts`
 * via a triple-slash reference.
 */

// Branching
declare function setConversationId(id: string): void;
declare function branchMessage(messageId: string): Promise<void>;
declare function forkConversation(messageId: string): Promise<void>;
declare function navigateBranch(messageId: string, direction: number): void;
/**
 * Cancel any pending navigation view-flush and invalidate any in-flight one.
 * Called by edit ops and conversation switches the moment an authoritative
 * sync begins, so a stale navigation write can't race the op's sync.
 */
declare function cancelViewFlush(): void;

// --- Window augmentation (branching) ---
declare interface Window {
	// Branching
	setConversationId(id: string): void;
	branchMessage(messageId: string): Promise<void>;
	forkConversation(messageId: string): Promise<void>;
	navigateBranch(messageId: string, direction: number): void;
	cancelViewFlush(): void;
}
