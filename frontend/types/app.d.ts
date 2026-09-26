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
 * by flows that lose the open conversation under them (e.g. a 0035 delete
 * cascade). Does NOT switch views or refresh the sidebar.
 */
declare function resetConversationState(): void;
declare function switchView(
	viewId:
		| "conversation"
		| "applications"
		| "background"
		| "insights"
		| "data-explorer"
		| "calibration",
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
	switchView(
		viewId:
			| "conversation"
			| "applications"
			| "background"
			| "insights"
			| "data-explorer"
			| "calibration",
	): void;
}
