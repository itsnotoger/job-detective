/// <reference path="./global.d.ts" />
/**
 * Shared Application field set + display formatters (mirrors the backend
 * ApplicationInput / Application models).
 */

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

/** @type {Array<keyof Application>} */
const APPS_NUMBER_FIELDS = [
	"company_score",
	"llm_score",
	"score",
	"applicants",
	"response_delay",
];

/** @type {Array<keyof Application>} */
const APPS_BOOL_FIELDS = [
	"interview_invite",
	"code_challenge",
	"first_interview",
	"tech_interview",
	"declined_referred",
];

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

/** @type {Array<string>} */
const APPS_LIST_COLUMNS = [
	"Company",
	"Job title",
	"Source",
	"Score",
	"Created",
];

/**
 * @param {unknown} value
 * @returns {string}
 */
function formatAppFieldValue(value) {
	if (value === null || value === undefined) return "—";
	if (typeof value === "boolean") return value ? "yes" : "no";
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
