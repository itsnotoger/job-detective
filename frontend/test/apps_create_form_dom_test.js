/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	HTMLInputElement as HappyDomHTMLInputElement,
	HTMLSelectElement as HappyDomHTMLSelectElement,
	HTMLTextAreaElement as HappyDomHTMLTextAreaElement,
	Window as HappyDomWindow,
} from "happy-dom";

/**
 * apps_create_form_dom_test.js - the application form DOM guards: field
 * presence, control types, req stars, the save-path runtime contract
 * (tristate wire + observed_revision write guard), and the chip-navigation
 * guards (a conversation-header chip click must land on the chip's detail,
 * never on a stale create form).
 */

// --- The classic-script-faithful harness ------------------------------------

const win = new HappyDomWindow();
// `window` === the global object (classic-script `window.X` assignments land
// on the global, as in the browser); `document` === this test's happy-dom
// document.
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// happy-dom's element classes are not installed on globalThis; the application
// code narrows form controls with `instanceof HTMLInputElement` and friends, so
// the harness must expose the same constructors happy-dom uses to create
// elements. The DOM lib's declared constructor shape differs from happy-dom's,
// hence the double cast.
globalThis.HTMLInputElement = /** @type {typeof HTMLInputElement} */ (
	/** @type {unknown} */ (HappyDomHTMLInputElement)
);
globalThis.HTMLSelectElement = /** @type {typeof HTMLSelectElement} */ (
	/** @type {unknown} */ (HappyDomHTMLSelectElement)
);
globalThis.HTMLTextAreaElement = /** @type {typeof HTMLTextAreaElement} */ (
	/** @type {unknown} */ (HappyDomHTMLTextAreaElement)
);
globalThis.HTMLButtonElement = /** @type {typeof HTMLButtonElement} */ (
	/** @type {unknown} */ (HappyDomHTMLButtonElement)
);

// config.js reads window.__JD_CONFIG__; without it init() would short-circuit
// into the setup-missing connection gate and never run the fetch flow.
globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };
// Deterministic reduced motion: the onboarding choreography's timers collapse to
// 0 (T() -> 0), firing on the next macrotask instead of real delays.
globalThis.matchMedia = () =>
	/** @type {MediaQueryList} */ (/** @type {unknown} */ ({ matches: true }));
Object.defineProperty(globalThis, "innerHeight", { value: 768 });

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

const doc = /** @type {Document} */ (/** @type {unknown} */ (win.document));

// --- The PUT capture stub --------------------------------------------------

const APP_DETAIL_FIXTURE = /** @type {Application} */ (
	/** @type {unknown} */ ({
		id: "a1",
		company_name: "OldCo",
		job_title: "OldTitle",
		action_state: "to_apply",
		revision: 7,
		created_at: null,
	})
);

/** @type {Array<{ method: string, path: string, body: unknown }>} */
const sentRequests = [];

/** @type {Promise<unknown> | null} */
let detailFetchGate = null;
/** @type {number | null} */
let detailFetchFailStatus = null;
/** @type {number | null} */
let putFailStatus = null;
/** @type {unknown | null} */
let detailFetchBodyOverride = null;

globalThis.fetch = (
	/** @type {RequestInfo | URL} */ input,
	/** @type {RequestInit | undefined} */ init,
) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	const method = init?.method ?? "GET";
	/** @type {unknown} */
	let parsedBody;
	if (typeof init?.body === "string") {
		parsedBody = JSON.parse(init.body);
	}
	sentRequests.push({ method, path, body: parsedBody });

	/** @type {unknown} */
	let body;
	if (path === "/") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = [];
	} else if (path === "/applications" && method === "GET") {
		body = [];
	} else if (
		path.startsWith("/applications/") &&
		path.endsWith("/conversations")
	) {
		// GET /applications/:id/conversations (linked-conversation list); the
		// chip-navigation path loads it after selecting an application.
		body = [];
	} else if (path === "/applications/a1" && method === "PUT") {
		body = { status: "updated", application_id: "a1", fields_updated: 2 };
	} else if (path === "/applications/a1" && method === "DELETE") {
		body = { status: "deleted", application_id: "a1", links_removed: 0 };
	} else if (path === "/applications/a1") {
		body = detailFetchBodyOverride ?? APP_DETAIL_FIXTURE;
	} else if (path === "/generations") {
		body = { generations: [] };
	} else {
		body = {};
	}
	let failStatus = 200;
	if (
		path === "/applications/a1" &&
		method === "GET" &&
		detailFetchFailStatus !== null
	) {
		failStatus = detailFetchFailStatus;
	}
	if (
		path === "/applications/a1" &&
		method === "PUT" &&
		putFailStatus !== null
	) {
		failStatus = putFailStatus;
	}
	const responsePromise = Promise.resolve(
		new Response(JSON.stringify(body), {
			status: failStatus,
			headers: { "Content-Type": "application/json" },
		}),
	);
	if (
		detailFetchGate !== null &&
		path === "/applications/a1" &&
		method === "GET"
	) {
		return detailFetchGate.then(() => responsePromise);
	}
	return responsePromise;
};

// confirm() stub: the discard guards (closeCreateForm, backToList) call it
// synchronously; each test scripts the answer (sidebar_menu_dom_test pattern).
/** @type {boolean} the answer the next confirm() returns */
let confirmAnswer = true;
/** @type {Array<string>} the confirm() prompts, in order */
const confirmLog = [];
/** @type {Array<{ message: string, activeViewId: string, createFormHidden: boolean, editFormHidden: boolean }>} */
const confirmSnaps = [];
globalThis.confirm = (/** @type {string | undefined} */ message) => {
	const activeView = doc.querySelector("#main-pane .view.active");
	confirmSnaps.push({
		message: String(message ?? ""),
		activeViewId: activeView ? activeView.id : "",
		createFormHidden: Boolean(
			doc.getElementById("apps-create-form")?.hidden ?? true,
		),
		editFormHidden: Boolean(
			doc.getElementById("apps-detail-edit-form")?.hidden ?? true,
		),
	});
	confirmLog.push(String(message ?? ""));
	return confirmAnswer;
};

const indexUrl = new URL("../index.html", import.meta.url);
const localSrcs = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)]
	.map((m) => m[1])
	.filter((src) => !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(src));
if (localSrcs.length === 0)
	throw new Error("harness: derived no local <script src> from index.html");
/** @type {string[]} */
const loadedTexts = [];
for (const src of localSrcs) {
	loadedTexts.push(await Deno.readTextFile(new URL(src, indexUrl)));
}
// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: its recurring setInterval would hang the runner.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

