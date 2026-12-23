declare function api(path: string): string;
declare function createNewConversation(): void;
/** Does not switch views or refresh the sidebar - callers own navigation. */
declare function resetConversationState(): void;
declare function updateToolToggles(): void;
/**
 * @param enabled - model availability.
 */
declare function setConnectivity(
	status: "checking" | "ok" | "err",
	detail: string,
	tooltip: string,
): void;
declare function setSendEnabled(enabled: boolean): void;
/**
 * Never throws: every failure mode resolves { ok: false, detail } with the
 * raw error text. Polled by the connection gate while the backend is down.
 */
declare function checkConnectivity(): Promise<JDConnectivityResult>;
declare function checkProviderConnectivity(): Promise<JDProviderProbeResult>;
/**
 * The single write channel for the composer field: native field-sizing
 * (chat.css) owns the box; never add JS height code.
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

// Without this declaration, TypeScript infers a non-optional property type
// from the first assignment (test/jdfetch_timeout_test.js), which breaks
// later `window.__JD_CONFIG__ = undefined` assignments
// (test/connection_gate_dom_test.js).
declare var __JD_CONFIG__: JDConfig | undefined;

declare interface Window {
	api(path: string): string;
	BACKEND_URL: string;
	REQUEST_TIMEOUT_SECS: number;
	__JD_CONFIG__: JDConfig | undefined;
	/**
	 * State A flag: true when .jd-config.js is missing or
	 * incomplete, i.e. setup never ran. Set by config.js at script-eval
	 * time; app.js mounts the static connection gate on it.
	 */
	__JD_SETUP_MISSING__: boolean;
	checkConnectivity(): Promise<JDConnectivityResult>;
	checkProviderConnectivity(): Promise<JDProviderProbeResult>;
	createNewConversation(): void;
	resetConversationState(): void;
	updateToolToggles(): void;
	setConnectivity(
		status: "checking" | "ok" | "err",
		detail: string,
		tooltip: string,
	): void;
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
