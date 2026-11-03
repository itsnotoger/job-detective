/**
 * calibration.d.ts — calibration questions subpage (calibration.js, plan 0036;
 * 0048 inc 2 D7).
 *
 * The global Q&A library reworked as an in-view pane of the user background
 * page (the applications-detail pattern — toggled via `hidden`, no sidebar
 * entry of its own). Full history (every question, including skips), add
 * form, per-question answer edit (question text is static — D12), per-question
 * delete, and delete-all with confirm. 0128 Inc 5: the derive response
 * carries the draft's model, and the derive resolve (apply/discard) is
 * typed. Pulled into the program by `global.d.ts` via a triple-slash
 * reference.
 */

/**
 * A recorded calibration Q&A row (`GET`/`POST /calibration/questions`).
 * The library is durable/global (0048 inc 1 — `application_id` dropped):
 * questions are not tied to a job.
 */
interface CalibrationQuestion {
	id: string;
	question: string;
	answer: string;
	created_at: string;
	/** true = a successful derive ran over this row (plan 0116 D2). */
	background_included: boolean;
	/**
	 * Provenance (plan 0122 Inc 1): who created this row. 'user' (only the
	 * manual record path — sent explicitly, never a default), a model
	 * identifier (the ask_calibration tool path stamps the generating run's
	 * model id), 'test' (the integration suite), or null (unknown —
	 * pre-column rows). Display: the open-questions date-row pill (plan 0127
	 * Inc 2).
	 */
	created_by: string | null;
}

/**
 * POST /calibration/derive request (0109 inc 5 D7). `model_id` and
 * `background` are both required (400 naming the missing field, checked
 * before any lookup). `background` is the editor's current text — what the
 * user is looking at — NOT the saved row (no DB fallback server-side).
 * `created_by` (plan 0122 Inc 1) is the optional provenance scope: absent =
 * read AND flip ALL rows (the production behavior — the frontend never sends
 * it); present = read and flip only that creator's rows. `generate_reasoning`
 * (0128 follow-up) = the top-bar reasoning toggle
 * (`JD.state.generateReasoning`), honored by the derive's call.
 */
interface JDCalibrationDeriveRequest {
	model_id: string;
	background: string;
	/** Optional provenance scope (plan 0122 Inc 1); the frontend never sends it. */
	created_by?: string;
	/**
	 * The top-bar reasoning toggle (the derive's call honors it, 0128 follow-up).
	 * The frontend always sends it; on the wire the backend field is optional
	 * with absent = true (the documented default, for other callers).
	 */
	generate_reasoning: boolean;
}

/**
 * POST /calibration/derive response (0128 Inc 5: the draft is now DB-backed —
 * written on the user_background row's nested `draft` object, D3/D5; the
 * response carries the draft text AND the model that produced it, so the
 * frontend can render the "Derived with `<model>`" overlay line).
 */
interface JDCalibrationDeriveResponse {
	draft: string;
	/** The model that produced the draft (the derive request's model_id). */
	model_id: string;
}

/** POST /calibration/derive/resolve response (0128 Inc 5): clears the row's pending draft. */
interface JDCalibrationResolveResponse {
	ok: boolean;
}

/**
 * Calibration questions subpage (0036; 0048 inc 2 D7/D8) lifecycle slot.
 * `visible` toggles the in-view pane (the user background page's main pane vs.
 * this questions pane — mutual exclusion). `questions` is the full history.
 * `editingId` marks the question in answer-edit mode (question text is static
 * per D12 — only the answer is editable). Held in state so a view switch never
 * loses the list or a pending request (never cancelled on switch — the promise
 * settles and the view re-renders from it).
 */
interface JDQuestionsState {
	/** True while the questions pane is visible (vs. the main background pane). */
	visible: boolean;
	/** GET /calibration/questions lifecycle. */
	questionsStatus: JDViewStatus;
	/** The full recorded Q&A history (global, every question including skips). */
	questions: Array<CalibrationQuestion>;
	/** Raw error detail (meaningful when questionsStatus === "error"). */
	questionsError: string;
	/** Local validation error for the "add a question" form ("" when none). */
	addError: string;
	/** The question in answer-edit mode (its id); null = none (D12: question static). */
	editingId: string | null;
	/** Raw error detail for the answer edit ("" when none). */
	editError: string;
	/** Raw error detail for per-question delete / delete-all ("" when none). */
	deleteError: string;
	/** Transient success notice (the delete-all deleted count); "" when none. */
	notice: string;
}

// Calibration questions subpage (0036; 0048 inc 2 D7)
/** Render the questions subpage from its held state slot (JD.state.calibrationQuestions). */
declare function renderQuestionsView(): void;
/**
 * Fetch GET /calibration/questions (the global library) into the state slot.
 * Never cancelled on view switch.
 */
declare function fetchCalibrationQuestions(): Promise<void>;
/** Open the questions subpage from the user background page. Resets state and fetches. */
declare function openCalibrationQuestions(): void;
/** Return to the user background page's main pane. Resets the subpage state. */
declare function backToBackground(): void;

// --- Window augmentation (calibration questions subpage) ---
declare interface Window {
	// Calibration questions subpage (0036; 0048 inc 2 D7)
	renderQuestionsView(): void;
	fetchCalibrationQuestions(): Promise<void>;
	openCalibrationQuestions(): void;
	backToBackground(): void;
}