// The save path's entry points are function declarations in the eval'd closure;
// sloppy-mode indirect eval promotes them to globalThis properties.
const openDetailEdit = /** @type {() => void} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["openDetailEdit"]
);
const handleAppsSave = /** @type {(e: Event) => Promise<void>} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["handleAppsSave"]
);
const openCreateForm = /** @type {() => void} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["openCreateForm"]
);
const isAppsCreateFormDirty = /** @type {() => boolean} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["isAppsCreateFormDirty"]
);
const backToList = /** @type {() => void} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["backToList"]
);
const openApplicationEdit = /** @type {(id: string) => Promise<void>} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["openApplicationEdit"]
);
const isAppsEditFormDirty = /** @type {() => boolean} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["isAppsEditFormDirty"]
);

// --- Static guards ----------------------------------------------------------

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

// Manual create intentionally requires only the identity core; the LLM
// create_application tool gate is stricter (backend/.config/tools/applications/create_application.json).
const REQUIRED_FIELDS = [
	"company_name",
	"job_title",
	"action_state",
	"discovery_source",
];

// Mirrors APPS_EDIT_*_FIELDS in applications_fields.js; activity_note is append-only, sent only when typed.
// created_at/nudge_count/date_last_nudge are client-sent timeline stamps: the manual PUT stores
// exactly what the client sends (the date_last_activity contract). id/revision/activity_log are display-only.
const UPDATE_TEXT_FIELDS = [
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
	"created_at",
	"date_last_nudge",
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

const UPDATE_SELECT_FIELDS = [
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

const UPDATE_NUMERIC_FIELDS = [
	"commute_minutes",
	"applicants",
	"nudge_count",
	"prep_time_minutes",
	"trial_effort_minutes",
	"vibe_user_to_company_score",
	"vibe_company_to_user_score",
	"verdict_score",
	"company_score",
];

const UPDATE_APPEND_ONLY_FIELDS = ["activity_note"];

// Visible in the edit form but never sent: id/revision are server-assigned,
// activity_log is append-only server-side (the activity_note input is the channel).
const UPDATE_DISPLAY_ONLY_FIELDS = ["id", "revision", "activity_log"];

const UPDATE_FIELDS = [
	...UPDATE_TEXT_FIELDS,
	...UPDATE_SELECT_FIELDS,
	...UPDATE_NUMERIC_FIELDS,
	...UPDATE_APPEND_ONLY_FIELDS,
	...UPDATE_DISPLAY_ONLY_FIELDS,
];

const CANONICAL_DATE_ORDER = [
	"date_posted",
	"created_at",
	"date_applied",
	"date_first_response",
	"date_last_activity",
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

Deno.test("create form marks exactly the 4 manual-required fields with the req star", () => {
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
				`FAIL: optional field ${name} carries span.req — only the 4 manual-required fields may be starred (outcome's conditionality lives in its label text, not a star)`,
			);
		}
	}
});

Deno.test("edit form offers exactly the expected controls (ApplicationUpdate wire + append-only activity_note + display-only context)", () => {
	const names = controlNames("apps-detail-edit-form");
	const { missing, extra } = diffNames(names, UPDATE_FIELDS);
	if (missing.length > 0 || extra.length > 0) {
		throw new Error(
			`FAIL: #apps-detail-edit-form drifted from its expected control set — missing: ${JSON.stringify(missing)}, extra: ${JSON.stringify(extra)}. The expanded PUT /applications/:id accepts all 45 tristate fields (absent = untouched, explicit null = clear, value = set) plus the append-only activity_note; the form also shows id/revision/activity_log as disabled-or-readonly context. The user must see everything the detail view shows.`,
		);
	}
});

Deno.test("edit form control types match the wire categories (21 text incl. 1 textarea, 18 select, 9 number)", () => {
	const form = doc.getElementById("apps-detail-edit-form");
	if (!form)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	for (const name of UPDATE_TEXT_FIELDS) {
		const el = form.querySelector(`[name="${name}"]`);
		if (!el)
			throw new Error(
				`FAIL: text field ${name} has no control in the edit form`,
			);
		if (name === "job_description_text") {
			if (el.tagName !== "TEXTAREA") {
				throw new Error(
					`FAIL: job_description_text must be a textarea (multi-line), found ${el.tagName}`,
				);
			}
		} else if (el.tagName !== "INPUT" || el.getAttribute("type") !== "text") {
			throw new Error(
				`FAIL: text field ${name} must be an input[type=text], found ${el.tagName}${el.tagName === "INPUT" ? `[type=${el.getAttribute("type")}]` : ""}`,
			);
		}
	}
	for (const name of UPDATE_SELECT_FIELDS) {
		const el = form.querySelector(`[name="${name}"]`);
		if (!el)
			throw new Error(
				`FAIL: select field ${name} has no control in the edit form`,
			);
		if (el.tagName !== "SELECT") {
			throw new Error(
				`FAIL: select field ${name} must be a <select> (the wire enum values are a closed set), found ${el.tagName}`,
			);
		}
	}
	for (const name of UPDATE_NUMERIC_FIELDS) {
		const el = form.querySelector(`[name="${name}"]`);
		if (!el)
			throw new Error(
				`FAIL: numeric field ${name} has no control in the edit form`,
			);
		if (el.tagName !== "INPUT" || el.getAttribute("type") !== "number") {
			throw new Error(
				`FAIL: numeric field ${name} must be an input[type=number], found ${el.tagName}${el.tagName === "INPUT" ? `[type=${el.getAttribute("type")}]` : ""}`,
			);
		}
	}
	for (const name of UPDATE_DISPLAY_ONLY_FIELDS) {
		const el = form.querySelector(`[name="${name}"]`);
		if (!el)
			throw new Error(
				`FAIL: display-only field ${name} has no control in the edit form`,
			);
		if (name === "activity_log") {
			if (!(el instanceof HTMLTextAreaElement) || !el.disabled) {
				throw new Error(
					`FAIL: activity_log display must be a disabled textarea (consistent with id/revision, never sent), found ${el.tagName}`,
				);
			}
		} else {
			if (
				!(el instanceof HTMLInputElement) ||
				el.getAttribute("type") !== "text" ||
				!el.disabled
			) {
				const shown =
					el instanceof HTMLInputElement
						? `[type=${el.getAttribute("type")}][disabled=${String(el.disabled)}]`
						: "";
				throw new Error(
					`FAIL: display-only field ${name} must be a disabled input[type=text], found ${el.tagName}${shown}`,
				);
			}
		}
	}
});

const DETAIL_COVERED_FIELDS = [
	"id",
	"company_name",
	"company_size",
	"applicants",
	"industry",
	"job_title",
	"normalized_role",
	"seniority",
	"work_arrangement",
	"location",
	"commute_minutes",
	"employment_type",
	"compensation_listed",
	"job_description_text",
	"job_posting_url",
	"date_posted",
	"date_applied",
	"date_first_response",
	"date_last_activity",
	"created_at",
	"discovery_source",
	"application_method",
	"referral_contact",
	"resume_version",
	"cover_letter_type",
	"work_sample_sent",
	"prep_time_minutes",
	"action_state",
	"next_action",
	"nudge_count",
	"date_last_nudge",
	"stage_screen",
	"stage_interview_1",
	"stage_interview_2",
	"stage_interview_3",
	"stage_trial",
	"trial_effort_minutes",
	"revision",
	"outcome",
	"rejection_reason_enum",
	"rejection_wording",
	"vibe_user_to_company_score",
	"vibe_company_to_user_score",
	"interview_key_takeaway",
	"offer_details",
	"activity_log",
	"verdict_score",
	"company_score",
	"boilerplate",
	"integrity",
	"energy_draw",
];

Deno.test("detail view groups cover exactly the 51 application columns", () => {
	const covered = [];
	for (const group of window.APPS_DETAIL_GROUPS) {
		for (const [, field] of group.fields) {
			covered.push(/** @type {string} */ (field));
		}
	}
	if (covered.length !== DETAIL_COVERED_FIELDS.length) {
		throw new Error(
			`FAIL: APPS_DETAIL_GROUPS lists ${covered.length} fields, expected ${DETAIL_COVERED_FIELDS.length} (duplicates count as drift)`,
		);
	}
	const { missing, extra } = diffNames(covered, DETAIL_COVERED_FIELDS);
	if (missing.length > 0 || extra.length > 0) {
		throw new Error(
			`FAIL: the detail view drifted from full column coverage — missing: ${JSON.stringify(missing)}, extra: ${JSON.stringify(extra)}. The user must be able to see everything in the detail view.`,
		);
	}
});

Deno.test("edit form: the date controls keep the canonical date order", () => {
	const names = controlNames("apps-detail-edit-form");
	const seen = names.filter((name) => CANONICAL_DATE_ORDER.includes(name));
	if (JSON.stringify(seen) !== JSON.stringify(CANONICAL_DATE_ORDER)) {
		throw new Error(
			`FAIL: the edit form's date controls drifted from the canonical date order (date_posted -> created_at -> date_applied -> date_first_response -> date_last_activity), got ${JSON.stringify(seen)}. The user-facing date order must stay symmetric across the detail pane and the edit form.`,
		);
	}
});

