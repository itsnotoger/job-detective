/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
// Plan 0159: the full-page connection gate. Two confirmed-failure states:
// - State A ("setup-missing"): .jd-config.js absent, so the backend port is
//   unknown. The gate is static (points at the setup scripts, Reload button);
//   there must be ZERO network calls and ZERO timers.
// - State B ("backend-down"): config exists but the one-time health ping
//   failed. The gate shows the raw fetch error, polls GET / every 2s, and
//   lifts itself (instant swap) when the ping succeeds, at which point init
//   resumes. The healthy path must never mount a gate or register a timer.
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	Window as HappyDomWindow,
} from "happy-dom";

globalThis.HTMLButtonElement = /** @type {typeof HTMLButtonElement} */ (
	/** @type {unknown} */ (HappyDomHTMLButtonElement)
);
globalThis.matchMedia = () =>
	/** @type {MediaQueryList} */ (/** @type {unknown} */ ({ matches: true }));

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
const bodyHtml = bodyMatch[1];
const localSrcs = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)]
	.map((m) => m[1])
	.filter((src) => !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(src));
if (localSrcs.length === 0)
	throw new Error("harness: derived no local <script src> from index.html");
const indexUrl = new URL("../index.html", import.meta.url);
const resolvedSrcs = localSrcs.map((src) => new URL(src, indexUrl));
if (!resolvedSrcs.some((u) => u.pathname.endsWith("/app.js")))
	throw new Error("harness: app.js (the entry point) missing from index.html");
if (!resolvedSrcs.some((u) => u.pathname.endsWith("/.jd-config.js")))
	throw new Error("harness: .jd-config.js missing from index.html");
if (!resolvedSrcs.some((u) => u.pathname.endsWith("/gate.js")))
	throw new Error("harness: gate.js missing from index.html");

// State B's premise is "a config exists". frontend/.jd-config.js is
// gitignored (setup/provisioner-generated), so a fresh checkout has no file
// to read, and the assertions below pin port 3004 - the test must own its
// premise. Synthesize the same shape the provisioner writes instead of
// reading the generated file from disk.
const CONFIG_SCRIPT_TEXT =
	"window.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };";

/**
 * @typedef {{ fn: () => Promise<void> | void, ms: number }} RecordedInterval
 */
/** @type {RecordedInterval[]} */
let intervalRecords = [];
/** @type {number[]} */
let clearedHandles = [];
/**
 * @param {unknown} fn
 * @param {number} [ms]
 * @returns {number}
 */
const spySetInterval = (fn, ms) => {
	intervalRecords.push({
		fn: /** @type {() => Promise<void> | void} */ (fn),
		ms: ms ?? 0,
	});
	return intervalRecords.length;
};
globalThis.setInterval = /** @type {typeof globalThis.setInterval} */ (
	spySetInterval
);
/**
 * @param {unknown} handle
 */
const spyClearInterval = (handle) => {
	clearedHandles.push(typeof handle === "number" ? handle : 0);
};
globalThis.clearInterval = /** @type {typeof globalThis.clearInterval} */ (
	spyClearInterval
);

/** @type {Set<string>} */
let fetchedPaths = new Set();
let fetchCount = 0;
let healthFails = true;

/**
 * Boot the full app (init included) against a scripted backend.
 * @param {{ loadConfig: boolean, healthFails: boolean }} opts
 */
async function loadApp(opts) {
	intervalRecords = [];
	clearedHandles = [];
	fetchedPaths = new Set();
	fetchCount = 0;
	healthFails = opts.healthFails;
	const win = new HappyDomWindow();
	globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
	if (!opts.loadConfig) {
		// A previous boot may have left a config on the global; State A is
		// defined by the config's ABSENCE, so clear it first.
		window.__JD_CONFIG__ = undefined;
	}
	globalThis.document = /** @type {Document} */ (
		/** @type {unknown} */ (win.document)
	);
	document.body.innerHTML = bodyHtml;
	globalThis.fetch = (input, init) => {
		void init;
		const url =
			typeof input === "string"
				? input
				: input instanceof URL
					? input.href
					: input.url;
		const path = new URL(url).pathname;
		fetchCount++;
		fetchedPaths.add(path);
		if (path === "/") {
			if (healthFails) {
				return Promise.reject(new TypeError("fetch failed"));
			}
			return Promise.resolve(
				jsonResponse({
					status: "ok",
					provider: "test",
				}),
			);
		}
		if (path === "/models") {
			return Promise.resolve(
				jsonResponse({ models: [{ id: "m1", name: "Test Model" }] }),
			);
		}
		if (path === "/tools") {
			return Promise.resolve(jsonResponse({ bags: [] }));
		}
		if (path === "/conversations") {
			return Promise.resolve(jsonResponse([]));
		}
		if (path === "/applications") {
			return Promise.resolve(jsonResponse([]));
		}
		if (path === "/generations") {
			return Promise.resolve(jsonResponse({ generations: [] }));
		}
		if (path === "/user-background") {
			return Promise.resolve(
				jsonResponse({
					content: "",
					derived_from_model: null,
					derived_at: null,
					draft: null,
				}),
			);
		}
		return Promise.resolve(jsonResponse({}));
	};
	const srcs = opts.loadConfig
		? resolvedSrcs
		: resolvedSrcs.filter((u) => !u.pathname.endsWith("/.jd-config.js"));
	/** @type {string[]} */
	const loadedTexts = [];
	for (const resolved of srcs) {
		if (resolved.pathname.endsWith("/.jd-config.js")) {
			loadedTexts.push(CONFIG_SCRIPT_TEXT);
			continue;
		}
		loadedTexts.push(await Deno.readTextFile(resolved));
	}
	// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
	globalThis.eval(loadedTexts.join(";\n"));
	window.discoverActiveGenerations = async () => {};
	await new Promise((r) => setTimeout(r, 10));
}

