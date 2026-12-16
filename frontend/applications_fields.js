/// <reference path="./global.d.ts" />
/**
 * Shared Application field sets + display formatters (mirrors the backend wire
 * format: the full ApplicationInput dossier for create, ApplicationUpdate for
 * edit, migration 0034's 51-column record for display).
 *
 * Rule: the UI offers exactly the fields the backend accepts. Fields the
 * backend ignores (serde drops unknown keys) are not offered, so nothing in
 * the UI is a silent no-op.
 */

/** @type {Array<string>} */
const APPS_ACTION_STATES = [
	"to_apply",
	"ball_in_our_court",
	"awaiting_reply",
	"closed",
	"reopened",
];

/** @type {Array<string>} */
const APPS_OUTCOMES = [
	"offer_accepted",
	"offer_declined",
	"rejected",
	"withdrawn",
	"ghosted",
];

/** @type {Array<string>} */
const APPS_DISCOVERY_SOURCES = [
	"linkedin",
	"indeed",
	"company_site",
	"referral",
	"agency",
	"walk_in",
	"other",
];

/** @type {Array<string>} */
const APPS_COVER_LETTER_TYPES = ["none", "template", "light_edit", "tailored"];

/** @type {Array<keyof Application>} */
const APPS_CREATE_REQUIRED_TEXT = [
	"company_name",
	"job_title",
	"normalized_role",
	"location",
	"job_description_text",
];

/** @type {Array<keyof Application>} */
const APPS_CREATE_OPTIONAL_TEXT = [
	"industry",
	"compensation_listed",
	"job_posting_url",
	"date_posted",
	"date_applied",
	"next_action",
];

/**
 * @type {Array<keyof Application>}
 */
const APPS_CREATE_LIFECYCLE_SELECTS = ["action_state", "outcome"];

/**
 * @type {Array<keyof Application>}
 */
const APPS_CREATE_REQUIRED_SELECTS = [
	"discovery_source",
	"boilerplate",
	"integrity",
	"energy_draw",
	"seniority",
	"work_arrangement",
	"employment_type",
];

/**
 * @type {Array<keyof Application>}
 */
const APPS_CREATE_OPTIONAL_SELECTS = ["company_size"];

/**
 * @type {Array<keyof Application>}
 */
const APPS_CREATE_SCORE_FIELDS = ["verdict_score", "company_score"];

/**
 * @type {Array<keyof Application>}
 */
const APPS_CREATE_COUNT_FIELDS = ["applicants", "commute_minutes"];

/** @type {Array<keyof Application>} */
const APPS_EDIT_TEXT_FIELDS = [
	"company_name",
	"job_title",
	"normalized_role",
	"industry",
	"location",
	"compensation_listed",
	"date_posted",
	"date_applied",
	"date_first_response",
	"date_last_activity",
	"referral_contact",
	"resume_version",
	"work_sample_sent",
	"next_action",
	"rejection_wording",
	"interview_key_takeaway",
	"offer_details",
	"job_posting_url",
	"job_description_text",
];

/** @type {Array<keyof Application>} */
const APPS_EDIT_SELECT_FIELDS = [
	"seniority",
	"work_arrangement",
	"company_size",
	"employment_type",
	"discovery_source",
	"application_method",
	"cover_letter_type",
	"action_state",
	"stage_screen",
	"stage_interview_1",
	"stage_interview_2",
	"stage_interview_3",
	"stage_trial",
	"outcome",
	"rejection_reason_enum",
	"boilerplate",
	"integrity",
	"energy_draw",
];

/** @type {Array<keyof Application>} */
const APPS_EDIT_NUMERIC_FIELDS = [
	"commute_minutes",
	"applicants",
	"prep_time_minutes",
	"trial_effort_minutes",
	"vibe_user_to_company_score",
	"vibe_company_to_user_score",
	"verdict_score",
	"company_score",
];

