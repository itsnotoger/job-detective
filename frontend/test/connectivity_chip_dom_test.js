/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * connectivity_chip_dom_test.js — the top-bar connectivity chip: the chip as
 * the first line of defense (sole in-row elastic), whole-block wrap as the
 * fallback (the 0090 mobile fit).
 *
 * `setConnectivity` (app.js) takes `(status, detail)`, sets the status class
 * on `#connectivity-status`, and always writes a single flat text node —
 * `text.textContent = detail` — never split into spans, never parsed, so a
 * detail containing " (" cannot split.
 *
 * Layout (shell.css): `#top-bar` and `.top-bar-right` are `flex-wrap: wrap`
 * (a two-tier space budget). The chip is the first line of defense, the
 * sole in-row elastic (`flex: 0 1 auto; min-width: 0`): it grows to its
 * natural one-line width and absorbs tight-space pressure by wrapping its
 * flat text (the spaces in the string ARE the soft linebreaks) via
 * `overflow-wrap: break-word`, with no max-width cap. Only when the
 * non-elastic floor exceeds the row width do whole blocks drop to a second
 * row (the 0090 mobile fit, restored by 0155). The settings blocks
 * (`.top-bar-left`, `.selection-area`, `.tool-toggle`) and the dot are
 * `flex-shrink: 0` and refuse to shrink, which keeps the shrink staged.
 *
 * The states are driven via `window.setConnectivity` directly (the export
 * exists for exactly this) after the real app init runs against the stubbed
 * fetch — the assertions read the DOM the real code produced. Reverting the
 * flat path to a slice or span design makes the ok and err cases fail (a
 * " (" in the detail would split into spans), and removing the
 * wrap/shrink rules makes the layout-invariant assertions fail, so the
 * tests are not vacuous.
 *
 * Run: `deno task --cwd frontend test-one test/connectivity_chip_dom_test.js`;
 * also part of `deno task --cwd frontend validate`.
 */

// --- The self-contained classic-script-faithful harness -----------------------

const win = new HappyDomWindow();
// `window` === the global object (classic-script `window.X` assignments land
// on the global, as in the browser); `document` === this test's happy-dom
// document.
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

// The real stylesheet — the layout invariants (flex-wrap, flex-shrink,
// overflow-wrap) live here. Loaded as a cascade source so the computed-style assertions
// read what the app actually ships (pattern: apps_scroll_dom_test.js).
const css = await Deno.readTextFile(new URL("../shell.css", import.meta.url));
document.head.innerHTML = `<style>${css}</style>`;

// --- The stub's questions (the GET /calibration/questions source of truth) ----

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
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: a recurring timer that would hang the Deno runner.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

// --- Helpers -------------------------------------------------------------------

/**
 * Computed style via happy-dom. Cross-library interop boundary: `document`
 * is DOM-lib-typed, but the nodes are happy-dom's (pattern:
 * sidebar_menu_dom_test.js).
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
 * The chip + its text element (precondition-checked once per case).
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

// --- The tests -------------------------------------------------------------------

Deno.test("ok state: flat full string, wrap + staged-shrink layout invariants", () => {
	window.setConnectivity("ok", "Connected (anthropic_compatible)");
	const { chip, text } = chipEls();

	if (!chip.classList.contains("ok"))
		throw new Error(
			`FAIL: chip missing class "ok" (classes: ${chip.className})`,
		);

	// The flat path never splits the detail: no element children at all
	// (a slicing or suffix-span regression would split " (anthropic_
	// compatible)" into spans).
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

	// Layout invariants (shell.css): whole blocks wrap to a second row only
	// below the non-elastic floor (the 0090 mobile fit, restored by 0155);
	// in-row, the staged shrink is the chip ALONE.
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

	// The chip is the sole elastic: it shrinks (flex-shrink non-zero) and
	// floors at min-width 0.
	const chipCs = computedStyle(chip);
	if (chipCs.flexShrink === "0" || chipCs.flexShrink === "")
		throw new Error(
			`FAIL: shell.css: #connectivity-status must be elastic — flex-shrink non-zero (computed: ${JSON.stringify(chipCs.flexShrink)})`,
		);
	if (chipCs.minWidth !== "0" && chipCs.minWidth !== "0px")
		throw new Error(
			`FAIL: shell.css: #connectivity-status must floor at min-width: 0 (computed: ${JSON.stringify(chipCs.minWidth)})`,
		);

	// The dot never squashes as the chip yields.
	const dot = /** @type {HTMLElement | null} */ (chip.querySelector(".dot"));
	if (!dot) throw new Error("precondition: #connectivity-status .dot missing");
	const dotCs = computedStyle(dot);
	if (dotCs.flexShrink !== "0")
		throw new Error(
			`FAIL: shell.css: #connectivity-status .dot must compute flex-shrink: 0 (computed: ${JSON.stringify(dotCs.flexShrink)})`,
		);

	// The flat text wraps as the chip narrows — with no growth cap.
	const textCs = computedStyle(text);
	if (textCs.overflowWrap !== "break-word")
		throw new Error(
			`FAIL: shell.css: #connectivity-text must compute overflow-wrap: break-word (computed: ${JSON.stringify(textCs.overflowWrap)})`,
		);
	if (textCs.maxWidth !== "none" && textCs.maxWidth !== "")
		throw new Error(
			`FAIL: shell.css: #connectivity-text must carry no max-width cap (computed: ${JSON.stringify(textCs.maxWidth)})`,
		);

	// The settings blocks refuse to shrink — what makes the shrink staged,
	// not simultaneous.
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
	window.setConnectivity("err", "backend unreachable (HTTP 500: boom)");
	const { chip, text } = chipEls();

	if (!chip.classList.contains("err"))
		throw new Error(
			`FAIL: chip missing class "err" (classes: ${chip.className})`,
		);

	// The flat path must not parse the detail: no element children at all
	// (a string-slice regression would split " (HTTP 500: boom)" into
	// main/suffix spans — this case is the gate for the no-slice rule).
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
	window.setConnectivity("checking", "Checking…");
	const { chip, text } = chipEls();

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