/**
 * @param {unknown} body
 * @returns {Response}
 */
function jsonResponse(body) {
	return new Response(JSON.stringify(body), {
		status: 200,
		headers: { "Content-Type": "application/json" },
	});
}

/**
 * @param {string} selector
 * @param {string} expected
 */
function assertText(selector, expected) {
	const el = document.querySelector(selector);
	const actual = el === null ? null : el.textContent;
	if (actual !== expected) {
		throw new Error(
			`FAIL: ${selector} text is ${JSON.stringify(actual)}, expected ${JSON.stringify(expected)}`,
		);
	}
}

Deno.test("State A (setup missing): static gate mounts with zero fetches and zero timers", async () => {
	await loadApp({ loadConfig: false, healthFails: true });
	if (window.__JD_SETUP_MISSING__ !== true) {
		throw new Error(
			"FAIL: config.js must flag the missing setup via window.__JD_SETUP_MISSING__",
		);
	}
	if (fetchCount !== 0) {
		throw new Error(
			`FAIL: State A must make zero network calls (the port is unknown until config exists), got ${fetchCount}: ${[...fetchedPaths].join(", ")}`,
		);
	}
	if (intervalRecords.length !== 0) {
		throw new Error(
			`FAIL: State A must register zero timers (no backend to poll), got ${intervalRecords.length}`,
		);
	}
	const overlay = document.getElementById("connection-gate");
	if (!overlay) {
		throw new Error("FAIL: State A must mount the #connection-gate overlay");
	}
	assertText(".gate-title-down", "Job Detective isn't set up yet");
	assertText(
		".gate-detail",
		".jd-config.js not found — this frontend has never been configured by the setup script",
	);
	const help = document.querySelector(".gate-help");
	const helpText = help === null ? "" : (help.textContent ?? "");
	if (
		!helpText.includes("setup.ps1") ||
		!helpText.includes("setup.sh") ||
		!helpText.includes("Then reload this page.")
	) {
		throw new Error(
			`FAIL: State A help must point at both setup scripts, got: ${helpText}`,
		);
	}
	assertText(
		".gate-poll-note",
		"No backend to poll — the port lives in .jd-config.js.",
	);
	assertText(".gate-btn", "Reload");
	if (document.getElementById("onboarding-landing")) {
		throw new Error(
			"FAIL: State A must not mount the onboarding landing (init stopped at the gate)",
		);
	}
});