Deno.test("detail view: the Timeline group keeps the canonical date order", () => {
	const timeline = window.APPS_DETAIL_GROUPS.find(
		(group) => group.title === "Timeline",
	);
	if (!timeline) {
		throw new Error(
			"FAIL: APPS_DETAIL_GROUPS carries no Timeline group - the canonical date order lives there",
		);
	}
	const fields = timeline.fields.map(([, field]) => String(field));
	if (JSON.stringify(fields) !== JSON.stringify(CANONICAL_DATE_ORDER)) {
		throw new Error(
			`FAIL: the detail view's date controls drifted from the canonical date order (date_posted -> created_at -> date_applied -> date_first_response -> date_last_activity), got ${JSON.stringify(fields)}. The user-facing date order must stay symmetric across the detail pane and the edit form.`,
		);
	}
});

Deno.test("detail pane: job_posting_url renders as a real anchor, created_at comes from the detail response, job_description_text shows", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	detailFetchBodyOverride = /** @type {unknown} */ ({
		...APP_DETAIL_FIXTURE,
		created_at: "2026-01-01",
		job_posting_url: "https://example.com/job/123",
		job_description_text: "SENTINEL_DESCRIPTION",
	});

	await openApplication("a1");

	const readonlyEl = doc.getElementById("apps-detail-readonly");
	if (!readonlyEl)
		throw new Error("harness: #apps-detail-readonly missing from index.html");
	if (slot.detail?.created_at !== "2026-01-01") {
		throw new Error(
			`FAIL: the detail response must carry created_at, got ${JSON.stringify(slot.detail?.created_at)}`,
		);
	}
	if (!readonlyEl.textContent.includes("2026-01-01")) {
		throw new Error(
			`FAIL: the detail view must show created_at, got ${JSON.stringify(readonlyEl.textContent.slice(0, 200))}`,
		);
	}
	if (!readonlyEl.textContent.includes("SENTINEL_DESCRIPTION")) {
		throw new Error("FAIL: the detail view must show job_description_text");
	}
	const anchors = readonlyEl.querySelectorAll("a");
	if (anchors.length !== 1) {
		throw new Error(
			`FAIL: exactly one anchor must render (job_posting_url), got ${anchors.length}`,
		);
	}
	const link = /** @type {HTMLAnchorElement} */ (anchors[0]);
	if (link.getAttribute("href") !== "https://example.com/job/123") {
		throw new Error(
			`FAIL: the posting-url anchor must carry the raw href, got ${JSON.stringify(link.getAttribute("href"))}`,
		);
	}
	if (
		link.getAttribute("target") !== "_blank" ||
		link.getAttribute("rel") !== "noopener"
	) {
		throw new Error(
			`FAIL: the posting-url anchor must open safely (target=_blank rel=noopener), got target=${JSON.stringify(link.getAttribute("target"))} rel=${JSON.stringify(link.getAttribute("rel"))}`,
		);
	}
	if (link.textContent !== "https://example.com/job/123") {
		throw new Error(
			`FAIL: the anchor text must be the URL itself, got ${JSON.stringify(link.textContent)}`,
		);
	}
});

Deno.test("detail pane: a null job_posting_url renders the em-dash placeholder with no anchor", async () => {
	resetAppsSlot();
	detailFetchBodyOverride = /** @type {unknown} */ ({
		...APP_DETAIL_FIXTURE,
		job_posting_url: null,
	});

	await openApplication("a1");

	const readonlyEl = doc.getElementById("apps-detail-readonly");
	if (!readonlyEl)
		throw new Error("harness: #apps-detail-readonly missing from index.html");
	if (readonlyEl.querySelectorAll("a").length !== 0) {
		throw new Error("FAIL: a null posting URL must not render an anchor");
	}
	if (!readonlyEl.textContent.includes("—")) {
		throw new Error(
			"FAIL: a null posting URL must render as the em-dash placeholder",
		);
	}
});

Deno.test("edit form: display-only controls fill from the record and keep a fresh form clean", () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.detail = {
		...APP_DETAIL_FIXTURE,
		created_at: "2021-02-01",
		nudge_count: 0,
		// Synthetic pin: the trailing newline is deliberate, to exercise the display-trim path.
		activity_log: "[2026-12-01] called recruiter\n",
	};
	slot.selectedId = "a1";
	openDetailEdit();

	const form = /** @type {HTMLFormElement | null} */ (
		doc.getElementById("apps-detail-edit-form")
	);
	if (!form)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	/** @type {Record<string, HTMLInputElement | HTMLTextAreaElement | null>} */
	const controls = {};
	const fillChecked = [
		...UPDATE_DISPLAY_ONLY_FIELDS,
		"created_at",
		"nudge_count",
		"date_last_nudge",
	];
	for (const name of fillChecked) {
		controls[name] =
			/** @type {HTMLInputElement | HTMLTextAreaElement | null} */ (
				form.elements.namedItem(name)
			);
	}
	if (controls.id?.value !== "a1") {
		throw new Error(
			`FAIL: the ID display must show the record id, got ${JSON.stringify(controls.id?.value)}`,
		);
	}
	if (controls.revision?.value !== "7") {
		throw new Error(
			`FAIL: the Revision display must show the stored revision, got ${JSON.stringify(controls.revision?.value)}`,
		);
	}
	if (controls.activity_log?.value !== "[2026-12-01] called recruiter") {
		throw new Error(
			`FAIL: the activity-log display must mirror the stored log minus trailing newlines, got ${JSON.stringify(controls.activity_log?.value)}`,
		);
	}
	if (controls.created_at?.value !== "2021-02-01") {
		throw new Error(
			`FAIL: the created_at control must fill from the record, got ${JSON.stringify(controls.created_at?.value)}`,
		);
	}
	if (controls.nudge_count?.value !== "0") {
		throw new Error(
			`FAIL: the nudge_count control must fill from the record, got ${JSON.stringify(controls.nudge_count?.value)}`,
		);
	}
	if (controls.date_last_nudge?.value !== "") {
		throw new Error(
			`FAIL: a NULL date_last_nudge must open empty, got ${JSON.stringify(controls.date_last_nudge?.value)}`,
		);
	}
	if (isAppsEditFormDirty()) {
		throw new Error(
			"FAIL: a freshly opened edit form must be clean - the new controls fill from the record and must not fake dirtiness",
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

// --- Runtime guards ------------------------------------------------------------

Deno.test("handleAppsSave: tristate wire + observed_revision write-guard handshake", async () => {
	const slot = JD.state.applications;
	slot.selectedId = "a1";
	slot.detailStatus = "done";
	slot.detail = APP_DETAIL_FIXTURE;
	slot.createFormOpen = false;
	slot.editing = false;
	slot.editError = "";
	slot.detailError = "";
	slot.notice = "";

	// The real entry point: fills all 45 controls from slot.detail (this is the
	// path that exercises the instanceof gating the harness exists to support).
	openDetailEdit();

	const form = doc.getElementById("apps-detail-edit-form");
	if (!form)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	// A user edits one value and clears one field; everything else stays as opened.
	const companyInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="company_name"]')
	);
	const titleInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="job_title"]')
	);
	if (!companyInput || !titleInput)
		throw new Error("harness: edit form controls missing");
	companyInput.value = "NewCo";
	titleInput.value = "";

	await handleAppsSave(
		/** @type {Event} */ (/** @type {unknown} */ ({ preventDefault() {} })),
	);

	const puts = sentRequests.filter((r) => r.method === "PUT");
	if (puts.length !== 1) {
		throw new Error(
			`FAIL: expected exactly one PUT, got ${puts.length} (${JSON.stringify(sentRequests.map((r) => `${r.method} ${r.path}`))})`,
		);
	}
	if (puts[0].path !== "/applications/a1") {
		throw new Error(
			`FAIL: PUT went to ${puts[0].path}, expected /applications/a1`,
		);
	}
	const body = /** @type {Record<string, unknown>} */ (
		/** @type {unknown} */ (puts[0].body)
	);
	if (body.observed_revision !== 7) {
		throw new Error(
			`FAIL: the save body must present observed_revision: 7 (the revision the form opened against; a stale save 400s backend-side), got ${JSON.stringify(body.observed_revision)}`,
		);
	}
	if (body.company_name !== "NewCo") {
		throw new Error(
			`FAIL: the edited company_name must be sent as a value, got ${JSON.stringify(body.company_name)}`,
		);
	}
	if (body.job_title !== null) {
		throw new Error(
			`FAIL: a cleared field must be sent as explicit null (clears the column), got ${JSON.stringify(body.job_title)}`,
		);
	}
	if ("action_state" in body) {
		throw new Error(
			"FAIL: an untouched field must be omitted from the body, not sent as null (absent = leave untouched)",
		);
	}
	if ("next_action" in body) {
		throw new Error(
			"FAIL: an untouched field must be omitted from the body, not sent as null (absent = leave untouched)",
		);
	}
});

