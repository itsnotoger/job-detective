interface JDBackgroundDraft {
	text: string;
	model: string;
}

/** PUT returns 204 (no body) on a no-op save; handle before response.json(). */
interface JDUserBackgroundRow {
	content: string;
	derived_from_model: string | null;
	derived_at: string | null;
	/** The pending derived draft; null = none (must be resolved before a save). */
	draft: JDBackgroundDraft | null;
	updated_at: string;
	/** PUT-only; null = inclusion pass skipped (validate off). */
	included_questions?: number | null;
	total_questions?: number | null;
}

interface JDUserBackgroundUpdateRequest {
	content: string;
	applied_model?: string;
	/** Judging model for the inclusion pass; required when validate on; not provenance. */
	model_id?: string;
	/** Run the LLM inclusion pass (absent = true); false = assume-all. */
	validate?: boolean;
	/** Backend treats absent as true. */
	generate_reasoning: boolean;
}

interface JDBackgroundState {
	loadedValue: string;
	dirty: boolean;
	deriveStatus: JDViewStatus;
	deriveError: string;
	draft: JDBackgroundDraft | null;
	derivedFromModel: string | null;
	derivedAt: string | null;
	saving: boolean;
	/** Set on draft apply; sent as applied_model on next save; re-inits on reload / resets on a new derive. */
	applied: boolean;
	appliedModel: string | null;
}

declare function loadBackground(): void;
declare function saveBackground(): void;
/** Also hosts the questions subpage; delegates to renderQuestionsView. */
declare function renderBackgroundView(): void;

declare interface Window {
	loadBackground(): void;
	saveBackground(): void;
	renderBackgroundView(): void;
}