/** @type {Array<{ title: string, fields: Array<[string, keyof Application]> }>} */
const APPS_DETAIL_GROUPS = [
	{
		title: "Role & company",
		fields: [
			["ID", "id"],
			["Company name", "company_name"],
			["Job title", "job_title"],
			["Normalized role", "normalized_role"],
			["Seniority", "seniority"],
			["Work arrangement", "work_arrangement"],
			["Company size", "company_size"],
			["Industry", "industry"],
			["Location", "location"],
			["Commute (minutes)", "commute_minutes"],
			["Employment type", "employment_type"],
			["Compensation listed", "compensation_listed"],
			["Applicants", "applicants"],
		],
	},
	{
		title: "Timeline",
		fields: [
			["Date posted", "date_posted"],
			["Date applied", "date_applied"],
			["Date first response", "date_first_response"],
			["Date last activity", "date_last_activity"],
		],
	},
	{
		title: "Sourcing",
		fields: [
			["Discovery source", "discovery_source"],
			["Application method", "application_method"],
			["Referral contact", "referral_contact"],
			["Resume version", "resume_version"],
			["Cover letter type", "cover_letter_type"],
			["Work sample sent", "work_sample_sent"],
			["Prep time (minutes)", "prep_time_minutes"],
		],
	},
	{
		title: "State & stages",
		fields: [
			["Action state", "action_state"],
			["Next action", "next_action"],
			["Nudge count", "nudge_count"],
			["Date last nudge", "date_last_nudge"],
			["Stage: screen", "stage_screen"],
			["Stage: interview 1", "stage_interview_1"],
			["Stage: interview 2", "stage_interview_2"],
			["Stage: interview 3", "stage_interview_3"],
			["Stage: trial", "stage_trial"],
			["Trial effort (minutes)", "trial_effort_minutes"],
			["Revision", "revision"],
		],
	},
	{
		title: "Outcomes",
		fields: [
			["Outcome", "outcome"],
			["Rejection reason", "rejection_reason_enum"],
			["Rejection wording", "rejection_wording"],
			["Interview key takeaway", "interview_key_takeaway"],
			["Offer details", "offer_details"],
			["Activity log", "activity_log"],
			["Vibe: user to company", "vibe_user_to_company_score"],
			["Vibe: company to user", "vibe_company_to_user_score"],
		],
	},
	{
		title: "Scores & verdict",
		fields: [
			["Verdict score", "verdict_score"],
			["Company score", "company_score"],
			["Boilerplate", "boilerplate"],
			["Integrity", "integrity"],
			["Energy draw", "energy_draw"],
		],
	},
];

/** @type {Set<keyof Application>} */
const APPS_SCORE_FIELDS = new Set([
	"verdict_score",
	"company_score",
	"vibe_user_to_company_score",
	"vibe_company_to_user_score",
]);

/** @type {Array<string>} */
const APPS_LIST_COLUMNS = [
	"Company",
	"Job title",
	"State",
	"Outcome",
	"Stages",
	"Verdict",
	"Created",
];

/** @type {Array<keyof Application>} */
const APPS_STAGE_COLUMNS = [
	"stage_screen",
	"stage_interview_1",
	"stage_interview_2",
	"stage_interview_3",
	"stage_trial",
];

/**
 * @param {unknown} value
 * @returns {string}
 */
function formatAppFieldValue(value) {
	if (value === null || value === undefined) return "—";
	return String(value);
}

/**
 * REAL score display: one decimal, mirroring the wire format (8.0 not 8).
 * @param {number | null} value
 * @returns {string}
 */
function formatAppScore(value) {
	if (value === null || value === undefined) return "—";
	return value.toFixed(1);
}

/**
 * @param {string | null} value
 * @returns {string}
 */
function formatAppStage(value) {
	if (value === null || value === undefined) return "not yet reached";
	return String(value);
}

/**
 * @param {string | null} value
 * @returns {string}
 */
function formatAppStageGlyph(value) {
	if (value === null || value === undefined) return "—";
	if (value === "not_applicable") return "n/a";
	if (value === "scheduled") return "S";
	if (value === "passed") return "P";
	if (value === "failed") return "F";
	return String(value);
}

/**
 * @param {string | null} value
 * @returns {string}
 */
function formatAppDateTime(value) {
	if (value === null || value === "") return "—";
	const normalized = value.includes(" ") ? value.replace(" ", "T") : value;
	const d = new Date(normalized);
	if (Number.isNaN(d.getTime())) return value;
	return d.toLocaleString();
}

/**
 * @param {string | null} value
 * @returns {string}
 */
function formatAppDate(value) {
	if (value === null || value === "") return "—";
	const normalized = value.includes(" ") ? value.replace(" ", "T") : value;
	const d = new Date(normalized);
	if (Number.isNaN(d.getTime())) return value;
	return d.toLocaleDateString();
}

/**
 * @param {string | null} value
 * @returns {string}
 */
