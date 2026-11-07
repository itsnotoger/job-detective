/**
 * background.d.ts — user background page (background.js).
 *
 * The user background editor (load/save) and the derive/re-derive flow (a
 * manual Re-derive button proposes an updated background as a draft overlay,
 * applied/discarded by the user). 0128 Inc 5 (D10): the draft is DB-backed
 * (the row's nested `draft` object — it survives a reload until applied or
 * discarded), the row carries provenance (`derived_from_model` /
 * `derived_at`), and the save carries `model_id` / `applied_model` /
 * `validate`. The page is also the host of the questions subpage (see
 * calibration.d.ts) — `renderBackgroundView` drives both panes. Pulled into
 * the program by `global.d.ts` via a triple-slash reference.
 */

// User background page (0042 Inc 6; 0048 inc 2 D8; 0128 Inc 5 D10)
/**
 * The pending derived draft as stored on the user_background row (the
 * row's nested `draft` object, D3/D5). Written by a successful derive;
 * cleared at a derive's start and by the resolve (apply/discard).
 */
interface JDBackgroundDraft {
	/** The draft's text. */
	text: string;
	/** The model that produced it (the derive request's model_id). */
	model: string;
}

/**
 * The /user-background row: GET /user-background's response, and the PUT
 * /user-background response (the stored row's full re-read after the
 * write). The ONE exception: a no-op save (D6: no applied_model + content
 * unchanged) returns 204 No Content with NO body (nothing written; the DB
 * already holds the editor's text) — saveBackground handles it before any
 * response.json() and never parses this shape from a 204. Provenance:
 * `derived_from_model` = the model that wrote the saved content (null =
 * hand-written); `derived_at` = when it was derived (null = hand-written).
 */
interface JDUserBackgroundRow {
	content: string;
	/** The model that wrote the saved content; null = hand-written. */
	derived_from_model: string | null;
	/** When the saved content was derived; null = hand-written. */
	derived_at: string | null;
	/** The pending derived draft; null = none (must be resolved before a save). */
	draft: JDBackgroundDraft | null;
	updated_at: string;
	/**
	 * Inclusion-pass outcome (0128 follow-up): the questions the pass marked
	 * included. Present on the PUT /user-background response; null when the
	 * pass was skipped (validate off — assume-all is an assumption, not a
	 * finding, so no claim is made); omitted by GET.
	 */
	included_questions?: number | null;
	/**
	 * Inclusion-pass outcome (0128 follow-up): the questions the pass judged
	 * (in scope). Present on the PUT /user-background response; null when the
	 * pass was skipped (validate off); omitted by GET.
	 */
	total_questions?: number | null;
}

/**
 * PUT /user-background request (D6). `model_id` = the judging model for
 * the save-time inclusion pass (the UI-configured model — required when
 * `validate` is on; NOT recorded as provenance). `applied_model` = the
 * applied draft's model (D6's documented exception: it travels with the
 * save from the frontend; sent only while the applied flag is set).
 * `validate` absent = true (run the pass); false = skip the pass and
 * treat every question as included (D8). `generate_reasoning` (0128
 * follow-up) = the top-bar reasoning toggle (`JD.state.generateReasoning`),
 * honored by the pass's call.
 */
interface JDUserBackgroundUpdateRequest {
	content: string;
	/** The applied draft's model; only when the applied flag is set. */
	applied_model?: string;
	/** The judging model for the inclusion pass (required when validate on). */
	model_id?: string;
	/** Run the LLM inclusion pass (absent = true); false = assume-all (D8). */
	validate?: boolean;
	/**
	 * The top-bar reasoning toggle (the pass's call honors it, 0128 follow-up).
	 * The frontend always sends it; on the wire the backend field is optional
	 * with absent = true (the documented default, for other callers).
	 */
	generate_reasoning: boolean;
}

/**
 * User background page state. `loadedValue` is the editor's clean baseline
 * (the last value loadBackground wrote, or Save persisted); `dirty` flags
 * applied-but-unsaved content in the editor. `deriveStatus`/`deriveError`
 * drive the Re-derive flow; `draft` is the DB-backed pending draft (the
 * row's nested object — survives a reload until applied/discarded); a
 * pending draft blocks the save (must-choose, D6). `derivedFromModel` /
 * `derivedAt` are the saved content's provenance (the provenance pill
 * inline just after the "Background" section title: "user" / model name —
 * 0128 follow-up). The applied flag + model (D5/D6): set when a draft is
 * applied (the editor content "started from the draft"), sent as
 * `applied_model` on the next save, surviving the user's subsequent edits
 * and dying only on a page reload (the slot re-initializes). `saving` marks
 * the in-flight save (the save-time inclusion pass) — Save and Derive are
 * mutually exclusive (each disabled while the other is in flight).
 */
interface JDBackgroundState {
	/** The editor's clean baseline (last loaded value or Save-persisted value). */
	loadedValue: string;
	/** True when the editor holds applied-but-unsaved content. */
	dirty: boolean;
	/** POST /calibration/derive lifecycle (Re-derive flow). */
	deriveStatus: JDViewStatus;
	/** Raw error detail (meaningful when deriveStatus === "error"). */
	deriveError: string;
	/**
	 * The pending derived draft from the DB row; null = none. Shown as the
	 * "Draft (unsaved)" overlay; a pending draft blocks the save (must-
	 * choose, D6) until applied (copy to the editor + applied flag + resolve
	 * call) or discarded (resolve call, text dropped).
	 */
	draft: JDBackgroundDraft | null;
	/** The saved content's provenance model (the row's derived_from_model); null = hand-written. */
	derivedFromModel: string | null;
	/** The saved content's derived_at (the row); null = hand-written. */
	derivedAt: string | null;
	/** True while the save (the save-time inclusion pass) is in flight. */
	saving: boolean;
	/** D5/D6: the editor content was applied from a draft (dies on reload). */
	applied: boolean;
	/** The applied draft's model (sent as applied_model on save); null when not applied. */
	appliedModel: string | null;
}

// Settings
declare function loadBackground(): void;
declare function saveBackground(): void;
/**
 * Render the user background page from its held state slot (JD.state.background)
 * and the questions subpage slot (JD.state.calibrationQuestions): drives the
 * main/questions pane mutual exclusion, the provenance pill (inline just
 * after the "Background" section title), the derive pending/error
 * indicators + Stop button, the draft overlay, the Save gate (must-choose +
 * mutual exclusion) + the in-flight-save Stop button, and delegates to
 * window.renderQuestionsView.
 */
declare function renderBackgroundView(): void;

// --- Window augmentation (settings / background) ---
declare interface Window {
	// Settings
	loadBackground(): void;
	saveBackground(): void;
	renderBackgroundView(): void;
}
