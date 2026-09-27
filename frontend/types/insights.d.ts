/**
 * insights.d.ts — insights + data explorer (insights.js, plans 0034/0046).
 *
 * The two analysis views: Insights (0046 D4 — launcher + a list of insight
 * conversations + an example-question wizard; no request/response types, since
 * it drives regular conversations rather than a stateless endpoint) and Data
 * explorer (0034, POST /query) with its request/response types and held state
 * slot. Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

/** Data explorer view (POST /query) request/response lifecycle slot. */
interface JDDataExplorerState {
	status: JDViewStatus;
	/** Result rows: union-of-keys objects (a key may be absent or null per row). */
	rows: Array<Record<string, unknown>>;
	/** True when the 1000-row cap was reached (meaningful when done). */
	truncated: boolean;
	/** Raw error detail (meaningful when status === "error"). */
	error: string;
	/** The query that produced the current result ("" when idle). */
	query: string;
}

/** POST /query request body. */
interface JDQueryRequest {
	query: string;
}

/**
 * POST /query response. `data` is an array of row objects; the column set is
 * the UNION of keys across rows (a key may be absent or null in a given row).
 */
interface JDQueryResponse {
	data: Array<Record<string, unknown>>;
	truncated: boolean;
}

// Insights (0046 D4) / Data explorer (0034)
/**
 * Render the Insights view: the launcher, the wizard (static example
 * questions), and the list of insight conversations (a client-side filter of
 * the shared conversation list on kind === 'insight'). Re-evaluates the
 * launcher gate (0089 D3) at render time: when the Insights bag
 * (`execute_sql`) is not enabled in `JD.state.enabledTools`, the warning
 * shows and the launcher + wizard example buttons are disabled.
 */
declare function renderInsightsView(): void;
/**
 * Launcher: start a new insight conversation — reset to a fresh conversation
 * and mark the pending kind 'insight' so its creation POST is tagged.
 */
declare function createInsightConversation(): void;
/**
 * Wizard: start a new insight conversation with the example question prefilled
 * in the composer (NOT auto-sent — the user may edit before sending).
 * @param question — the example question to prefill.
 */
declare function createInsightConversationWithExample(question: string): void;
/** Render the Data explorer view from its held state slot. */
declare function renderDataExplorerView(): void;
/** Run the Data explorer query via POST /query (never cancelled on view switch). */
declare function handleDataExplorerRun(): Promise<void>;

// --- Window augmentation (insights / data explorer) ---
declare interface Window {
	// Insights (0046 D4) / Data explorer (0034)
	renderInsightsView(): void;
	createInsightConversation(): void;
	createInsightConversationWithExample(question: string): void;
	renderDataExplorerView(): void;
	handleDataExplorerRun(): Promise<void>;
}
