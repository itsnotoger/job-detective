/// <reference path="./global.d.ts" />
/**
 * Applications field groups (0035) + display formatters — the shared
 * Application field set (mirrors the backend ApplicationInput / Application
 * fields) and the value/time formatting used by the list and detail render
 * (applications.js). Pure data + pure functions: no DOM, no state.
 *
 * Shared with applications.js via the file:// pattern: window globals (exported
 * below) + global lexical scope (applications.js reads the bare names — the
 * same pattern as VIOLATION_COPY in translations.js).
 */

// --- Field groups (mirrors the backend ApplicationInput / Application fields) ---

/** Text fields (empty input = empty string on save; omitted on create). */
/** @type {Array<keyof Application>} */
const APPS_TEXT_FIELDS = [
	"company",
	"job_title",
	"source",
	"job_type",
	"resume_version",
	"job_description",
	"cover_letter",
	"initial_response",
	"reasons",
	"extra_stats",
];

/** Integer fields (empty input = clears the column on save, sent as an explicit null; omitted on create). */
/** @type {Array<keyof Application>} */
const APPS_NUMBER_FIELDS = [
	"company_score",
	"llm_score",
	"score",
	"applicants",
	"response_delay",
];

/** Boolean status flags. */
/** @type {Array<keyof Application>} */
const APPS_BOOL_FIELDS = [
	"interview_invite",
	"code_challenge",
	"first_interview",
	"tech_interview",
	"declined_referred",
];

/** Read-only detail rows, in display order: [label, field]. */
/** @type {Array<[string, keyof Application]>} */
const APPS_DETAIL_FIELDS = [
	["ID", "id"],
	["Company", "company"],
	["Job title", "job_title"],
	["Source", "source"],
	["Job type", "job_type"],
	["Resume version", "resume_version"],
	["Company score", "company_score"],
	["LLM score", "llm_score"],
	["Your score", "score"],
	["Applicants", "applicants"],
	["Job description", "job_description"],
	["Cover letter", "cover_letter"],
	["Initial response", "initial_response"],
	["Response delay (days)", "response_delay"],
	["Interview invite", "interview_invite"],
	["Code challenge", "code_challenge"],
	["First interview", "first_interview"],
	["Tech interview", "tech_interview"],
	["Declined / referred", "declined_referred"],
	["Reasons", "reasons"],
	["Extra stats", "extra_stats"],
];

/**
 * Front-door table column headers (plan 0042 Inc 2/3), in display order.
 * Shared by the header build and the expand row's `colspan` (the caret column
 * is one extra leading column, so colspan = this length + 1).
 */
/** @type {Array<string>} */
const APPS_LIST_COLUMNS = [
	"Company",
	"Job title",
	"Source",
	"Score",
	"Created",
];

// --- Formatters + field reading ---

/**
 * Format a stored field value for the read-only detail: null renders as "—",
 * booleans as yes/no, everything else stringified as-is.
 * @param {unknown} value
 * @returns {string}
 */
function formatAppFieldValue(value) {
	if (value === null || value === undefined) return "—";
	if (typeof value === "boolean") return value ? "yes" : "no";
	return String(value);
}

/**
 * Format a created_at timestamp string for the list. A value that fails to
 * parse renders RAW (no invented formatting, no silent fallback).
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
 * Read a form field's text value by name. `form.elements.namedItem` returns
 * `Element | RadioNodeList`, which carries no `.value` — narrow to the input
 * types that do. Returns `""` when the element is absent or a type without a
 * value (never invents one).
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

// --- Window globals (file:// pattern: no ES modules) ---
window.APPS_TEXT_FIELDS = APPS_TEXT_FIELDS;
window.APPS_NUMBER_FIELDS = APPS_NUMBER_FIELDS;
window.APPS_BOOL_FIELDS = APPS_BOOL_FIELDS;
window.APPS_DETAIL_FIELDS = APPS_DETAIL_FIELDS;
window.APPS_LIST_COLUMNS = APPS_LIST_COLUMNS;
window.formatAppFieldValue = formatAppFieldValue;
window.formatAppDateTime = formatAppDateTime;
window.readAppFieldText = readAppFieldText;
