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

let backgroundMode = "ok";
let backgroundDelayMs = 0;

/**
 * @param {string | Request | URL} input
 * @returns {Promise<Response>}
 */
globalThis.fetch = (input) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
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
		/** @type {Response} */
		const userBgResponse =
			backgroundMode === "error500"
				? new Response(JSON.stringify({ error: "boom" }), {
						status: 500,
						headers: { "Content-Type": "application/json" },
					})
				: new Response(
						JSON.stringify({
							content: "test background",
							derived_from_model: null,
							derived_at: null,
							draft: null,
						}),
						{ status: 200, headers: { "Content-Type": "application/json" } },
					);
		return backgroundDelayMs > 0
			? new Promise((r) => setTimeout(r, backgroundDelayMs)).then(
					() => userBgResponse,
				)
			: Promise.resolve(userBgResponse);
	} else if (path === "/calibration/questions") {
		body = [];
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

/** @returns {{ notice: HTMLElement, error: HTMLElement }} */
function statusBoxes() {
	const notice = /** @type {HTMLElement | null} */ (
		document.getElementById("background-notice")
	);
	const error = /** @type {HTMLElement | null} */ (
		document.getElementById("background-error")
	);
	if (!notice || !error)
		throw new Error(
			"precondition: #background-notice / #background-error missing",
		);
	return { notice, error };
}

/**
 * @param {HTMLElement} el
 * @param {boolean} shouldBeHidden
 * @param {string} what
 */
function assertVisibility(el, shouldBeHidden, what) {
	if (el.hidden !== shouldBeHidden)
		throw new Error(
			`FAIL: ${what} (hidden=${el.hidden}, text="${el.innerText}")`,
		);
}

/**
 * @param {number} ms
 * @returns {Promise<void>}
 */
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

Deno.test("fast background load never flashes the notice bar", async () => {
	backgroundMode = "ok";
	backgroundDelayMs = 0;

	window.switchView("background");

	const { notice, error } = statusBoxes();
	assertVisibility(notice, true, "notice bar flashed on a fast load");
	assertVisibility(error, true, "error bar visible before the load settled");

	await sleep(20);
	assertVisibility(
		notice,
		true,
		"notice still visible after a fast load settled",
	);
	assertVisibility(error, true, "error visible after a successful load");
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	if (textarea?.value !== "test background")
		throw new Error(
			`precondition: the load did not settle (textarea="${textarea ? textarea.value : "<missing>"}")`,
		);

	await sleep(250);
	assertVisibility(
		notice,
		true,
		"a late 'Loading…' timer fired after the fast load settled",
	);
	assertVisibility(error, true, "error visible after the late-timer check");
});

Deno.test("failed load surfaces the error regardless of speed", async () => {
	backgroundMode = "error500";
	backgroundDelayMs = 0;

	window.switchView("background");
	await sleep(20);

	const { notice, error } = statusBoxes();
	assertVisibility(error, false, "the 'Load failed' error did not surface");
	if (!error.innerText.includes("Load failed"))
		throw new Error(
			`FAIL: error text does not say "Load failed" (got "${error.innerText}")`,
		);
	assertVisibility(notice, true, "notice and error visible at once");

	await sleep(250);
	assertVisibility(
		error,
		false,
		"a late 'Loading…' timer cleared the failure error",
	);
	assertVisibility(
		notice,
		true,
		"a late 'Loading…' timer fired after the failure",
	);
});

Deno.test("slow load shows 'Loading…' then the final state", async () => {
	backgroundMode = "ok";
	backgroundDelayMs = 300;

	window.switchView("background");

	const { notice, error } = statusBoxes();
	assertVisibility(notice, true, "'Loading…' revealed before its delay");

	await sleep(250);
	assertVisibility(notice, false, "'Loading…' did not show for a slow load");
	if (notice.innerText !== "Loading…")
		throw new Error(
			`FAIL: slow-load bar shows the wrong text (got "${notice.innerText}")`,
		);

	await sleep(120);
	assertVisibility(
		notice,
		true,
		"'Loading…' still visible after the slow load settled",
	);
	assertVisibility(error, true, "error visible after a successful slow load");
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	if (textarea?.value !== "test background")
		throw new Error(
			`precondition: the slow load did not settle (textarea="${textarea ? textarea.value : "<missing>"}")`,
		);
});
