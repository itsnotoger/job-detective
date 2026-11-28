/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * Plan 0138 — generations poll loop re-root (setInterval + in-flight guard):
 *
 * The old loop was a self-perpetuating re-arming setTimeout: each cycle's
 * async continuation held the previous cycle's async context, so the V8
 * async-stack chain grew by one unit per cycle back to page load.
 * Consequences: every net::ERR entry's stack trace carried N frames at
 * cycle N (O(N²) DevTools work — DevTools froze), and the entries were
 * never byte-identical, so Chrome's "Group similar messages" never stacked
 * them.
 *
 * The re-arming structure itself is NOT observable in this harness (V8
 * async-context internals), so these tests pin the post-fix invariants:
 *
 * 1. IDEMPOTENT START: calling pollGenerations repeatedly keeps exactly
 *    one interval — the timer-handle guard makes a second call a no-op.
 * 2. SERIALIZATION: a tick that fires while a poll is still in flight does
 *    NOT start a second overlapping poll (the in-flight guard skips it),
 *    and the guard releases once the poll completes (the next tick polls
 *    again).
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs — matching the other
 * DOM tests. Timers: setInterval is spied (it records the wired callback
 * and never fires one), so the tests drive the production tick by hand
 * instead of waiting on real 2s timers (a recurring real interval would
 * hang the runner).
 *
 * Run: `deno task test-one test/generations_poll_loop_dom_test.js`
 */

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

/**
 * fetch stub: /generations is DELAYED (SLOW_GENERATIONS_MS) and counted, so
 * a tick fired mid-poll is observable; every other route resolves
 * immediately with valid JSON (the boot fetches).
 */
const SLOW_GENERATIONS_MS = 30;
/** @type {number} /generations fetches served by the stub */
let generationsFetchCount = 0;
/**
 * @returns {number} the fetch count — read through a call so the assertions
 * compare against `number`, not a control-flow-narrowed literal
 */
const servedGenerations = () => generationsFetchCount;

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
	if (path === "/generations") {
		generationsFetchCount++;
		return new Promise((resolve) => {
			setTimeout(() => {
				resolve(
					new Response(JSON.stringify({ generations: [] }), {
						status: 200,
						headers: { "Content-Type": "application/json" },
					}),
				);
			}, SLOW_GENERATIONS_MS);
		});
	}
	const body =
		path === "/"
			? { status: "ok", provider: "test" }
			: path === "/models"
				? { models: [{ id: "m1", name: "Test Model" }] }
				: path === "/tools"
					? { bags: [] }
					: path === "/conversations"
						? []
						: path === "/applications"
							? []
							: {};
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
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

// No-op the boot's poll start (it would arm a recurring timer that hangs the
// runner); the tests start the loop themselves through the spy below.
window.discoverActiveGenerations = async () => {};

// Let init() (the app.js IIFE, started by the eval above) finish: the whole
// microtask chain of its awaited fetches drains before this macrotask.
await new Promise((r) => setTimeout(r, 10));

// --- console capture (the happy path must stay silent) ------------------------
/**
 * @typedef {{ level: string, args: unknown[] }} CapturedLine
 */
/** @type {CapturedLine[]} */
const captured = [];
console.log = (...args) => {
	captured.push({ level: "log", args });
};
console.warn = (...args) => {
	captured.push({ level: "warn", args });
};
console.error = (...args) => {
	captured.push({ level: "error", args });
};
console.info = (...args) => {
	captured.push({ level: "info", args });
};
console.debug = (...args) => {
	captured.push({ level: "debug", args });
};

/** @returns {string} a compact dump of every captured line */
const dump = () =>
	JSON.stringify(captured.map((l) => ({ level: l.level, args: l.args })));

// --- setInterval spy (records the wired tick, never fires one) ----------------
/**
 * @typedef {{ fn: () => Promise<void>, ms: number }} RecordedInterval
 */
/** @type {RecordedInterval[]} */
const intervals = [];
/**
 * @param {unknown} fn
 * @param {number} [ms]
 * @returns {number}
 */
const spySetInterval = (fn, ms) => {
	intervals.push({
		fn: /** @type {() => Promise<void>} */ (fn),
		ms: ms ?? 0,
	});
	return intervals.length;
};
globalThis.setInterval = /** @type {typeof globalThis.setInterval} */ (
	spySetInterval
);

// --- Test 1: idempotent start ---------------------------------------------------

Deno.test("0138 loop: pollGenerations is idempotent — repeated calls keep exactly one interval", () => {
	intervals.length = 0;
	generationsFetchCount = 0;
	captured.length = 0;

	window.pollGenerations();
	window.pollGenerations();
	window.pollGenerations();

	if (intervals.length !== 1) {
		throw new Error(
			`the timer-handle guard must make a second pollGenerations call a no-op — expected exactly 1 interval, got ${intervals.length}`,
		);
	}
	const { fn, ms } = intervals[0];
	if (typeof fn !== "function") {
		throw new Error("the interval callback must be a function");
	}
	if (ms !== 2000) {
		throw new Error(`the interval must keep the 2s poll cadence — got ${ms}`);
	}
	if (captured.length !== 0) {
		throw new Error(
			`starting the loop must be console-silent — got ${captured.length} line(s): ${dump()}`,
		);
	}
});

// --- Test 2: serialization (the in-flight guard) ---------------------------------

Deno.test("0138 loop: a tick that fires mid-poll skips (no overlapping polls); the guard releases", async () => {
	generationsFetchCount = 0;
	captured.length = 0;

	// The loop was armed by the previous test (the production timer-handle
	// persists across tests in this file — it is a closure let, unreachable
	// from here). A repeat call must stay a no-op: there is still exactly
	// one interval.
	window.pollGenerations();
	if (intervals.length !== 1) {
		throw new Error(
			`a repeat pollGenerations call must not arm a second interval — got ${intervals.length}`,
		);
	}
	// Drive the wired tick by hand (the spy recorded it instead of arming a
	// real timer).
	const tick = intervals[0].fn;

	// Tick 1: starts a poll; the /generations stub is slow, so it is still
	// in flight when tick 2 fires.
	const first = tick();
	// Tick 2: fires mid-poll — the in-flight guard must skip it.
	const second = tick();
	await Promise.all([first, second]);
	if (servedGenerations() !== 1) {
		throw new Error(
			`a tick that fires mid-poll must skip — expected 1 /generations fetch, got ${servedGenerations()}`,
		);
	}

	// The guard released: the next tick polls again.
	const third = tick();
	await third;
	if (servedGenerations() !== 2) {
		throw new Error(
			`the in-flight guard must release once the poll completes — expected 2 fetches, got ${servedGenerations()}`,
		);
	}
	if (captured.length !== 0) {
		throw new Error(
			`successful poll ticks must be console-silent — got ${captured.length} line(s): ${dump()}`,
		);
	}
});