Deno.test("handleAppsSave: activity_note is append-only - opens empty, sent trimmed when non-empty, omitted when blank, cleared after save", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.selectedId = "a1";
	slot.detailStatus = "done";
	slot.detail = /** @type {Application} */ (
		/** @type {unknown} */ ({
			...APP_DETAIL_FIXTURE,
			activity_log: "[2026-12-01] called recruiter",
		})
	);
	slot.createFormOpen = false;
	slot.editing = false;
	slot.editError = "";
	slot.detailError = "";
	slot.notice = "";

	openDetailEdit();

	const form = doc.getElementById("apps-detail-edit-form");
	if (!form)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	const noteInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="activity_note"]')
	);
	if (!noteInput) {
		throw new Error(
			"FAIL: the edit form must carry an append-only activity_note input (the manual PUT's append instruction, 0084 Increment C)",
		);
	}
	if (
		noteInput.tagName !== "INPUT" ||
		noteInput.getAttribute("type") !== "text"
	) {
		throw new Error(
			`FAIL: activity_note must be an input[type=text] like the other plain-text fields, found ${noteInput.tagName}${noteInput.tagName === "INPUT" ? `[type=${noteInput.getAttribute("type")}]` : ""}`,
		);
	}
	if (noteInput.value !== "") {
		throw new Error(
			`FAIL: activity_note must open EMPTY - append-only means the form never displays or rewrites the stored log, got ${JSON.stringify(noteInput.value)}`,
		);
	}
	if (isAppsEditFormDirty()) {
		throw new Error(
			"FAIL: a freshly opened form (empty note) must not be dirty",
		);
	}

	noteInput.value = "typed but unsaved";
	if (!isAppsEditFormDirty()) {
		throw new Error(
			"FAIL: a typed activity_note is an unsaved change; isAppsEditFormDirty must report it (the cancel confirm depends on it)",
		);
	}
	noteInput.value = "";
	if (isAppsEditFormDirty()) {
		throw new Error("FAIL: clearing the note must return the form to clean");
	}

	sentRequests.length = 0;
	noteInput.value = "   ";
	await handleAppsSave(
		/** @type {Event} */ (/** @type {unknown} */ ({ preventDefault() {} })),
	);
	let puts = sentRequests.filter((r) => r.method === "PUT");
	if (puts.length !== 0) {
		throw new Error(
			`FAIL: a whitespace-only note is not a change; the save must be blocked by the "No fields changed." guard, got ${puts.length} PUT(s)`,
		);
	}
	if (slot.editError !== "No fields changed.") {
		throw new Error(
			`FAIL: a blank note must leave the empty-save guard in place, got ${JSON.stringify(slot.editError)}`,
		);
	}

	noteInput.value = "  called back re: referral  ";
	await handleAppsSave(
		/** @type {Event} */ (/** @type {unknown} */ ({ preventDefault() {} })),
	);
	puts = sentRequests.filter((r) => r.method === "PUT");
	if (puts.length !== 1) {
		throw new Error(
			`FAIL: a note-only save must fire exactly one PUT (the empty-save guard must not block it), got ${puts.length}`,
		);
	}
	const body = /** @type {Record<string, unknown>} */ (
		/** @type {unknown} */ (puts[0].body)
	);
	if (body.activity_note !== "called back re: referral") {
		throw new Error(
			`FAIL: the save body must carry the trimmed note as activity_note, got ${JSON.stringify(body.activity_note)}`,
		);
	}
	if ("job_title" in body || "company_name" in body) {
		throw new Error(
			`FAIL: a note-only save must omit untouched tristate fields, got ${JSON.stringify(body)}`,
		);
	}
	if (noteInput.value !== "") {
		throw new Error(
			`FAIL: the note input must be cleared after a successful save (the form stays open; a stale value would double-append), got ${JSON.stringify(noteInput.value)}`,
		);
	}
});

Deno.test("handleAppsSave: display-only controls (id, revision, activity_log) never reach the PUT body, while a typed activity_note does", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.selectedId = "a1";
	slot.detailStatus = "done";
	slot.detail = /** @type {Application} */ (
		/** @type {unknown} */ ({
			...APP_DETAIL_FIXTURE,
			activity_log: "[2026-12-01] called recruiter",
		})
	);
	slot.createFormOpen = false;
	slot.editing = false;
	slot.editError = "";
	slot.detailError = "";
	slot.notice = "";

	openDetailEdit();

	const form = doc.getElementById("apps-detail-edit-form");
	if (!form)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	const idInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="id"]')
	);
	const revisionInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="revision"]')
	);
	const activityLogInput = /** @type {HTMLTextAreaElement | null} */ (
		form.querySelector('[name="activity_log"]')
	);
	if (!idInput || !revisionInput || !activityLogInput)
		throw new Error(
			"harness: the display-only controls (id, revision, activity_log) are missing from the edit form",
		);
	if (idInput.value !== "a1") {
		throw new Error(
			`FAIL: the id display must mirror the record before the invariant is meaningful, got ${JSON.stringify(idInput.value)}`,
		);
	}
	if (revisionInput.value !== "7") {
		throw new Error(
			`FAIL: the revision display must mirror the record before the invariant is meaningful, got ${JSON.stringify(revisionInput.value)}`,
		);
	}
	if (activityLogInput.value !== "[2026-12-01] called recruiter") {
		throw new Error(
			`FAIL: the activity-log display must mirror the record before the invariant is meaningful, got ${JSON.stringify(activityLogInput.value)}`,
		);
	}

	const companyInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="company_name"]')
	);
	const noteInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="activity_note"]')
	);
	if (!companyInput || !noteInput)
		throw new Error("harness: edit form controls missing");
	companyInput.value = "NewCo";
	noteInput.value = "called back re: referral";

	sentRequests.length = 0;
	await handleAppsSave(
		/** @type {Event} */ (/** @type {unknown} */ ({ preventDefault() {} })),
	);

	const puts = sentRequests.filter((r) => r.method === "PUT");
	if (puts.length !== 1) {
		throw new Error(
			`FAIL: expected exactly one PUT, got ${puts.length} (${JSON.stringify(sentRequests.map((r) => `${r.method} ${r.path}`))})`,
		);
	}
	const body = /** @type {Record<string, unknown>} */ (
		/** @type {unknown} */ (puts[0].body)
	);
	for (const key of UPDATE_DISPLAY_ONLY_FIELDS) {
		if (key in body) {
			throw new Error(
				`FAIL: display-only key "${key}" reached the PUT body - id/revision/activity_log mirror stored state and are never sent (the append-only activity_note input is the note channel)`,
			);
		}
	}
	if (body.activity_note !== "called back re: referral") {
		throw new Error(
			`FAIL: the typed activity_note must be sent - it is the append-only channel, distinct from the display-only activity_log, got ${JSON.stringify(body.activity_note)}`,
		);
	}
	if (body.company_name !== "NewCo") {
		throw new Error(
			`FAIL: the edited company_name must be sent as a value, got ${JSON.stringify(body.company_name)}`,
		);
	}
});