function formatAppOutcome(value) {
	if (value === null || value === "") return "—";
	return String(value)
		.split("_")
		.map((word, i) =>
			i === 0 ? word.charAt(0).toUpperCase() + word.slice(1) : word,
		)
		.join(" ");
}

/**
 * @param {HTMLFormElement} form
 * @param {string} name
 * @returns {string}
 */
function readAppFieldText(form, name) {
	const el = form.elements.namedItem(name);
	if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
		return el.value;
	}
	return "";
}

/**
 * @param {HTMLFormElement} form
 * @param {string} name
 * @returns {string}
 */
function readAppFieldSelect(form, name) {
	const el = form.elements.namedItem(name);
	if (el instanceof HTMLSelectElement) return el.value;
	return "";
}

// Validators

/**
 * @param {string} raw
 * @returns {string}
 */
function appScoreValidationError(raw) {
	if (raw.trim() === "") return "";
	const n = Number(raw);
	if (!Number.isFinite(n)) return `"${raw}" is not a number`;
	if (n < 1 || n > 10) return `"${raw}" is outside the 1.0-10.0 score range`;
	return "";
}

/**
 * @param {string} raw
 * @returns {string}
 */
function appCountValidationError(raw) {
	if (raw.trim() === "") return "";
	const n = Number(raw);
	if (!Number.isInteger(n)) return `"${raw}" is not an integer`;
	if (n < 0) return `"${raw}" is negative`;
	return "";
}

/**
 * Mirrors the applications lifecycle CHECK.
 * @param {string} actionState
 * @param {string} outcome
 * @returns {string}
 */
function appLifecycleValidationError(actionState, outcome) {
	const terminal = actionState === "closed" || actionState === "reopened";
	if (terminal && outcome === "") {
		return `action_state "${actionState}" requires an outcome (closed/reopened states must carry one).`;
	}
	if (!terminal && outcome !== "") {
		return `outcome "${outcome}" is only valid with a closed/reopened action_state (currently "${actionState}").`;
	}
	return "";
}

window.APPS_ACTION_STATES = APPS_ACTION_STATES;
window.APPS_OUTCOMES = APPS_OUTCOMES;
window.APPS_DISCOVERY_SOURCES = APPS_DISCOVERY_SOURCES;
window.APPS_COVER_LETTER_TYPES = APPS_COVER_LETTER_TYPES;
window.APPS_CREATE_REQUIRED_TEXT = APPS_CREATE_REQUIRED_TEXT;
window.APPS_CREATE_OPTIONAL_TEXT = APPS_CREATE_OPTIONAL_TEXT;
window.APPS_CREATE_LIFECYCLE_SELECTS = APPS_CREATE_LIFECYCLE_SELECTS;
window.APPS_CREATE_REQUIRED_SELECTS = APPS_CREATE_REQUIRED_SELECTS;
window.APPS_CREATE_OPTIONAL_SELECTS = APPS_CREATE_OPTIONAL_SELECTS;
window.APPS_CREATE_SCORE_FIELDS = APPS_CREATE_SCORE_FIELDS;
window.APPS_CREATE_COUNT_FIELDS = APPS_CREATE_COUNT_FIELDS;
window.APPS_EDIT_TEXT_FIELDS = APPS_EDIT_TEXT_FIELDS;
window.APPS_EDIT_SELECT_FIELDS = APPS_EDIT_SELECT_FIELDS;
window.APPS_EDIT_NUMERIC_FIELDS = APPS_EDIT_NUMERIC_FIELDS;
window.APPS_DETAIL_GROUPS = APPS_DETAIL_GROUPS;
window.APPS_SCORE_FIELDS = APPS_SCORE_FIELDS;
window.APPS_LIST_COLUMNS = APPS_LIST_COLUMNS;
window.APPS_STAGE_COLUMNS = APPS_STAGE_COLUMNS;
window.formatAppFieldValue = formatAppFieldValue;
window.formatAppScore = formatAppScore;
window.formatAppStage = formatAppStage;
window.formatAppStageGlyph = formatAppStageGlyph;
window.formatAppDateTime = formatAppDateTime;
window.formatAppDate = formatAppDate;
window.formatAppOutcome = formatAppOutcome;
window.readAppFieldText = readAppFieldText;
window.readAppFieldSelect = readAppFieldSelect;
window.appScoreValidationError = appScoreValidationError;
window.appCountValidationError = appCountValidationError;
window.appLifecycleValidationError = appLifecycleValidationError;
