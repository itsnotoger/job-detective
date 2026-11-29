/**
 * calibration.d.ts — calibration questions subpage (calibration.js). The
 * global Q&A library as an in-view pane of the user background page (the
 * applications-detail pattern — toggled via `hidden`, no sidebar entry of
 * its own).
 */

interface CalibrationQuestion {
	id: string;
	question: string;
	answer: string;
	created_at: string;
	/** true = a successful derive ran over this row. */
	background_included: boolean;
	/**
	 * Provenance: who created this row. 'user' (only the manual record path —
	 * sent explicitly, never a default), a model identifier (the
	 * ask_calibration tool path stamps the generating run's model id), 'test'
	 * (the integration suite), or null (unknown — pre-column rows).
	 */
	created_by: string | null;
	/**
	 * Provenance: where this row was recorded from — the conversation id the
	 * question was recorded from (the backend stamps it in the
	 * record-on-answer path), or null (manual adds on the questions subpage —
	 * the form is conversation-less). Clicking the origin pill opens that
	 * conversation; a deleted origin surfaces an error, never a silent
	 * fallback.
	 */
	origin_conversation_id: string | null;
	/**
	 * Provenance: the exact message this row was recorded from — the id of the
	 * `tool_use` C-node of the answered `ask_calibration` call (the backend
	 * stamps it in the record-on-answer path). Stored for future deep-linking;
	 * the questions subpage does not render it (no UI). null on manual adds
	 * (message-less) or after the origin message is deleted (ON DELETE SET NULL
	 * — the conversation link survives).
	 */
	origin_message_id: string | null;
}

/**
 * POST /calibration/derive request. `model_id` and `background` are both
 * required (400 naming the missing field, checked before any lookup).
 * `background` is the editor's current text — what the user is looking at —
 * NOT the saved row (no DB fallback server-side). `created_by` is the
 * optional provenance scope: absent = read AND flip ALL rows (the production
 * behavior — the frontend never sends it); present = read and flip only
 * that creator's rows.
 */
interface JDCalibrationDeriveRequest {
	model_id: string;
	background: string;
	created_by?: string;
	/**
	 * The top-bar reasoning toggle (`JD.state.generateReasoning`) — the derive's
	 * call honors it. The frontend always sends it; on the wire the backend
	 * field is optional with absent = true (the documented default, for other
	 * callers).
	 */
	generate_reasoning: boolean;
	/**
	 * The prompt-cache marker TTL setting (`JD.state.cacheTtl`) — sent dense-in
	 * like the chat/branch/continue bodies; the backend parses it with the same
	 * default-`short` / 400-names-allowed-set convention.
	 */
	cache_ttl: JDCacheTtl;
}

/**
 * POST /calibration/derive response. The draft is DB-backed — written on the
 * user_background row's nested `draft` object — and the response carries the
 * draft text AND the model that produced it, so the frontend can render the
 * "Derived with `<model>`" overlay line.
 */
interface JDCalibrationDeriveResponse {
	draft: string;
	model_id: string;
}

interface JDCalibrationResolveResponse {
	ok: boolean;
}

/**
 * Calibration questions subpage lifecycle slot. Held in state so a view
 * switch never loses the list or a pending request (never cancelled on
 * switch — the promise settles and the view re-renders from it).
 */
interface JDQuestionsState {
	visible: boolean;
	questionsStatus: JDViewStatus;
	questions: Array<CalibrationQuestion>;
	questionsError: string;
	addError: string;
	editingId: string | null;
	editError: string;
	deleteError: string;
	notice: string;
}

declare function renderQuestionsView(): void;
declare function fetchCalibrationQuestions(): Promise<void>;
declare function openCalibrationQuestions(): void;
declare function backToBackground(): void;

declare interface Window {
	renderQuestionsView(): void;
	fetchCalibrationQuestions(): Promise<void>;
	openCalibrationQuestions(): void;
	backToBackground(): void;
}
