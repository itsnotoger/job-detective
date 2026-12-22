/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	HTMLInputElement as HappyDomHTMLInputElement,
	HTMLSelectElement as HappyDomHTMLSelectElement,
	HTMLTextAreaElement as HappyDomHTMLTextAreaElement,
	Window as HappyDomWindow,
} from "happy-dom";

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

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

globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };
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

globalThis.confirm = () => false;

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
	let body;
	if (path === "/" && method === "GET") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = [];
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
	} else {
		body = {};
	}
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status: 200,
			headers: { "Content-Type": "application/json" },
		}),
	);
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
// biome-ignore lint/security/noGlobalEval: classic-script fidelity - the harness must reproduce browser <script> global scope
globalThis.eval(loadedTexts.join(";\n"));

window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 25));

/**
 * @param {number} count
 */
function seedItems(count) {
	JD.state.applications.items = /** @type {Array<ApplicationListItem>} */ (
		Array.from({ length: count }, (_, i) => ({
			id: `app-${i}`,
			company_name: `Co-${i}`,
			job_title: `Title-${i}`,
			action_state: "active",
			outcome: null,
			verdict_score: null,
			created_at: "2026-01-01 12:00:00",
		}))
	);
	JD.state.applications.listStatus = "done";
	JD.state.applications.listError = "";
	JD.state.applications.notice = "";
}

/**
 * @param {number} count
 */
function seedLinkedConvs(count) {
	JD.state.applications.selectedId = "app-0";
	JD.state.applications.detailStatus = "done";
	JD.state.applications.editing = false;
	JD.state.applications.linkedConvsStatus = "done";
	JD.state.applications.linkedConvsError = "";
	JD.state.applications.linkedConvs =
		/** @type {Array<JDJobConversationItem>} */ (
			Array.from({ length: count }, (_, i) => ({
				id: `conv-${i}`,
				title: `Conv-${i}`,
				model_id: "m1",
				created_at: "2026-01-01 12:00:00",
			}))
		);
}

Deno.test("header chips: only the most recent JOB_LINK_DISPLAY_CAP chips render (the array tail is newest)", async () => {
	seedItems(25);
	const ids = Array.from({ length: 25 }, (_, i) => `app-${i}`);
	await window.updateConversationJobDisplay(ids);
	const chips = /** @type {Array<HTMLElement>} */ ([
		...document.querySelectorAll("#conversation-job .conversation-job-chip"),
	]);
	const expected = Math.min(ids.length, JOB_LINK_DISPLAY_CAP);
	if (chips.length !== expected) {
		throw new Error(
			`FAIL: the header must render min(input length, JOB_LINK_DISPLAY_CAP) = ${String(expected)} chips, got ${String(chips.length)}`,
		);
	}
	const firstId = ids[Math.max(0, ids.length - JOB_LINK_DISPLAY_CAP)];
	if (chips[0].title !== firstId) {
		throw new Error(
			`FAIL: the first rendered chip must be the oldest kept id (${firstId}), got ${JSON.stringify(chips[0].title)}`,
		);
	}
	if (chips[chips.length - 1].title !== ids[ids.length - 1]) {
		throw new Error(
			`FAIL: the last rendered chip must be the newest id (${ids[ids.length - 1]}), got ${JSON.stringify(chips[chips.length - 1].title)}`,
		);
	}

	const few = ids.slice(0, 5);
	await window.updateConversationJobDisplay(few);
	const fewChips = /** @type {Array<HTMLElement>} */ ([
		...document.querySelectorAll("#conversation-job .conversation-job-chip"),
	]);
	if (fewChips.length !== Math.min(few.length, JOB_LINK_DISPLAY_CAP)) {
		throw new Error(
			`FAIL: a below-cap input must render in full, expected ${String(Math.min(few.length, JOB_LINK_DISPLAY_CAP))} chips, got ${String(fewChips.length)}`,
		);
	}
});

Deno.test("reverse linked-conversations list: only the most recent JOB_LINK_DISPLAY_CAP rows render (the array head is newest)", () => {
	seedLinkedConvs(25);
	window.renderApplicationsView();
	const items = /** @type {Array<HTMLElement>} */ ([
		...document.querySelectorAll("#apps-linked-convs-list .apps-conv-item"),
	]);
	const expected = Math.min(25, JOB_LINK_DISPLAY_CAP);
	if (items.length !== expected) {
		throw new Error(
			`FAIL: the reverse list must render min(rows, JOB_LINK_DISPLAY_CAP) = ${String(expected)} items, got ${String(items.length)}`,
		);
	}
	if (items[0].title !== "Open conversation conv-0") {
		throw new Error(
			`FAIL: the first rendered row must be the newest conversation (conv-0), got ${JSON.stringify(items[0].title)}`,
		);
	}
	if (
		items[items.length - 1].title !== `Open conversation conv-${expected - 1}`
	) {
		throw new Error(
			`FAIL: the last rendered row must be conv-${expected - 1}, got ${JSON.stringify(items[items.length - 1].title)}`,
		);
	}

	seedLinkedConvs(5);
	window.renderApplicationsView();
	const few = /** @type {Array<HTMLElement>} */ ([
		...document.querySelectorAll("#apps-linked-convs-list .apps-conv-item"),
	]);
	if (few.length !== Math.min(5, JOB_LINK_DISPLAY_CAP)) {
		throw new Error(
			`FAIL: a below-cap list must render in full, got ${String(few.length)} items`,
		);
	}
});
