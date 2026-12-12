/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

/** @returns {Array<CalibrationQuestion>} */
function makeQuestions() {
	/**
	 * @param {string} id
	 * @param {string} question
	 * @param {string} answer
	 * @param {boolean} included
	 * @returns {CalibrationQuestion}
	 */
	const mk = (id, question, answer, included) => ({
		id,
		question,
		answer,
		created_at: "2026-11-01T00:00:00Z",
		background_included: included,
		created_by: null,
		origin_conversation_id: null,
		origin_message_id: null,
	});
	return [
		mk("q1", "How much travel can you accept?", "Up to 20%.", true),
		mk("q2", "What's your target compensation?", "120k base.", true),
		mk("q3", "Remote or hybrid?", "Hybrid, two days in office.", false),
		mk("q4", "Team size preference?", "Five to ten engineers.", true),
		mk("q5", "Management or IC?", "IC, with a mentorship side.", true),
	];
}

/** @type {Array<CalibrationQuestion>} */
let questions = makeQuestions();

/**
 * @param {string | Request | URL} input
 * @param {RequestInit | undefined} init
 * @returns {Promise<Response>}
 */
globalThis.fetch = (input, init) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	const method =
		init && typeof init.method === "string" && init.method !== ""
			? init.method.toUpperCase()
			: "GET";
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
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
	} else if (path === "/user-background") {
		body = {
			content: "test background",
			derived_from_model: null,
			derived_at: null,
			draft: null,
		};
	} else if (path === "/calibration/questions" && method === "GET") {
		body = questions;
	} else if (path.startsWith("/calibration/questions/") && method === "PATCH") {
		const id = decodeURIComponent(path.slice("/calibration/questions/".length));
		const rawBody = init && init.body != null ? String(init.body) : "{}";
		const sent = /** @type {{ answer: string }} */ (JSON.parse(rawBody));
		const target = questions.find((x) => x.id === id);
		if (target) target.answer = sent.answer;
		body = { status: "ok" };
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
const resolvedSrcs = localSrcs.map((src) => new URL(src, indexUrl));
if (!resolvedSrcs.some((u) => u.pathname.endsWith("/app.js")))
	throw new Error("harness: app.js (the entry point) missing from index.html");
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

window.discoverActiveGenerations = async () => {};
// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
/** @type {Record<string, unknown>} */ (globalThis)["confirm"] = () => true;

await new Promise((r) => setTimeout(r, 10));

/**
 * @param {string} questionText
 * @returns {Element}
 */
function findItemByQuestion(questionText) {
	const items = document.querySelectorAll(
		"#questions-list .calibration-qa-item",
	);
	for (const item of items) {
		const qEl = /** @type {HTMLElement | null} */ (
			item.querySelector(".calibration-qa-question")
		);
		if (qEl && qEl.innerText === questionText) return item;
	}
	throw new Error(`precondition: no list item for "${questionText}"`);
}

/**
 * @param {Element} scope
 * @param {string} label
 * @returns {HTMLButtonElement}
 */
function buttonIn(scope, label) {
	const els = scope.querySelectorAll("button");
	for (const el of els) {
		const btn = /** @type {HTMLButtonElement} */ (el);
		if (btn.innerText.trim() === label) return btn;
	}
	throw new Error(`precondition: no "${label}" button in scope`);
}

/**
 * happy-dom has no layout engine, so the browser's clamp on an emptied list
 * is emulated here: the observer zeroes #background-view's scrollTop whenever
 * #questions-list empties - the atomic swap must keep the count at zero.
 * @returns {{ emptied: () => number, disconnect: () => void }}
 */
function installEmptyPhaseWatcher() {
	const scrollEl = /** @type {HTMLElement | null} */ (
		document.getElementById("background-view")
	);
	const listEl = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-list")
	);
	if (!scrollEl || !listEl)
		throw new Error("precondition: #background-view / #questions-list missing");
	let emptied = 0;
	const mo = new win.MutationObserver(() => {
		if (listEl.childElementCount === 0) {
			emptied++;
			scrollEl.scrollTop = 0;
		}
	});
	mo.observe(/** @type {any} */ (listEl), { childList: true, subtree: true });
	return {
		emptied: () => emptied,
		disconnect: () => mo.disconnect(),
	};
}

Deno.test("edit-save refetch swaps the list atomically (no empty phase, scroll preserved, fresh data)", async () => {
	questions = makeQuestions();

	window.switchView("background");
	window.openCalibrationQuestions();
	await new Promise((r) => setTimeout(r, 20));

	const scrollEl = /** @type {HTMLElement | null} */ (
		document.getElementById("background-view")
	);
	const listEl = /** @type {HTMLElement | null} */ (
		document.getElementById("questions-list")
	);
	if (!scrollEl || !listEl)
		throw new Error("precondition: scroll container / list missing");

	const items = listEl.querySelectorAll(".calibration-qa-item");
	if (items.length !== 5)
		throw new Error(`precondition: expected 5 items, got ${items.length}`);

	scrollEl.scrollTop = 120;
	if (scrollEl.scrollTop !== 120)
		throw new Error("precondition: could not set scrollTop");

	const targetText = "What's your target compensation?";
	buttonIn(findItemByQuestion(targetText), "Edit answer").click();
	const editArea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("questions-edit-answer")
	);
	if (!editArea)
		throw new Error("precondition: edit textarea missing after entering edit");
	editArea.value = "140k base.";

	const watcher = installEmptyPhaseWatcher();

	buttonIn(findItemByQuestion(targetText), "Save answer").click();
	await new Promise((r) => setTimeout(r, 20));
	watcher.disconnect();

	if (watcher.emptied() !== 0)
		throw new Error(
			`FAIL: the list was emptied ${watcher.emptied()}x during the refetch (clear-then-rebuild regression)`,
		);

	if (scrollEl.scrollTop !== 120)
		throw new Error(
			`FAIL: scroll not preserved across the refetch (scrollTop=${scrollEl.scrollTop}, expected 120)`,
		);

	const after = findItemByQuestion(targetText);
	const answerEl = /** @type {HTMLElement | null} */ (
		after.querySelector(".calibration-qa-answer")
	);
	if (answerEl?.innerText !== "140k base.")
		throw new Error(
			`FAIL: edited answer not reflected after the refetch (got ${answerEl ? answerEl.innerText : "<missing>"})`,
		);
});
