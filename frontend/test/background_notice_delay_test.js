/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * background_notice_delay_test.js — minimum-duration "Loading…" reveal in
 * `loadBackground` (full classic-script closure harness).
 *
 * The defect: every click of the Background button called `loadBackground()`,
 * which showed the `#background-notice` "Loading…" bar IMMEDIATELY — the bar
 * occupies a row of layout space, so on each navigation the content shifted
 * down (bar in) and back up (bar out) once the fast local fetch resolved. A
 * per-navigation flicker.
 *
 * The fix: defer the "Loading…" reveal behind a ~200ms timer. A fast load
 * settles before the timer fires — the bar never shows. A slow load shows
 * "Loading…" and then the final state. A failed load shows the "Load failed"
 * error regardless of speed.
 *
 * Non-vacuity: pre-fix, `setBackgroundStatus("notice", "Loading…")` ran
 * synchronously inside `loadBackground()` before its first `await`, so the
 * bar was VISIBLE in the same synchronous frame as the navigation. Test 1
 * checks exactly that frame: the bar must be hidden right after the
 * navigation returns. Pre-fix it is visible → the test fails. (A settle-time
 * check alone would pass pre-fix too, since the fast resolve hides the bar —
 * the synchronous frame is where the flicker lives.)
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

// --- The stub's /user-background (the GET source of truth) --------------------

/** "ok" resolves with the saved background; "error500" fails the load. */
let backgroundMode = "ok";
/** >0 delays the /user-background response (the slow-load case). */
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
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: a recurring timer that would hang the Deno runner.
window.discoverActiveGenerations = async () => {};
// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
/** @type {Record<string, unknown>} */ (globalThis)["confirm"] = () => true;

await new Promise((r) => setTimeout(r, 10));

// --- Helpers -------------------------------------------------------------------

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

// --- The tests -------------------------------------------------------------------

Deno.test("fast background load never flashes the notice bar", async () => {
	backgroundMode = "ok";
	backgroundDelayMs = 0;

	// Navigate the way the user does: the Background button.
	window.switchView("background");

	// The flicker lives in THIS frame: pre-fix, "Loading…" was written
	// synchronously before loadBackground's first await, so the bar was
	// visible right here (layout shift down), then hidden on resolve (shift
	// back up). Post-fix the reveal is deferred behind the timer — hidden now.
	const { notice, error } = statusBoxes();
	assertVisibility(notice, true, "notice bar flashed on a fast load");
	assertVisibility(error, true, "error bar visible before the load settled");

	// Settle: the fetch resolves (immediately) and the final state lands.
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

	// Past the ~200ms minimum duration: a timer that failed to be cancelled
	// would reveal "Loading…" NOW, clobbering the settled state.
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

	// Past the minimum duration: a timer not cancelled on the failure path
	// would reveal "Loading…" and (via setBackgroundStatus) clear the error.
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
	backgroundDelayMs = 300; // settles after the ~200ms reveal

	window.switchView("background");

	// Before the reveal: still hidden (same guarantee as the fast case).
	const { notice, error } = statusBoxes();
	assertVisibility(notice, true, "'Loading…' revealed before its delay");

	// Mid-load, past the minimum duration: the bar is up with "Loading…".
	await sleep(250);
	assertVisibility(notice, false, "'Loading…' did not show for a slow load");
	if (notice.innerText !== "Loading…")
		throw new Error(
			`FAIL: slow-load bar shows the wrong text (got "${notice.innerText}")`,
		);

	// The load settles: the bar is replaced by the final (empty) state and
	// the fresh content landed.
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
