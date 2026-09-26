/**
 * insights.d.ts — insights + data explorer (insights.js, plan 0034).
 *
 * The two analysis views: Insights (POST /analyze) and Data explorer
 * (POST /query), their request/response types, and their held state slots.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

/** Insights view (POST /analyze) request/response lifecycle slot. */
interface JDInsightsState {
	status: JDViewStatus;
	/** The mined insight text (meaningful when status === "done"). */
	result: string;
	/** Raw error detail (meaningful when status === "error"). */
	error: string;
}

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

/** POST /analyze request body. `model_id` is REQUIRED (400 if missing). */
interface JDAnalyzeRequest {
	prompt: string;
	model_id: string;
}

/** POST /analyze response. */
interface JDAnalyzeResponse {
	insight: string;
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

// Insights / Data explorer (0034)
/** Render the Insights view from its held state slot (JD.state.insights). */
declare function renderInsightsView(): void;
/** Send the Insights prompt via POST /analyze (never cancelled on view switch). */
declare function handleInsightsSend(): Promise<void>;
/** Render the Data explorer view from its held state slot. */
declare function renderDataExplorerView(): void;
/** Run the Data explorer query via POST /query (never cancelled on view switch). */
declare function handleDataExplorerRun(): Promise<void>;

// --- Window augmentation (insights / data explorer) ---
declare interface Window {
	// Insights / Data explorer (0034)
	renderInsightsView(): void;
	handleInsightsSend(): Promise<void>;
	renderDataExplorerView(): void;
	handleDataExplorerRun(): Promise<void>;
}
