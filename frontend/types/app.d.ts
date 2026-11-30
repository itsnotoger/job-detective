/** app.d.ts — app shell + backend config (app.js, config.js). */

declare function api(path: string): string;
declare function createNewConversation(): void;
/**
 * Reset the conversation view to a fresh empty state. Does NOT switch views
 * or refresh the sidebar — the caller owns those.
 */
declare function resetConversationState(): void;
/**
 * Recompute the Send button's enabled state: enabled iff a model is
 * available AND the open conversation is not in-flight.
 * @param enabled — model availability.
 */
declare function setConnectivity(
	status: "checking" | "ok" | "err",
	detail: string,
): void;
declare function setSendEnabled(enabled: boolean): void;
declare function switchView(
	viewId:
		| "conversation"
		| "applications"
		| "background"
		| "insights"
		| "data-explorer",
): void;

declare interface Window {
	api(path: string): string;
	BACKEND_URL: string;
	REQUEST_TIMEOUT_SECS: number;
	__JD_CONFIG__: JDConfig | undefined;
	createNewConversation(): void;
	resetConversationState(): void;
	setConnectivity(status: "checking" | "ok" | "err", detail: string): void;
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
