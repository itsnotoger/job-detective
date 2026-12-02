/**
 * Prefers the parsed JSON object's `details` then `error` field (the app's
 * backend error shape); the result is shown verbatim by the caller, never a
 * generic fallback.
 */
declare function extractErrorMessage(response: Response): Promise<string>;

/**
 * Null is the caller's concern (no pill at all).
 */
declare function formatCalibrationProvenance(createdBy: string): {
	label: string;
	title: string;
};

/**
 * An EXPLICIT, user-initiated stop — a distinguishable terminal, NOT a
 * failure. The caller must NOT restore the input: it clears it, shows a
 * neutral notice (no error bubble), and does the final sync.
 */
declare class RunStoppedError extends Error {
	/**
	 * The explicit constructor (matching utils.js). Without it the declared
	 * class would inherit `Error`'s `(message?: string)` ctor, and the
	 * `window.RunStoppedError = RunStoppedError` assignment in utils.js would
	 * fail the `typeof` compatibility check (TS2719 — two different types
	 * with the same name).
	 */
	constructor(seq: number);
	readonly seq: number;
}

/**
 * The run's stream ended in an ERROR line (a provider or transport failure
 * mid-run). `message` carries the raw detail; `conversationId` is the error
 * line's `conversation_id` (null when the line predates the field) — for a
 * NEW chat that is the only place the backend-minted id reaches the client,
 * so the caller keys its U11 record off it.
 */
declare class RunFailedError extends Error {
	/**
	 * The explicit constructor (matching utils.js). Without it the declared
	 * class would inherit `Error`'s `(message?: string)` ctor, and the
	 * `window.RunFailedError = RunFailedError` assignment in utils.js would
	 * fail the `typeof` compatibility check (TS2719 — two different types
	 * with the same name).
	 */
	constructor(detail: string, conversationId: string | null);
	readonly conversationId: string | null;
}

/**
 * A request timed out against the jdFetch helper's configured limit —
 * wall-clock for a plain request, idle (no data for `limit`) for a streaming
 * one. Carries raw detail (which request, elapsed, configured value) in its
 * `message`. `name` is "JDTimeoutError", distinct from "AbortError" so an
 * explicit user Stop (a plain AbortError) is never misreported as a timeout.
 */
declare class JDTimeoutError extends Error {
	constructor(detail: string);
}

/**
 * Honest run-failure label (plan 0147): the run's OWN failure text, verbatim,
 * for RunFailedError ("run failed: <detail>") and JDTimeoutError (raw timeout
 * detail); every other error gets an "Error: " prefix so the record never
 * pretends to be the run's own words.
 */
declare function runFailureText(err: unknown): string;

/**
 * Consume an NDJSON run-response stream to completion (utils.js): the chat,
 * branch, and continue run endpoints stream `{"type":"message",...}` lines
 * (each relayed persisted row — the full DB row), then a final line WITHOUT
 * a `type` field — the success terminal: the full run response
 * (endpoint-specific; resolves). Each relayed row is passed to the optional
 * `onMessage` callback (live incremental placement). A non-terminal
 * `{"type":"status","stage":"started"}` line — the provider-activity signal
 * — fires the optional `onStatus` callback, receiving the parsed status line
 * (the line carries the branch run's provisional `node`, which the branch op
 * adopts by id — the client-side mint is retired); the run CONTINUES after
 * it. Returns the parsed completion line (cast by the caller, which knows
 * the endpoint's shape). A `stopped` terminal throws a RunStoppedError; an
 * `error` terminal throws a RunFailedError carrying the line's detail and
 * `conversation_id`.
 */
declare function readRunResponse<T>(
	response: Response,
	onMessage?: (row: JDWireMessage) => void,
	onStatus?: (status: JDGenerationStreamLine) => void,
): Promise<T>;

/**
 * Record one failed request against the endpoint's failure streak (utils.js).
 * First failure of the streak: full detail (status + body). Every subsequent
 * failure: one static line, a pure function of endpoint + condition, so Chrome
 * stacks the repeats (×N); a condition change starts a new stack.
 * @param endpoint the label used in the log lines (e.g. "GET /generations")
 * @param condition the short condition string (e.g. "HTTP 500", "non-JSON response")
 * @param detail raw detail, logged only on the first failure of the streak
 * @param silent true when the browser already logged this failure (network level — the stackable `GET <url> net::ERR_*` line)
 */
declare function recordRequestFailure(
	endpoint: string,
	condition: string,
	detail: unknown,
	silent: boolean,
): void;

/**
 * Record one successful request against the endpoint's failure streak
 * (utils.js). On the first success after ≥1 failure, log exactly one recovery
 * line (with the count) and reset the streak to 0.
 * @param endpoint the same label passed to recordRequestFailure
 */
declare function recordRequestSuccess(endpoint: string): void;

/**
 * fetch wrapper (utils.js) that enforces the configured timeout and composes
 * with a caller-supplied AbortController (user Stop, relay detach). `opts.streaming`
 * selects the limit's semantics: plain = wall-clock from call to response
 * headers; streaming = idle (reset on every received body chunk) and does NOT
 * cap the stream's total wall-clock. A user Stop aborts promptly with a plain
 * AbortError (name "AbortError") and is never reported as a timeout; a timeout
 * rejects with a JDTimeoutError carrying raw detail.
 * @param opts `{ streaming?: boolean }` — idle-timeout mode for streaming bodies.
 */
declare function jdFetch(
	input: RequestInfo | URL,
	init?: RequestInit,
	opts?: { streaming?: boolean },
): Promise<Response>;

declare interface Window {
	escapeHtml(str: string): string;
	jdFetch(
		input: RequestInfo | URL,
		init?: RequestInit,
		opts?: { streaming?: boolean },
	): Promise<Response>;
	JDTimeoutError: typeof JDTimeoutError;
	extractErrorMessage(response: Response): Promise<string>;
	formatCalibrationProvenance(createdBy: string): {
		label: string;
		title: string;
	};
	readRunResponse<T>(
		response: Response,
		onMessage?: (row: JDWireMessage) => void,
		onStatus?: (status: JDGenerationStreamLine) => void,
	): Promise<T>;
	recordRequestFailure(
		endpoint: string,
		condition: string,
		detail: unknown,
		silent: boolean,
	): void;
	recordRequestSuccess(endpoint: string): void;
	RunStoppedError: typeof RunStoppedError;
	RunFailedError: typeof RunFailedError;
	runFailureText(err: unknown): string;
}
