/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

const win = new HappyDomWindow();
const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
const doc = /** @type {Document} */ (/** @type {unknown} */ (win.document));
doc.body.innerHTML = bodyMatch[1];

const DOSSIER_FIELDS = [
	"company_name",
	"job_title",
	"action_state",
	"verdict_score",
	"company_score",
	"boilerplate",
	"integrity",
	"energy_draw",
	"normalized_role",
	"seniority",
	"work_arrangement",
	"employment_type",
	"location",
	"job_description_text",
	"discovery_source",
	"outcome",
	"industry",
	"company_size",
	"applicants",
	"commute_minutes",
	"compensation_listed",
	"job_posting_url",
	"date_posted",
	"date_applied",
	"next_action",
];

const REQUIRED_FIELDS = [
	"company_name",
	"job_title",
	"action_state",
	"verdict_score",
	"company_score",
	"boilerplate",
	"integrity",
	"energy_draw",
	"normalized_role",
	"seniority",
	"work_arrangement",
	"employment_type",
	"location",
	"job_description_text",
	"discovery_source",
];

const UPDATE_FIELDS = [
	"company_name",
	"job_title",
	"resume_version",
	"date_applied",
	"discovery_source",
	"cover_letter_type",
	"applicants",
	"company_score",
	"verdict_score",
	"job_description_text",
];

/**
 * @param {string} formId
 * @returns {Array<string>} the named input/select/textarea controls
 */
function controlNames(formId) {
	const form = doc.getElementById(formId);
	if (!form) throw new Error(`harness: #${formId} missing from index.html`);
	const names = [];
	for (const el of Array.from(
		form.querySelectorAll("input[name], select[name], textarea[name]"),
	)) {
		const field =
			/** @type {HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement} */ (
				el
			);
		names.push(field.name);
	}
	return names;
}

/**
 * @param {Array<string>} actual
 * @param {Array<string>} expected
 * @returns {{ missing: Array<string>, extra: Array<string> }}
 */
function diffNames(actual, expected) {
	const missing = expected.filter((f) => !actual.includes(f));
	const extra = actual.filter((f) => !expected.includes(f));
	return { missing, extra };
}

Deno.test("create form offers exactly the ApplicationInput dossier (25 fields, no retired ones)", () => {
	const names = controlNames("apps-create-form");
	const { missing, extra } = diffNames(names, DOSSIER_FIELDS);
	if (missing.length > 0 || extra.length > 0) {
		throw new Error(
			`FAIL: #apps-create-form drifted from the ApplicationInput wire shape — missing: ${JSON.stringify(missing)}, extra: ${JSON.stringify(extra)}. The backend rejects unknown fields loudly (deny_unknown_fields); resume_version/cover_letter_type belong to update_progress (LF2), not create.`,
		);
	}
});

Deno.test("create form marks exactly the 15 wire-required fields with the req star", () => {
	const form = doc.getElementById("apps-create-form");
	if (!form)
		throw new Error("harness: #apps-create-form missing from index.html");
	for (const name of DOSSIER_FIELDS) {
		const el = form.querySelector(`[name="${name}"]`);
		if (!el)
			throw new Error(
				`FAIL: dossier field ${name} has no control in the create form`,
			);
		const label = el.closest("label");
		const marked = Boolean(label?.querySelector(".req"));
		if (REQUIRED_FIELDS.includes(name) && !marked) {
			throw new Error(
				`FAIL: wire-required field ${name} is not marked with span.req — the UI must show what POST /applications demands`,
			);
		}
		if (!REQUIRED_FIELDS.includes(name) && marked) {
			throw new Error(
				`FAIL: optional field ${name} carries span.req — only the 15 wire-required fields may be starred (outcome's conditionality lives in its label text, not a star)`,
			);
		}
	}
});

Deno.test("edit form still offers exactly the 10 ApplicationUpdate fields (PUT unchanged)", () => {
	const names = controlNames("apps-detail-edit-form");
	const { missing, extra } = diffNames(names, UPDATE_FIELDS);
	if (missing.length > 0 || extra.length > 0) {
		throw new Error(
			`FAIL: #apps-detail-edit-form drifted from the ApplicationUpdate wire shape — missing: ${JSON.stringify(missing)}, extra: ${JSON.stringify(extra)}. Track C left PUT /applications/:id untouched; resume_version/cover_letter_type stay editable here.`,
		);
	}
});

Deno.test("CSS: .apps-detail-dl dd declares white-space pre-wrap (activity_log trail renders as lines)", async () => {
	const css = await Deno.readTextFile(
		new URL("../page-applications.css", import.meta.url),
	);
	if (!/\.apps-detail-dl dd\s*\{[^}]*white-space:\s*pre-wrap/.test(css)) {
		throw new Error(
			"FAIL: page-applications.css .apps-detail-dl dd must declare white-space: pre-wrap — the backend appends '[YYYY-MM-DD] <note>' lines chronologically (oldest first); without pre-wrap the stored newlines collapse into one run-on paragraph",
		);
	}
});
