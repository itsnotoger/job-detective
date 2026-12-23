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

const css = await Deno.readTextFile(new URL("../shell.css", import.meta.url));
document.head.innerHTML = `<style>${css}</style>`;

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
const questions = makeQuestions();

let generationsPollFails = false;

let healthProvider = "test";
let healthFails = false;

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
		if (healthFails) {
			return Promise.reject(new TypeError("fetch failed"));
		}
		body = { status: "ok", provider: healthProvider };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = [];
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		if (generationsPollFails) {
			return Promise.reject(new TypeError("fetch failed"));
		}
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

await new Promise((r) => setTimeout(r, 10));

/**
 * @param {Element} el
 * @returns {CSSStyleDeclaration}
 */
function computedStyle(el) {
	return /** @type {CSSStyleDeclaration} */ (
		/** @type {unknown} */ (
			win.getComputedStyle(
				/** @type {Parameters<typeof win.getComputedStyle>[0]} */ (
					/** @type {unknown} */ (el)
				),
			)
		)
	);
}

/**
 * @param {HTMLElement} el
 * @param {string} expected
 */
function assertChipText(el, expected) {
	if (el.textContent !== expected) {
		throw new Error(
			`FAIL: chip text is ${JSON.stringify(el.textContent)}, expected ${JSON.stringify(expected)}`,
		);
	}
}

/**
 * @param {HTMLElement} el
 * @param {string} expected
 */
function assertChipTitle(el, expected) {
	if (el.title !== expected) {
		throw new Error(
			`FAIL: chip title is ${JSON.stringify(el.title)}, expected ${JSON.stringify(expected)}`,
		);
	}
}

/**
 * @returns {{ chip: HTMLElement, text: HTMLElement }}
 */
function chipEls() {
	const chip = /** @type {HTMLElement | null} */ (
		document.getElementById("connectivity-status")
	);
	const text = /** @type {HTMLElement | null} */ (
		document.getElementById("connectivity-text")
	);
	if (!chip || !text)
		throw new Error(
			"precondition: #connectivity-status / #connectivity-text missing",
		);
	return { chip, text };
}

Deno.test("ok state: flat full string, wrap + staged-shrink layout invariants", () => {
	window.setConnectivity(
		"ok",
		"Connected (anthropic_compatible)",
		'{"status":"ok","provider":"anthropic_compatible"}',
	);
	const { chip, text } = chipEls();
	assertChipTitle(chip, '{"status":"ok","provider":"anthropic_compatible"}');

	if (!chip.classList.contains("ok"))
		throw new Error(
			`FAIL: chip missing class "ok" (classes: ${chip.className})`,
		);

	if (text.children.length !== 0)
		throw new Error(
			`FAIL: expected a single flat text node (no element children), got ${text.children.length} (slicing/span regression?)`,
		);
	if (
		text.querySelector(".connectivity-main") !== null ||
		text.querySelector(".connectivity-detail") !== null
	)
		throw new Error("FAIL: flat state must not carry main/suffix spans");
	if (text.textContent !== "Connected (anthropic_compatible)")
		throw new Error(
			`FAIL: flat text (got ${JSON.stringify(text.textContent)}, expected "Connected (anthropic_compatible)")`,
		);

	const topBar = /** @type {HTMLElement | null} */ (
		document.getElementById("top-bar")
	);
	const topRight = /** @type {HTMLElement | null} */ (
		document.querySelector(".top-bar-right")
	);
	if (!topBar || !topRight)
		throw new Error("precondition: #top-bar / .top-bar-right missing");
	const topBarCs = computedStyle(topBar);
	if (topBarCs.flexWrap !== "wrap")
		throw new Error(
			`FAIL: shell.css: #top-bar must compute flex-wrap: wrap (computed: ${JSON.stringify(topBarCs.flexWrap)})`,
		);
	const topRightCs = computedStyle(topRight);
	if (topRightCs.flexWrap !== "wrap")
		throw new Error(
			`FAIL: shell.css: .top-bar-right must compute flex-wrap: wrap (computed: ${JSON.stringify(topRightCs.flexWrap)})`,
		);

	const chipCs = computedStyle(chip);
	if (chipCs.flexShrink === "0" || chipCs.flexShrink === "")
		throw new Error(
			`FAIL: shell.css: #connectivity-status must be elastic — flex-shrink non-zero (computed: ${JSON.stringify(chipCs.flexShrink)})`,
		);
	if (chipCs.minWidth !== "0" && chipCs.minWidth !== "0px")
		throw new Error(
			`FAIL: shell.css: #connectivity-status must floor at min-width: 0 (computed: ${JSON.stringify(chipCs.minWidth)})`,
		);

	const dot = /** @type {HTMLElement | null} */ (chip.querySelector(".dot"));
	if (!dot) throw new Error("precondition: #connectivity-status .dot missing");
	const dotCs = computedStyle(dot);
	if (dotCs.flexShrink !== "0")
		throw new Error(
			`FAIL: shell.css: #connectivity-status .dot must compute flex-shrink: 0 (computed: ${JSON.stringify(dotCs.flexShrink)})`,
		);

	const textCs = computedStyle(text);
	if (textCs.overflowWrap !== "break-word")
		throw new Error(
			`FAIL: shell.css: #connectivity-text must compute overflow-wrap: break-word (computed: ${JSON.stringify(textCs.overflowWrap)})`,
		);
	if (textCs.maxWidth !== "none" && textCs.maxWidth !== "")
		throw new Error(
			`FAIL: shell.css: #connectivity-text must carry no max-width cap (computed: ${JSON.stringify(textCs.maxWidth)})`,
		);

	const sel = /** @type {HTMLElement | null} */ (
		document.querySelector(".selection-area")
	);
	const tool = /** @type {HTMLElement | null} */ (
		document.querySelector(".tool-toggle")
	);
	if (!sel || !tool)
		throw new Error("precondition: .selection-area / .tool-toggle missing");
	const selCs = computedStyle(sel);
	if (selCs.flexShrink !== "0")
		throw new Error(
			`FAIL: shell.css: .selection-area must compute flex-shrink: 0 (computed: ${JSON.stringify(selCs.flexShrink)})`,
		);
	const toolCs = computedStyle(tool);
	if (toolCs.flexShrink !== "0")
		throw new Error(
			`FAIL: shell.css: .tool-toggle must compute flex-shrink: 0 (computed: ${JSON.stringify(toolCs.flexShrink)})`,
		);
});