Deno.test("save failure renders in the bottom edit-error slot beside Save/Cancel, not the top detail banner", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.selectedId = "a1";
	slot.detailStatus = "done";
	slot.detail = APP_DETAIL_FIXTURE;
	putFailStatus = 400;

	openDetailEdit();
	const form = doc.getElementById("apps-detail-edit-form");
	if (!form)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	const companyInput = /** @type {HTMLInputElement | null} */ (
		form.querySelector('[name="company_name"]')
	);
	if (!companyInput) throw new Error("harness: company_name control missing");
	companyInput.value = "NewCo";

	await handleAppsSave(
		/** @type {Event} */ (/** @type {unknown} */ ({ preventDefault() {} })),
	);

	if (!slot.editError.includes("400")) {
		throw new Error(
			`FAIL: a failed save must surface the raw backend error in slot.editError, got ${JSON.stringify(slot.editError)}`,
		);
	}
	if (slot.detailError !== "") {
		throw new Error(
			`FAIL: a save error must not land in the top detail banner (slot.detailError), got ${JSON.stringify(slot.detailError)}`,
		);
	}
	const editErr = doc.getElementById("apps-edit-error");
	const detailErr = doc.getElementById("apps-detail-error");
	if (!editErr || !detailErr)
		throw new Error("harness: edit/detail error elements missing");
	if (editErr.hidden || !editErr.innerText.includes("400")) {
		throw new Error(
			`FAIL: #apps-edit-error must be visible with the raw save error, got hidden=${editErr.hidden} text=${JSON.stringify(editErr.innerText)}`,
		);
	}
	if (!detailErr.hidden) {
		throw new Error(
			`FAIL: #apps-detail-error must stay hidden for a save failure, got text=${JSON.stringify(detailErr.innerText)}`,
		);
	}
});

// --- Chip-navigation guards ---------------------------------------------------

/** Puts JD.state.applications back to the pristine baseline (state.js shape). */
function resetAppsSlot() {
	const slot = JD.state.applications;
	slot.listStatus = "idle";
	slot.items = [];
	slot.listError = "";
	slot.createFormOpen = false;
	slot.createError = "";
	slot.selectedId = null;
	slot.expandedId = null;
	slot.detailStatus = "idle";
	slot.detail = null;
	slot.detailError = "";
	slot.editing = false;
	slot.editError = "";
	slot.editEntry = "detail";
	slot.linkedConvsStatus = "idle";
	slot.linkedConvs = [];
	slot.linkedConvsError = "";
	slot.notice = "";
	confirmAnswer = true;
	confirmLog.length = 0;
	confirmSnaps.length = 0;
	detailFetchGate = null;
	detailFetchFailStatus = null;
	putFailStatus = null;
	detailFetchBodyOverride = null;
}

Deno.test("chip click over an open create form (clean): the form closes, the chip's detail lands, and the back button then works", async () => {
	resetAppsSlot();
	openCreateForm();
	const slot = JD.state.applications;
	if (!slot.createFormOpen)
		throw new Error("harness: openCreateForm did not open the create form");
	const createForm = doc.getElementById("apps-create-form");
	const detailPane = doc.getElementById("apps-detail-pane");
	const listPane = doc.getElementById("apps-list-pane");
	const backBtn = doc.getElementById("apps-back-btn");
	if (!createForm || !detailPane || !listPane || !backBtn)
		throw new Error("harness: apps panes missing from index.html");
	if (confirmLog.length !== 0)
		throw new Error(
			`FAIL: a clean create form must not prompt for discard, got ${JSON.stringify(confirmLog)}`,
		);

	await openApplication("a1");

	if (confirmLog.length !== 0)
		throw new Error(
			`FAIL: a clean create form must navigate without a discard prompt, got ${JSON.stringify(confirmLog)}`,
		);
	if (slot.createFormOpen)
		throw new Error(
			"FAIL: the create form must close when a chip navigates to a detail (the bug: it stayed open and won over the detail pane)",
		);
	if (!createForm.hidden)
		throw new Error(
			"FAIL: #apps-create-form must be hidden after chip navigation",
		);
	if (detailPane.hidden)
		throw new Error(
			"FAIL: #apps-detail-pane must be visible after chip navigation",
		);
	if (slot.selectedId !== "a1" || slot.detailStatus !== "done") {
		throw new Error(
			`FAIL: the chip's application detail must load, got selectedId=${JSON.stringify(slot.selectedId)} detailStatus=${slot.detailStatus}`,
		);
	}
	if (slot.detail?.company_name !== "OldCo") {
		throw new Error(
			`FAIL: the detail must be the chip's application, got ${JSON.stringify(slot.detail)}`,
		);
	}
	// The dead "back to list" symptom: on this landing the back button must
	// behave like normal navigation - visible, and returning to the list.
	if (backBtn.hidden)
		throw new Error(
			"FAIL: the back button must be visible on the detail landing",
		);
	backToList();
	if (slot.selectedId !== null)
		throw new Error(
			"FAIL: backToList must clear the selection after chip navigation",
		);
	if (listPane.hidden)
		throw new Error(
			"FAIL: backToList must reveal the list pane after chip navigation (the bug: the create form kept it hidden)",
		);
	if (!backBtn.hidden)
		throw new Error("FAIL: the back button must hide once back at the list");
});

Deno.test("chip click over an open create form (dirty): the discard prompt decides - Yes closes the form and lands on the detail", async () => {
	resetAppsSlot();
	confirmAnswer = true;
	openCreateForm();
	const createForm = doc.getElementById("apps-create-form");
	if (!createForm)
		throw new Error("harness: #apps-create-form missing from index.html");
	const companyInput = /** @type {HTMLInputElement | null} */ (
		createForm.querySelector('[name="company_name"]')
	);
	if (!companyInput) throw new Error("harness: company_name control missing");
	companyInput.value = "Acme Corp";
	if (!isAppsCreateFormDirty())
		throw new Error(
			"harness: the create form must read as dirty with a typed company name",
		);
	window.switchView("conversation");

	await openApplication("a1");

	if (confirmLog.length !== 1)
		throw new Error(
			`FAIL: a dirty create form must prompt exactly once on chip navigation, got ${JSON.stringify(confirmLog)}`,
		);
	if (!confirmLog[0].includes("Discard"))
		throw new Error(
			`FAIL: the chip-navigation prompt must ask about discarding, got ${JSON.stringify(confirmLog[0])}`,
		);
	if (confirmSnaps.length !== 1)
		throw new Error("harness: the confirm snapshot was not captured");
	if (confirmSnaps[0].activeViewId !== "applications-view")
		throw new Error(
			`FAIL: the user must arrive at the form before the alert appears; at prompt time the active view was ${JSON.stringify(confirmSnaps[0].activeViewId)}`,
		);
	if (confirmSnaps[0].createFormHidden !== false)
		throw new Error(
			"FAIL: the create form must be visible at prompt time (the alert preceded the form)",
		);
	const slot = JD.state.applications;
	if (slot.createFormOpen)
		throw new Error("FAIL: answering Yes must close the create form");
	if (companyInput.value !== "")
		throw new Error(
			"FAIL: answering Yes must reset the discarded form; the typed value survived",
		);
	if (slot.selectedId !== "a1" || slot.detailStatus !== "done") {
		throw new Error(
			`FAIL: answering Yes must land on the chip's application detail, got selectedId=${JSON.stringify(slot.selectedId)} detailStatus=${slot.detailStatus}`,
		);
	}
});

