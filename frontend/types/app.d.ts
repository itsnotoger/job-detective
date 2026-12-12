/** app.d.ts - app shell + backend config (app.js, config.js). */

declare function api(path: string): string;
declare function createNewConversation(): void;
/**
 * Reset the conversation view to a fresh empty state. Does NOT switch views
 * or refresh the sidebar - the caller owns those.
 */
declare function resetConversationState(): void;
/**
 * Recompute the Send button's enabled state: enabled iff a model is
 * available AND the open conversation is not in-flight.
 * @param enabled - model availability.
 */
declare function setConnectivity(
	status: "checking" | "ok" | "err",
	detail: string,
): void;
declare function setSendEnabled(enabled: boolean): void;
/**
 * One-time health ping of GET / (plan 0159). Never throws: every failure
 * mode resolves { ok: false, detail } with the raw error text.
 */
declare function checkConnectivity(): Promise<JDConnectivityResult>;
/**
 * The single write channel for the composer field: set the value. The
 * field's box resizes itself natively (chat.css field-sizing: content
 * with pinned line metrics), so a programmatic edit grows and shrinks the
 * field exactly like a user keystroke (the U-node clear, the Insights
 * prefill) with no JS height call.
 * @param value the exact value to set.
 */
declare function setMessageInputValue(value: string): void;
declare function switchView(
	viewId:
		| "conversation"
		| "applications"
		| "background"
		| "insights"
		| "data-explorer",
): void;

// Ambient global declaration for the config object. Without it, TypeScript
// infers the property type from the first assignment it sees (see
// test/jdfetch_timeout_test.js), producing a non-optional type that
// intersects with Window's `JDConfig | undefined` and drops `undefined`,
// which breaks later `window.__JD_CONFIG__ = undefined` assignments.
declare var __JD_CONFIG__: JDConfig | undefined;

declare interface Window {
	api(path: string): string;
	BACKEND_URL: string;
	REQUEST_TIMEOUT_SECS: number;
	__JD_CONFIG__: JDConfig | undefined;
	/**
	 * Plan 0159 State A flag: true when .jd-config.js is missing or
	 * incomplete, i.e. setup never ran. Set by config.js at script-eval
	 * time; app.js mounts the static connection gate on it.
	 */
	__JD_SETUP_MISSING__: boolean;
	checkConnectivity(): Promise<JDConnectivityResult>;
	createNewConversation(): void;
	resetConversationState(): void;
	setConnectivity(status: "checking" | "ok" | "err", detail: string): void;
	setMessageInputValue(value: string): void;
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