Deno.test("State B (backend down): gate shows raw error detail, polls at 2s, lifts on success, init resumes", async () => {
	await loadApp({ loadConfig: true, healthFails: true });
	if (window.__JD_SETUP_MISSING__ !== false) {
		throw new Error(
			"FAIL: a present config must not flag __JD_SETUP_MISSING__",
		);
	}
	// While the gate is up, init is suspended at the gate: only the health
	// ping went out, nothing else.
	if (!fetchedPaths.has("/") || fetchedPaths.has("/models")) {
		throw new Error(
			`FAIL: init must be suspended while the gate is up — fetched: ${[...fetchedPaths].join(", ")}`,
		);
	}
	const overlay = document.getElementById("connection-gate");
	if (!overlay) {
		throw new Error("FAIL: State B must mount the #connection-gate overlay");
	}
	assertText(".gate-title-down", "Backend unreachable");
	const detail = document.querySelector(".gate-detail");
	const detailText = detail === null ? "" : (detail.textContent ?? "");
	if (!detailText.includes("http://localhost:3004/")) {
		throw new Error(
			`FAIL: the gate detail must carry the raw URL, got: ${detailText}`,
		);
	}
	if (!detailText.includes("fetch failed")) {
		throw new Error(
			`FAIL: the gate detail must carry the raw fetch error (no obfuscation), got: ${detailText}`,
		);
	}
	const help = document.querySelector(".gate-help");
	const helpText = help === null ? "" : (help.textContent ?? "");
	if (!helpText.includes("cd backend") || !helpText.includes("cargo run")) {
		throw new Error(
			`FAIL: State B help must give the start command, got: ${helpText}`,
		);
	}
	assertText(".gate-poll-note", "Retrying every 2s…");
	assertText(".gate-btn", "Retry now");
	// The poll cadence matches the generations poll: one 2s interval.
	if (intervalRecords.length !== 1) {
		throw new Error(
			`FAIL: State B must register exactly one poll timer, got ${intervalRecords.length}`,
		);
	}
	if (intervalRecords[0].ms !== 2000) {
		throw new Error(
			`FAIL: the gate poll must keep the 2s cadence — got ${intervalRecords[0].ms}`,
		);
	}
	// Bring the backend up, fire the recorded tick: the gate must lift.
	healthFails = false;
	await intervalRecords[0].fn();
	await new Promise((r) => setTimeout(r, 10));
	if (document.getElementById("connection-gate")) {
		throw new Error("FAIL: a successful ping must lift the gate overlay");
	}
	if (!clearedHandles.includes(1)) {
		throw new Error(
			`FAIL: lifting the gate must clear its poll timer — cleared: ${JSON.stringify(clearedHandles)}`,
		);
	}
	// Init resumed and ran the normal sequence to completion.
	for (const path of ["/models", "/tools", "/conversations", "/applications"]) {
		if (!fetchedPaths.has(path)) {
			throw new Error(
				`FAIL: init must resume after the lift and fetch ${path} — fetched: ${[...fetchedPaths].join(", ")}`,
			);
		}
	}
	// The first-run logic proceeds: the conversations fetch succeeded and the
	// list is genuinely empty, so the onboarding landing mounts.
	if (!document.getElementById("onboarding-landing")) {
		throw new Error(
			"FAIL: after the lift, the first-run landing must mount (genuinely empty list)",
		);
	}
});

Deno.test("State B: Retry now forces an immediate ping and lifts the gate", async () => {
	await loadApp({ loadConfig: true, healthFails: true });
	const overlay = document.getElementById("connection-gate");
	if (!overlay) {
		throw new Error("FAIL: State B must mount the #connection-gate overlay");
	}
	const btn = document.querySelector(".gate-btn");
	if (btn === null) {
		throw new Error("FAIL: the gate must have a Retry now button");
	}
	if (btn.textContent !== "Retry now") {
		throw new Error(
			`FAIL: the gate button must read "Retry now", got: ${btn.textContent}`,
		);
	}
	// Bring the backend up, then force the ping via the button: no timer fire
	// needed, the lift must happen on the click.
	healthFails = false;
	/** @type {HTMLElement} */ (btn).click();
	await new Promise((r) => setTimeout(r, 10));
	if (document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: Retry now against a live backend must lift the gate",
		);
	}
	if (!clearedHandles.includes(1)) {
		throw new Error(
			`FAIL: lifting must clear the poll timer — cleared: ${JSON.stringify(clearedHandles)}`,
		);
	}
	if (!fetchedPaths.has("/models")) {
		throw new Error(
			`FAIL: init must resume after a button-lift — fetched: ${[...fetchedPaths].join(", ")}`,
		);
	}
});

Deno.test("healthy path: no gate mounts and no timers are registered", async () => {
	await loadApp({ loadConfig: true, healthFails: false });
	if (document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: a healthy backend must never mount the connection gate",
		);
	}
	if (intervalRecords.length !== 0) {
		throw new Error(
			`FAIL: healthy boot must register zero timers (zero added latency), got ${intervalRecords.length}`,
		);
	}
	if (!fetchedPaths.has("/") || !fetchedPaths.has("/models")) {
		throw new Error(
			`FAIL: the healthy path must still run the normal fetch sequence — fetched: ${[...fetchedPaths].join(", ")}`,
		);
	}
	const chip = document.getElementById("connectivity-status");
	if (!chip?.classList.contains("ok")) {
		throw new Error(
			`FAIL: the connectivity chip must show ok on a healthy boot — classes: ${chip === null ? "no chip" : chip.className}`,
		);
	}
});