Deno.test("chip click over an open create form (dirty): No keeps the form and issues no navigation", async () => {
	resetAppsSlot();
	confirmAnswer = false;
	openCreateForm();
	const createForm = doc.getElementById("apps-create-form");
	if (!createForm)
		throw new Error("harness: #apps-create-form missing from index.html");
	const companyInput = /** @type {HTMLInputElement | null} */ (
		createForm.querySelector('[name="company_name"]')
	);
	if (!companyInput) throw new Error("harness: company_name control missing");
	companyInput.value = "Acme Corp";
	window.switchView("conversation");
	const requestsBefore = sentRequests.length;

	await openApplication("a1");

	if (confirmLog.length !== 1)
		throw new Error(
			`FAIL: a dirty create form must prompt exactly once on chip navigation, got ${JSON.stringify(confirmLog)}`,
		);
	if (confirmSnaps.length !== 1)
		throw new Error("harness: the confirm snapshot was not captured");
	if (confirmSnaps[0].activeViewId !== "applications-view")
		throw new Error(
			`FAIL: the user must arrive at the form before the alert appears; at prompt time the active view was ${JSON.stringify(confirmSnaps[0].activeViewId)}`,
		);
	if (confirmSnaps[0].createFormHidden !== false)
		throw new Error(
			"FAIL: the create form must be visible at prompt time (the alert preceded the form)",
		);
	const slot = JD.state.applications;
	if (!slot.createFormOpen)
		throw new Error(
			"FAIL: answering No must keep the create form open (the user chose to keep their input)",
		);
	if (companyInput.value !== "Acme Corp")
		throw new Error(
			"FAIL: answering No must preserve the typed value untouched",
		);
	if (slot.selectedId !== null)
		throw new Error(
			`FAIL: answering No must not navigate to a detail; selectedId became ${JSON.stringify(slot.selectedId)}`,
		);
	if (doc.querySelector("#main-pane .view.active")?.id !== "applications-view")
		throw new Error(
			"FAIL: answering No must leave the user on the applications view so they can save the form",
		);
	if (createForm.hidden)
		throw new Error(
			"FAIL: answering No must leave the create form visible so the user can save it",
		);
	const detailFetches = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.path === "/applications/a1");
	if (detailFetches.length !== 0)
		throw new Error(
			`FAIL: answering No must not fetch the application detail; got ${detailFetches.length} request(s)`,
		);
});

Deno.test("chip click lands on a complete detail without a flash: the cached list record fills the detail pane during the pending fetch", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.items = [APP_DETAIL_FIXTURE];
	/** @type {() => void} */
	let releaseDetail = () => {};
	detailFetchGate = new Promise((resolve) => {
		releaseDetail = () => resolve(undefined);
	});

	const pending = openApplication("a1");

	const detailPane = doc.getElementById("apps-detail-pane");
	const readonlyEl = doc.getElementById("apps-detail-readonly");
	const detailPending = doc.getElementById("apps-detail-pending");
	const editBtn = doc.getElementById("apps-edit-btn");
	if (!detailPane || !readonlyEl || !detailPending || !editBtn)
		throw new Error("harness: apps detail elements missing from index.html");
	if (slot.detailStatus !== "pending")
		throw new Error(
			`FAIL: the detail fetch must still be in flight, got detailStatus=${slot.detailStatus}`,
		);
	if (slot.detail?.company_name !== "OldCo")
		throw new Error(
			`FAIL: the detail must be seeded from the list cache before the fetch lands, got ${JSON.stringify(slot.detail)}`,
		);
	if (detailPane.hidden)
		throw new Error("FAIL: the detail pane must be visible");
	if (readonlyEl.hidden)
		throw new Error(
			"FAIL: the readonly detail content must not flash - it must be visible during the pending fetch (the cache holds the full record)",
		);
	if (!readonlyEl.textContent.includes("OldCo"))
		throw new Error(
			`FAIL: the readonly detail must render the cached record's content during the pending fetch, got ${JSON.stringify(readonlyEl.textContent.slice(0, 200))}`,
		);
	if (!detailPending.hidden)
		throw new Error(
			"FAIL: the loading spinner must not show once the content is already on screen",
		);
	if (editBtn.hidden)
		throw new Error(
			"FAIL: the action buttons must not pop in after the content spawns",
		);

	releaseDetail();
	await pending;

	const settledStatus = /** @type {string} */ (slot.detailStatus);
	if (settledStatus !== "done")
		throw new Error(
			`FAIL: releasing the gate must settle the detail, got detailStatus=${slot.detailStatus}`,
		);
	if (slot.detail?.company_name !== "OldCo")
		throw new Error(
			`FAIL: the fetched detail must replace the seed, got ${JSON.stringify(slot.detail)}`,
		);
	if (readonlyEl.hidden)
		throw new Error("FAIL: the readonly detail must stay visible once done");
});

Deno.test("cache miss: a chip for an id absent from the list cache surfaces an explicit error, and a successful fetch clears it", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	// The list cache is empty (e.g. GET /applications failed while chips from an
	// earlier sync remain on screen); the detail fetch is held open so the
	// intermediate error state is observable.
	/** @type {() => void} */
	let releaseDetail = () => {};
	detailFetchGate = new Promise((resolve) => {
		releaseDetail = () => resolve(undefined);
	});

	const pending = openApplication("a1");

	if (slot.detailStatus !== "error")
		throw new Error(
			`FAIL: a cache miss must surface an explicit error state, got detailStatus=${slot.detailStatus}`,
		);
	if (slot.detail !== null)
		throw new Error(
			`FAIL: a cache miss must not leave a seeded detail, got ${JSON.stringify(slot.detail)}`,
		);
	if (!slot.detailError.includes("a1"))
		throw new Error(
			`FAIL: the cache-miss error must name the application id, got ${JSON.stringify(slot.detailError)}`,
		);
	if (!slot.detailError.toLowerCase().includes("cache"))
		throw new Error(
			`FAIL: the cache-miss error must say what was missed, got ${JSON.stringify(slot.detailError)}`,
		);
	const detailErr = doc.getElementById("apps-detail-error");
	if (!detailErr)
		throw new Error("harness: #apps-detail-error missing from index.html");
	if (detailErr.hidden)
		throw new Error(
			"FAIL: the cache-miss error banner must be visible while the detail is unresolved",
		);
	if (!detailErr.innerText.includes("a1"))
		throw new Error(
			`FAIL: the banner must carry the raw cache-miss details, got ${JSON.stringify(detailErr.innerText)}`,
		);

	releaseDetail();
	await pending;

	const settledStatus = /** @type {string} */ (slot.detailStatus);
	if (settledStatus !== "done")
		throw new Error(
			`FAIL: a successful fetch must recover the detail, got detailStatus=${slot.detailStatus}`,
		);
	const settledDetail = /** @type {Application | null} */ (slot.detail);
	if (settledDetail?.company_name !== "OldCo")
		throw new Error(
			`FAIL: the fetched detail must fill the pane after the cache miss, got ${JSON.stringify(slot.detail)}`,
		);
	if (slot.detailError !== "")
		throw new Error(
			`FAIL: the cache-miss error must clear once the fetch succeeds, got ${JSON.stringify(slot.detailError)}`,
		);
	if (!detailErr.hidden)
		throw new Error(
			"FAIL: the error banner must hide once the detail recovers",
		);
});

Deno.test("cache miss plus a 404 detail fetch: the raw backend error surfaces and the view stays navigable", async () => {
	resetAppsSlot();
	detailFetchFailStatus = 404;
	const slot = JD.state.applications;

	await openApplication("a1");

	if (slot.detailStatus !== "error")
		throw new Error(
			`FAIL: the 404 must leave the detail in the error state, got detailStatus=${slot.detailStatus}`,
		);
	if (slot.detail !== null)
		throw new Error(
			`FAIL: the 404 must not leave a seeded detail, got ${JSON.stringify(slot.detail)}`,
		);
	if (!slot.detailError.includes("404"))
		throw new Error(
			`FAIL: the surfaced error must carry the raw HTTP status, got ${JSON.stringify(slot.detailError)}`,
		);
	if (!slot.detailError.includes("a1"))
		throw new Error(
			`FAIL: the surfaced error must name the application id, got ${JSON.stringify(slot.detailError)}`,
		);
	const detailErr = doc.getElementById("apps-detail-error");
	if (!detailErr)
		throw new Error("harness: #apps-detail-error missing from index.html");
	if (detailErr.hidden)
		throw new Error("FAIL: the error banner must be visible");
	const backBtn = doc.getElementById("apps-back-btn");
	if (!backBtn)
		throw new Error("harness: #apps-back-btn missing from index.html");
	if (backBtn.hidden)
		throw new Error(
			"FAIL: the user must still be able to navigate back to the list after the error",
		);
});

