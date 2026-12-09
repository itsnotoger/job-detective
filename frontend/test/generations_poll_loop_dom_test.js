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

const SLOW_GENERATIONS_MS = 30;
/** @type {number} /generations fetches served by the stub */
let generationsFetchCount = 0;
/** @returns {number} */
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

window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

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

Deno.test("0138 loop: a tick that fires mid-poll skips (no overlapping polls); the guard releases", async () => {
	generationsFetchCount = 0;
	captured.length = 0;

	window.pollGenerations();
	if (intervals.length !== 1) {
		throw new Error(
			`a repeat pollGenerations call must not arm a second interval — got ${intervals.length}`,
		);
	}
	const tick = intervals[0].fn;

	const first = tick();
	const second = tick();
	await Promise.all([first, second]);
	if (servedGenerations() !== 1) {
		throw new Error(
			`a tick that fires mid-poll must skip — expected 1 /generations fetch, got ${servedGenerations()}`,
		);
	}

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
