/**
 * calibration.d.ts — calibration view (calibration.js, plan 0036).
 *
 * The calibration learning loop (record Q&A, suggest, derive) and its held
 * state slot. Pulled into the program by `global.d.ts` via a triple-slash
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
}

/** POST /calibration/suggest response (NOT persisted — question texts only). */
interface JDCalibrationSuggestResponse {
	suggestions: Array<string>;
}

/** POST /calibration/derive response (NOT persisted — a background draft). */
interface JDCalibrationDeriveResponse {
	draft: string;
}

/**
 * Calibration view (0036) lifecycle slot. The learning loop: record Q&A
 * (the user's own words) about the jobs being reviewed, suggest questions for
 * the current job, and derive a background draft. Held in state so a view
 * switch never loses the scope, the recorded list, or a pending request (never
 * cancelled on switch — the promise settles and the view re-renders from it).
 *
 * `draft` is the derived background proposal: a TRANSIENT, in-memory value
 * shown as the "Draft (unsaved)" overlay in the Background view (0032). It is
 * persisted ONLY via the user's explicit Save (PUT /user-background); deriving
 * alone never writes the background.
 */
interface JDCalibrationState {
	/** The job the view is scoped to (null = global). Set by the entry points. */
	applicationId: string | null;
	/** GET /calibration/questions lifecycle. */
	questionsStatus: JDViewStatus;
	/** The recorded Q&A (all, or for the scoped job). */
	questions: Array<CalibrationQuestion>;
	/** Raw error detail (meaningful when questionsStatus === "error"). */
	questionsError: string;
	/** Local validation error for the manual "add a question" form ("" when none). */
	addError: string;
	/** POST /calibration/suggest lifecycle. */
	suggestStatus: JDViewStatus;
	/** LLM-suggested question texts (NOT saved). */
	suggestions: Array<string>;
	/** Per-suggestion "recorded" flag (parallel to `suggestions`). */
	suggestionsRecorded: Array<boolean>;
	/** Raw error detail (meaningful when suggestStatus === "error"). */
	suggestError: string;
	/** POST /calibration/derive lifecycle. */
	deriveStatus: JDViewStatus;
	/** Raw error detail (meaningful when deriveStatus === "error"). */
	deriveError: string;
	/**
	 * The derived background draft (a proposal, NOT saved). Empty = no pending
	 * draft. Shown as the "Draft (unsaved)" overlay in the Background view;
	 * persisted only via the user's explicit PUT /user-background.
	 */
	draft: string;
}

// Calibration (0036)
/** Render the Calibration view from its held state slot (JD.state.calibration). */
declare function renderCalibrationView(): void;
/**
 * Fetch GET /calibration/questions (scoped to the current job, or global) into
 * the state slot. Never cancelled on view switch.
 */
declare function fetchCalibrationQuestions(): Promise<void>;
/**
 * Open the Calibration view, scoped to a job (applicationId) or globally
 * (null). Resets the scope-dependent state and switches views.
 */
declare function openCalibration(applicationId: string | null): void;

// --- Window augmentation (calibration) ---
declare interface Window {
	// Calibration (0036)
	renderCalibrationView(): void;
	fetchCalibrationQuestions(): Promise<void>;
	openCalibration(applicationId: string | null): void;
}