Deno.test("edit entry lands on a filled form without a flash: the cached record fills the edit form during the pending fetch, then the fresh fetch overwrites it in place", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.items = [APP_DETAIL_FIXTURE];
	detailFetchBodyOverride = {
		...APP_DETAIL_FIXTURE,
		company_name: "FreshCo",
	};
	/** @type {() => void} */
	let releaseDetail = () => {};
	detailFetchGate = new Promise((resolve) => {
		releaseDetail = () => resolve(undefined);
	});

	const pending = openApplicationEdit("a1");

	if (slot.detailStatus !== "pending")
		throw new Error(
			`FAIL: the detail fetch must still be in flight, got detailStatus=${slot.detailStatus}`,
		);
	const editForm = doc.getElementById("apps-detail-edit-form");
	const detailPending = doc.getElementById("apps-detail-pending");
	const companyInput = /** @type {HTMLInputElement | null} */ (
		editForm?.querySelector('[name="company_name"]')
	);
	if (!editForm || !detailPending || !companyInput)
		throw new Error("harness: edit form controls missing from index.html");
	if (!slot.editing)
		throw new Error(
			"FAIL: the edit form must be in edit mode the moment edit entry lands, not after the fetch",
		);
	if (editForm.hidden)
		throw new Error(
			"FAIL: the edit form must be visible during the pending fetch (the cache holds the full record)",
		);
	if (companyInput.value !== "OldCo")
		throw new Error(
			`FAIL: the form must be seeded from the list cache before the fetch lands, got ${JSON.stringify(companyInput.value)}`,
		);
	if (!detailPending.hidden)
		throw new Error(
			"FAIL: the loading frame must not show once the form content is already on screen",
		);

	releaseDetail();
	await pending;

	const settledStatus = /** @type {string} */ (slot.detailStatus);
	if (settledStatus !== "done")
		throw new Error(
			`FAIL: releasing the gate must settle the detail, got detailStatus=${slot.detailStatus}`,
		);
	const settledDetail = /** @type {Application | null} */ (slot.detail);
	if (settledDetail?.company_name !== "FreshCo")
		throw new Error(
			`FAIL: the fresh fetch result must overwrite the seeded detail, got ${JSON.stringify(slot.detail)}`,
		);
	const settledCompany = /** @type {string} */ (companyInput.value);
	if (settledCompany !== "FreshCo")
		throw new Error(
			`FAIL: the fresh fetch result must overwrite the seeded form value in place, got ${JSON.stringify(companyInput.value)}`,
		);
	const companyInputAfter = /** @type {HTMLInputElement | null} */ (
		editForm.querySelector('[name="company_name"]')
	);
	if (companyInputAfter !== companyInput)
		throw new Error(
			"FAIL: the overwrite must be in place; the form control node must be the same one the user saw during the fetch",
		);
});

Deno.test("edit entry over a cache miss: the explicit error surfaces while the fetch runs, and a successful fetch recovers into the edit form", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	/** @type {() => void} */
	let releaseDetail = () => {};
	detailFetchGate = new Promise((resolve) => {
		releaseDetail = () => resolve(undefined);
	});

	const pending = openApplicationEdit("a1");

	if (slot.detailStatus !== "error")
		throw new Error(
			`FAIL: a cache miss on the edit-entry path must surface an explicit error state, got detailStatus=${slot.detailStatus}`,
		);
	if (slot.detail !== null)
		throw new Error(
			`FAIL: a cache miss must not leave a seeded detail, got ${JSON.stringify(slot.detail)}`,
		);
	if (!slot.detailError.includes("a1"))
		throw new Error(
			`FAIL: the cache-miss error must name the application id, got ${JSON.stringify(slot.detailError)}`,
		);
	if (!slot.detailError.toLowerCase().includes("cache"))
		throw new Error(
			`FAIL: the cache-miss error must say what was missed, got ${JSON.stringify(slot.detailError)}`,
		);
	const detailErr = doc.getElementById("apps-detail-error");
	const editForm = doc.getElementById("apps-detail-edit-form");
	const backBtn = doc.getElementById("apps-back-btn");
	if (!detailErr || !editForm || !backBtn)
		throw new Error("harness: apps detail elements missing from index.html");
	if (detailErr.hidden)
		throw new Error(
			"FAIL: the cache-miss error banner must be visible while the detail is unresolved",
		);
	if (!detailErr.innerText.includes("a1"))
		throw new Error(
			`FAIL: the banner must carry the raw cache-miss details, got ${JSON.stringify(detailErr.innerText)}`,
		);
	if (slot.editing)
		throw new Error(
			"FAIL: a cache miss must not open the edit form; there is no content to edit",
		);
	if (!editForm.hidden)
		throw new Error(
			"FAIL: the edit form must stay hidden when the seed missed",
		);
	if (backBtn.hidden)
		throw new Error(
			"FAIL: the user must still be able to navigate back to the list after the error",
		);

	releaseDetail();
	await pending;

	const settledStatus = /** @type {string} */ (slot.detailStatus);
	if (settledStatus !== "done")
		throw new Error(
			`FAIL: a successful fetch must recover the detail, got detailStatus=${slot.detailStatus}`,
		);
	const settledDetail = /** @type {Application | null} */ (slot.detail);
	if (settledDetail?.company_name !== "OldCo")
		throw new Error(
			`FAIL: the fetched detail must fill the form after the cache miss, got ${JSON.stringify(slot.detail)}`,
		);
	if (slot.detailError !== "")
		throw new Error(
			`FAIL: the cache-miss error must clear once the fetch succeeds, got ${JSON.stringify(slot.detailError)}`,
		);
	if (!detailErr.hidden)
		throw new Error(
			"FAIL: the error banner must hide once the detail recovers",
		);
	if (!slot.editing)
		throw new Error("FAIL: recovery must land the user in the edit form");
	if (editForm.hidden)
		throw new Error(
			"FAIL: the edit form must be visible once the fetch recovers the record",
		);
	const companyInput = /** @type {HTMLInputElement | null} */ (
		editForm.querySelector('[name="company_name"]')
	);
	if (!companyInput) throw new Error("harness: edit form company_name missing");
	if (companyInput.value !== "OldCo")
		throw new Error(
			`FAIL: the recovered form must carry the fetched record, got ${JSON.stringify(companyInput.value)}`,
		);
});

Deno.test("chip click over a dirty detail edit form: the form is on screen before the prompt; Yes discards and lands on the chip's detail", async () => {
	resetAppsSlot();
	confirmAnswer = true;
	const slot = JD.state.applications;
	slot.selectedId = "a1";
	slot.detailStatus = "done";
	slot.detail = APP_DETAIL_FIXTURE;
	openDetailEdit();
	const editForm = doc.getElementById("apps-detail-edit-form");
	if (!editForm)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	const companyInput = /** @type {HTMLInputElement | null} */ (
		editForm.querySelector('[name="company_name"]')
	);
	if (!companyInput) throw new Error("harness: edit form company_name missing");
	companyInput.value = "NewCo";
	window.switchView("conversation");
	const requestsBefore = sentRequests.length;

	await openApplication("a1");

	if (confirmLog.length !== 1)
		throw new Error(
			`FAIL: a dirty detail edit form must prompt exactly once on chip navigation, got ${JSON.stringify(confirmLog)}`,
		);
	if (!confirmLog[0].includes("Discard"))
		throw new Error(
			`FAIL: the chip-navigation prompt must ask about discarding, got ${JSON.stringify(confirmLog[0])}`,
		);
	if (confirmSnaps.length !== 1)
		throw new Error("harness: the confirm snapshot was not captured");
	if (confirmSnaps[0].activeViewId !== "applications-view")
		throw new Error(
			`FAIL: the user must arrive at the form before the alert appears; at prompt time the active view was ${JSON.stringify(confirmSnaps[0].activeViewId)}`,
		);
	if (confirmSnaps[0].editFormHidden !== false)
		throw new Error(
			"FAIL: the detail edit form must be visible at prompt time (the alert preceded the form)",
		);
	if (slot.editing) throw new Error("FAIL: answering Yes must exit edit mode");
	if (slot.selectedId !== "a1" || slot.detailStatus !== "done")
		throw new Error(
			`FAIL: answering Yes must land on the chip's application detail, got selectedId=${JSON.stringify(slot.selectedId)} detailStatus=${slot.detailStatus}`,
		);
	if (!editForm.hidden)
		throw new Error("FAIL: the edit form must be hidden once edit mode exits");
	const detailFetches = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.method === "GET" && r.path === "/applications/a1");
	if (detailFetches.length !== 1)
		throw new Error(
			`FAIL: answering Yes must fetch the chip's detail exactly once, got ${detailFetches.length} request(s)`,
		);
});

