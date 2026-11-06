/**
 * app.d.ts — app shell + backend config (app.js, config.js).
 *
 * View switching, conversation-id channel, and the backend API helper.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// App
declare function api(path: string): string;
declare function createNewConversation(): void;
/**
 * Reset the conversation view to a fresh empty state (id/model channels,
 * message tree, bvcv, header model + job displays). Shared by "New Chat" and
 * by the applications list's Chat action when the job has no linked
 * conversation (which starts a fresh one). Does NOT switch views or
 * refresh the sidebar.
 */
declare function resetConversationState(): void;
/**
 * Authoritatively recompute the Send button's enabled state (plan 0111 D2):
 * enabled iff a model is available AND the open conversation (the
 * #current-conversation-id input) is not in the per-conversation in-flight
 * set. Re-evaluated on model changes, on navigation, and at every
 * generation's start and finally.
 * @param enabled — model availability.
 */
declare function setSendEnabled(enabled: boolean): void;
declare function switchView(
	viewId:
		| "conversation"
		| "applications"
		| "background"
		| "insights"
		| "data-explorer",
): void;

// --- Window augmentation (app shell + backend config) ---
declare interface Window {
	// Backend API helper
	api(path: string): string;
	BACKEND_URL: string;

	// Config injected by .jd-config.js
	__JD_CONFIG__: JDConfig | undefined;

	// App
	createNewConversation(): void;
	resetConversationState(): void;
	setSendEnabled(enabled: boolean): void;
	switchView(
		viewId:
			| "conversation"
			| "applications"
			| "background"
			| "insights"
			| "data-explorer",
	): void;
}