Deno.test("err state: the detail stays a single flat text node (no slice)", () => {
	window.setConnectivity(
		"err",
		"backend unreachable (HTTP 500: boom)",
		"backend unreachable (HTTP 500: boom)",
	);
	const { chip, text } = chipEls();
	assertChipTitle(chip, "backend unreachable (HTTP 500: boom)");

	if (!chip.classList.contains("err"))
		throw new Error(
			`FAIL: chip missing class "err" (classes: ${chip.className})`,
		);

	if (text.children.length !== 0)
		throw new Error(
			`FAIL: expected a single flat text node (no element children), got ${text.children.length} (string-slicing regression?)`,
		);
	if (
		text.querySelector(".connectivity-main") !== null ||
		text.querySelector(".connectivity-detail") !== null
	)
		throw new Error("FAIL: flat state must not carry main/suffix spans");
	if (text.textContent !== "backend unreachable (HTTP 500: boom)")
		throw new Error(
			`FAIL: flat text (got ${JSON.stringify(text.textContent)}, expected "backend unreachable (HTTP 500: boom)")`,
		);
});

Deno.test("checking state: no suffix, the text stays a single flat line", () => {
	window.setConnectivity("checking", "Checking…", "");
	const { chip, text } = chipEls();
	assertChipTitle(chip, "");

	if (!chip.classList.contains("checking"))
		throw new Error(
			`FAIL: chip missing class "checking" (classes: ${chip.className})`,
		);
	if (
		text.querySelector(".connectivity-main") !== null ||
		text.querySelector(".connectivity-detail") !== null
	)
		throw new Error("FAIL: flat state must not carry main/suffix spans");
	if (text.textContent !== "Checking…")
		throw new Error(
			`FAIL: flat text (got ${JSON.stringify(text.textContent)}, expected "Checking…")`,
		);
});

Deno.test("session-lifetime transition: poll failure flips the chip to err with raw detail; recovery re-polls health and labels the recovered chip with the CURRENT provider", async () => {
	healthProvider = "test";
	healthFails = false;
	window.setConnectivity(
		"ok",
		"Connected (test)",
		'{"status":"ok","provider":"test"}',
	);
	const { chip, text } = chipEls();
	assertChipTitle(chip, '{"status":"ok","provider":"test"}');

	await window.pollOnce();
	assertChipText(text, "Connected (test)");

	generationsPollFails = true;
	await window.pollOnce();
	if (!chip.classList.contains("err"))
		throw new Error(
			`FAIL: a failed poll must flip the chip to err (classes: ${chip.className})`,
		);
	assertChipText(text, "backend unreachable (fetch failed)");
	assertChipTitle(chip, "backend unreachable (fetch failed)");

	healthProvider = "restarted";
	generationsPollFails = false;
	await window.pollOnce();
	await new Promise((r) => setTimeout(r, 0));
	if (!chip.classList.contains("ok"))
		throw new Error(
			`FAIL: a recovered poll must flip the chip back to ok (classes: ${chip.className})`,
		);
	assertChipText(text, "Connected (restarted)");
	assertChipTitle(chip, '{"status":"ok","provider":"restarted"}');
});

Deno.test("recovery degradation: if the recovery health fetch fails, the chip degrades honestly (no silent stale provider)", async () => {
	healthProvider = "test";
	healthFails = false;
	window.setConnectivity(
		"ok",
		"Connected (test)",
		'{"status":"ok","provider":"test"}',
	);
	const { chip, text } = chipEls();

	generationsPollFails = true;
	await window.pollOnce();
	if (!chip.classList.contains("err"))
		throw new Error(
			`FAIL: a failed poll must flip the chip to err (classes: ${chip.className})`,
		);

	generationsPollFails = false;
	healthFails = true;
	await window.pollOnce();
	await new Promise((r) => setTimeout(r, 0));
	if (!chip.classList.contains("ok"))
		throw new Error(
			`FAIL: a recovered poll must keep the chip ok (classes: ${chip.className})`,
		);
	assertChipText(text, "Connected (provider unknown: fetch failed)");
	assertChipTitle(chip, "fetch failed");

	healthFails = false;
	healthProvider = "test";
});