Deno.test("chip click over a dirty detail edit form: cancel keeps the user on the form with their input intact", async () => {
	resetAppsSlot();
	confirmAnswer = false;
	const slot = JD.state.applications;
	slot.selectedId = "a1";
	slot.detailStatus = "done";
	slot.detail = APP_DETAIL_FIXTURE;
	openDetailEdit();
	const editForm = doc.getElementById("apps-detail-edit-form");
	if (!editForm)
		throw new Error("harness: #apps-detail-edit-form missing from index.html");
	const companyInput = /** @type {HTMLInputElement | null} */ (
		editForm.querySelector('[name="company_name"]')
	);
	if (!companyInput) throw new Error("harness: edit form company_name missing");
	companyInput.value = "NewCo";
	window.switchView("conversation");
	const requestsBefore = sentRequests.length;

	await openApplication("a1");

	if (confirmLog.length !== 1)
		throw new Error(
			`FAIL: a dirty detail edit form must prompt exactly once on chip navigation, got ${JSON.stringify(confirmLog)}`,
		);
	if (confirmSnaps.length !== 1)
		throw new Error("harness: the confirm snapshot was not captured");
	if (confirmSnaps[0].activeViewId !== "applications-view")
		throw new Error(
			`FAIL: the user must arrive at the form before the alert appears; at prompt time the active view was ${JSON.stringify(confirmSnaps[0].activeViewId)}`,
		);
	if (confirmSnaps[0].editFormHidden !== false)
		throw new Error(
			"FAIL: the detail edit form must be visible at prompt time (the alert preceded the form)",
		);
	if (!slot.editing)
		throw new Error(
			"FAIL: answering cancel must keep edit mode so the user can save their changes",
		);
	if (companyInput.value !== "NewCo")
		throw new Error(
			"FAIL: answering cancel must preserve the edited value untouched",
		);
	if (slot.detail?.company_name !== "OldCo")
		throw new Error(
			`FAIL: answering cancel must not touch the loaded detail, got ${JSON.stringify(slot.detail)}`,
		);
	if (editForm.hidden)
		throw new Error(
			"FAIL: answering cancel must leave the edit form visible so the user can save it",
		);
	const detailFetches = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.method === "GET" && r.path === "/applications/a1");
	if (detailFetches.length !== 0)
		throw new Error(
			`FAIL: answering cancel must not navigate to another detail; got ${detailFetches.length} request(s)`,
		);
});

Deno.test("#apps-import-btn is visible only on the main applications list view", async () => {
	resetAppsSlot();
	window.renderApplicationsView();
	const importBtn = doc.getElementById("apps-import-btn");
	if (!importBtn)
		throw new Error("harness: #apps-import-btn missing from index.html");
	if (importBtn.hidden)
		throw new Error(
			"FAIL: the import launcher must be visible on the applications list view",
		);

	await openApplication("a1");

	if (JD.state.applications.selectedId !== "a1")
		throw new Error("harness: openApplication did not enter the detail state");
	if (!importBtn.hidden)
		throw new Error(
			"FAIL: the import launcher must be hidden in the application detail view (the bug: it persisted outside the list)",
		);

	backToList();
	if (importBtn.hidden)
		throw new Error(
			"FAIL: returning to the applications list must reveal the import launcher",
		);
});

// --- Expanded-row delete guard ---------------------------------------------------

Deno.test("expanded-row Delete: clones the detail delete flow (confirm, DELETE /applications/:id, list + expanded state cleanup)", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.listStatus = "done";
	slot.items = [APP_DETAIL_FIXTURE];
	slot.expandedId = "a1";
	slot.selectedId = null;
	window.renderApplicationsView();

	const actionsRow = doc.querySelector(".apps-expand-actions");
	if (!actionsRow)
		throw new Error(
			"harness: the expanded row rendered no .apps-expand-actions",
		);
	const deleteBtn = Array.from(actionsRow.querySelectorAll("button")).find(
		(b) => b.innerText === "Delete",
	);
	if (!deleteBtn) {
		throw new Error(
			`FAIL: the expanded row's action row must carry a Delete button (present: ${JSON.stringify(Array.from(actionsRow.querySelectorAll("button")).map((b) => b.innerText))}) - the user must be able to clean up a row without opening its detail view`,
		);
	}
	if (!deleteBtn.classList.contains("danger-btn")) {
		throw new Error(
			`FAIL: the expanded-row Delete must reuse the detail delete button's danger-btn styling (#apps-delete-btn), got class ${JSON.stringify(deleteBtn.className)}`,
		);
	}

	const requestsBefore = sentRequests.length;
	confirmAnswer = true;
	deleteBtn.click();
	await new Promise((r) => setTimeout(r, 20));

	const prompts = confirmLog;
	if (prompts.length !== 1) {
		throw new Error(
			`FAIL: the expanded-row Delete must prompt exactly once via confirm() (same as the detail flow), got ${JSON.stringify(prompts)}`,
		);
	}
	if (!prompts[0].includes('Delete application "OldCo"?')) {
		throw new Error(
			`FAIL: the confirm prompt must name the application (company label), got ${JSON.stringify(prompts[0])}`,
		);
	}
	const dels = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.method === "DELETE");
	if (dels.length !== 1 || dels[0].path !== "/applications/a1") {
		throw new Error(
			`FAIL: the expanded-row Delete must fire exactly one DELETE /applications/a1, got ${JSON.stringify(dels)}`,
		);
	}
	if (slot.items.some((item) => item.id === "a1")) {
		throw new Error(
			`FAIL: after deletion the list must no longer contain the application, got ${JSON.stringify(slot.items.map((i) => i.id))}`,
		);
	}
	if (slot.expandedId !== null) {
		throw new Error(
			`FAIL: the deleted id must not linger in slot.expandedId, got ${JSON.stringify(slot.expandedId)}`,
		);
	}
	if (!slot.notice.includes("Deleted application a1")) {
		throw new Error(
			`FAIL: the post-delete notice must report the deletion (mirroring the detail flow), got ${JSON.stringify(slot.notice)}`,
		);
	}
});

Deno.test("expanded-row Delete: declining the confirm leaves the row and state untouched", async () => {
	resetAppsSlot();
	const slot = JD.state.applications;
	slot.listStatus = "done";
	slot.items = [APP_DETAIL_FIXTURE];
	slot.expandedId = "a1";
	slot.selectedId = null;
	window.renderApplicationsView();

	const actionsRow = doc.querySelector(".apps-expand-actions");
	const deleteBtn = actionsRow
		? Array.from(actionsRow.querySelectorAll("button")).find(
				(b) => b.innerText === "Delete",
			)
		: undefined;
	if (!deleteBtn) {
		throw new Error(
			"FAIL: the expanded row's action row must carry a Delete button",
		);
	}

	const requestsBefore = sentRequests.length;
	confirmAnswer = false;
	deleteBtn.click();
	await new Promise((r) => setTimeout(r, 20));

	const dels = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.method === "DELETE");
	if (dels.length !== 0) {
		throw new Error(
			`FAIL: declining the confirm must not DELETE anything, got ${JSON.stringify(dels)}`,
		);
	}
	if (!slot.items.some((item) => item.id === "a1")) {
		throw new Error(
			"FAIL: declining the confirm must keep the row in the list",
		);
	}
	if (slot.expandedId !== "a1") {
		throw new Error(
			`FAIL: declining the confirm must keep the row expanded, got ${JSON.stringify(slot.expandedId)}`,
		);
	}
});
