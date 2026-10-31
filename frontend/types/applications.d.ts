/**
 * applications.d.ts — applications view (applications.js, plan 0035).
 *
 * The job (application) domain model, the list/detail lifecycle slot, and the
 * list fetch + render. Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

/**
 * Applications view (0035) lifecycle slot. `items` doubles as the shared job
 * cache for the conversation header's member chips and the calibration scope
 * labels. Held in state so a view switch never loses the selected detail or a
 * pending request (never cancelled on switch — the promise settles and the
 * view re-renders from the slot).
 */
interface JDApplicationsState {
	/** GET /applications list lifecycle. */
	listStatus: JDViewStatus;
	/** List rows (the job cache; newest first). */
	items: Array<ApplicationListItem>;
	/** Raw error detail (meaningful when listStatus === "error"). */
	listError: string;
	/** True while the create form pane is open. */
	creating: boolean;
	/** Create-form local validation error ("" when none). */
	createError: string;
	/** The selected job's id (detail pane), or null (list pane). */
	selectedId: string | null;
	/**
	 * The list row whose inline detail is expanded (plan 0042 Inc 3), or null
	 * (none expanded). Single-expand: exactly one row at a time — expanding a
	 * row collapses any other on the next render. Drives the list render only
	 * (zero-fetch: the detail is re-emitted from the already-present row).
	 */
	expandedId: string | null;
	/** GET /applications/:id lifecycle. */
	detailStatus: JDViewStatus;
	/** The full row (meaningful when detailStatus === "done"). */
	detail: Application | null;
	/** Raw error detail (meaningful when detailStatus === "error"). */
	detailError: string;
	/** True while the detail is in inline-edit mode (form prefilled). */
	editing: boolean;
	/** Edit-mode local validation error ("" when none). */
	editError: string;
	/**
	 * Where edit mode was entered from (0121 R12): "detail" (the detail view's
	 * Edit button) or "expanded-row" (the list's expanded-row Edit button, which
	 * skips the detail). Drives where Cancel (exitEditMode) returns to — the
	 * detail view, or the list with the row still expanded, respectively.
	 */
	editEntry: "detail" | "expanded-row";
	/** This job's linked conversations (GET /applications/:id/conversations — the 0044 m2m). */
	linkedConvsStatus: JDViewStatus;
	linkedConvs: Array<JDJobConversationItem>;
	linkedConvsError: string;
	/** Transient banner: create/delete outcomes, cascade-count mismatch. */
	notice: string;
}

/**
 * `GET /applications` list projection (newest first). Plan 0042 D2 widens it
 * to the FULL `Application` field set plus `created_at`, so the front-door
 * table and its expand are zero-fetch (no per-row `GET /applications/:id`).
 * A nullable column is `null` when absent. `created_at` is the serialized
 * timestamp string.
 */
interface ApplicationListItem {
	id: string;
	company: string;
	company_score: number | null;
	llm_score: number | null;
	source: string | null;
	resume_version: string | null;
	job_title: string | null;
	job_description: string | null;
	applicants: number | null;
	cover_letter: string | null;
	response_delay: number | null;
	initial_response: string | null;
	interview_invite: boolean | null;
	code_challenge: boolean | null;
	first_interview: boolean | null;
	tech_interview: boolean | null;
	declined_referred: boolean | null;
	score: number | null;
	reasons: string | null;
	job_type: string | null;
	extra_stats: string | null;
	created_at: string | null;
}

/**
 * `GET /applications/:id` — the full row. INTEGER columns are numbers, the
 * status flags are booleans, and every nullable column is `null` when absent.
 */
interface Application {
	id: string;
	company: string;
	company_score: number | null;
	llm_score: number | null;
	source: string | null;
	resume_version: string | null;
	job_title: string | null;
	job_description: string | null;
	applicants: number | null;
	cover_letter: string | null;
	response_delay: number | null;
	initial_response: string | null;
	interview_invite: boolean | null;
	code_challenge: boolean | null;
	first_interview: boolean | null;
	tech_interview: boolean | null;
	declined_referred: boolean | null;
	score: number | null;
	reasons: string | null;
	job_type: string | null;
	extra_stats: string | null;
}

/** POST /applications response. */
interface JDApplicationCreateResponse {
	id: string;
}

/**
 * PUT /applications/:id response. Partial-update semantics: an absent field
 * is unchanged; a present field sets the column — text/boolean present even
 * as `""` (a `null` there behaves like absent); numeric fields are tri-state
 * (0121 D9): a value sets the column, an explicit `null` clears it to NULL.
 * `fields_updated` counts the columns the request actually set (a clear
 * counts).
 */
interface JDApplicationUpdateResponse {
	status: "updated";
	application_id: string;
	fields_updated: number;
}

/**
 * DELETE /applications/:id response. `links_removed` is the number of
 * `conversation_applications` link rows the delete removed (counted in the
 * same transaction); the linked conversations themselves SURVIVE the delete.
 * The calibration Q&A library is durable/global (0048 inc 1) — the delete
 * does NOT touch it.
 */
interface JDApplicationDeleteResponse {
	status: "deleted";
	application_id: string;
	links_removed: number;
}

/** `GET /applications/:id/conversations` row — a job's linked conversations (the 0044 m2m), newest first. */
interface JDJobConversationItem {
	id: string;
	title: string;
	model_id: string | null;
	created_at: string;
}

// Applications (0035)
/** Render the Applications view (list / create / detail) from its state slot. */
declare function renderApplicationsView(): void;
/**
 * Fetch GET /applications into the state slot (the job cache shared with the
 * conversation header's member chips). Never cancelled on view switch.
 */
declare function fetchApplications(): Promise<void>;
/**
 * Open the Applications view with the job's detail selected (0086 I2
 * cross-view opener: switch views, then select). The cross-view entry point
 * for the conversation header's chip labels.
 */
declare function openApplication(applicationId: string): Promise<void>;

// --- Window augmentation (applications) ---
declare interface Window {
	// Applications (0035)
	renderApplicationsView(): void;
	fetchApplications(): Promise<void>;
	// 0086 I2 cross-view opener
	openApplication(applicationId: string): Promise<void>;
}
