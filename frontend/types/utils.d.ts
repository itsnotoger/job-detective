declare function extractErrorMessage(response: Response): Promise<string>;

declare function formatCalibrationProvenance(createdBy: string): {
	label: string;
	title: string;
};

/**
 * An explicit, user-initiated stop - a distinguishable terminal, not a
 * failure. The caller must not restore the input: it clears it, shows a
 * neutral notice, and does the final sync.
 */
declare class RunStoppedError extends Error {
	constructor(seq: number);
	readonly seq: number;
}

/**
 * The run's stream ended in an error line (a provider or transport failure
 * mid-run). `message` carries the raw detail; `conversationId` is the error
 * line's `conversation_id` (null when the line predates the field) - for a
 * new chat, the error line is the only place the backend-minted id reaches
 * the client.
 */
declare class RunFailedError extends Error {
	constructor(detail: string, conversationId: string | null);
	readonly conversationId: string | null;
}

declare class JDTimeoutError extends Error {
	constructor(detail: string);
}

declare function runFailureText(err: unknown): string;

/**
 * Consume an NDJSON run-response stream to completion: relayed message lines
 * are full persisted DB rows; status lines do not terminate the run; the
 * branch op adopts the backend-minted provisional node by id (home:
 * frontend/branching.js:41-50, adoptBranchNode).
 */
declare function readRunResponse<T>(
	response: Response,
	onMessage?: (row: JDWireMessage) => void,
	onStatus?: (status: JDGenerationStreamLine) => void,
): Promise<T>;

/**
 * Record one failed request against the endpoint's failure streak (the streak
 * is keyed by endpoint only, frontend/utils.js:337). First failure of the
 * streak: full detail; every subsequent failure: one static line, a pure
 * function of endpoint + condition, so Chrome stacks the repeats (×N); a
 * condition change starts a new stack.
 * @param endpoint the label used in the log lines (e.g. "GET /generations")
 * @param condition the short condition string (e.g. "HTTP 500", "non-JSON response")
 * @param detail raw detail, logged only on the first failure of the streak
 * @param silent true when the browser already logged this failure (network level - the stackable `GET <url> net::ERR_*` line)
 */
declare function recordRequestFailure(
	endpoint: string,
	condition: string,
	detail: unknown,
	silent: boolean,
): void;

/**
 * @param endpoint the same label passed to recordRequestFailure
 */
declare function recordRequestSuccess(endpoint: string): void;

/**
 * @param opts `{ streaming?: boolean }` - idle-timeout mode for streaming bodies.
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
