/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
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
let modelsFetchCount = 0;
let healthFails = false;
let modelsFails = false;
/** When true, /models fetches hang until the test releases them. */
let modelsHang = false;
/** @type {((response: Response) => void) | null} */
let modelsHangResolve = null;

/**
 * Boot the full app (init included) against a scripted backend.
 * @param {{ healthFails: boolean, modelsFails: boolean, modelsHang?: boolean }} opts
 */
async function loadApp(opts) {
	intervalRecords = [];
	clearedHandles = [];
	fetchedPaths = new Set();
	modelsFetchCount = 0;
	healthFails = opts.healthFails;
	modelsFails = opts.modelsFails;
	modelsHang = opts.modelsHang ?? false;
	modelsHangResolve = null;
	const win = new HappyDomWindow();
	globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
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
			modelsFetchCount++;
			if (modelsHang) {
				return new Promise((resolve) => {
					modelsHangResolve = resolve;
				});
			}
			if (modelsFails) {
				return Promise.resolve(
					new Response(
						JSON.stringify({
							error: "upstream provider unreachable",
							details:
								"error trying to connect: tcp connect error: Connection refused (os error 10061)",
						}),
						{
							status: 502,
							headers: { "Content-Type": "application/json" },
						},
					),
				);
			}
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
	/** @type {string[]} */
	const loadedTexts = [];
	for (const resolved of resolvedSrcs) {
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

/**
 * @param {string[]} expected - tone-suffixed labels, e.g. ["Backend:ok", "Provider:err"]
 */
function assertIndicators(expected) {
	const actual = [
		...document.querySelectorAll("#connection-gate .gate-indicator"),
	].map(
		(chip) =>
			`${chip.textContent}:${chip.className.replace("gate-indicator ", "")}`,
	);
	if (actual.join(", ") !== expected.join(", ")) {
		throw new Error(
			`FAIL: indicators are [${actual.join(", ")}], expected [${expected.join(", ")}]`,
		);
	}
}

Deno.test("provider down (health ok): gate holds on provider state, init does not proceed to onboarding", async () => {
	await loadApp({ healthFails: false, modelsFails: true });
	const overlay = document.getElementById("connection-gate");
	if (!overlay) {
		throw new Error(
			"FAIL: health ok + /models failure must mount the #connection-gate overlay (provider stage)",
		);
	}
	if (document.querySelectorAll("#connection-gate").length !== 1) {
		throw new Error("FAIL: exactly one gate overlay may be mounted");
	}
	assertText(".gate-title-down", "Provider unreachable");
	assertIndicators(["Backend:ok", "Provider:err"]);
	const detail = document.querySelector(".gate-detail");
	const detailText = detail === null ? "" : (detail.textContent ?? "");
	if (!detailText.includes("http://localhost:3004/models")) {
		throw new Error(
			`FAIL: the gate detail must carry the raw URL, got: ${detailText}`,
		);
	}
	if (!detailText.includes("HTTP 502")) {
		throw new Error(
			`FAIL: the gate detail must carry the raw status, got: ${detailText}`,
		);
	}
	if (!detailText.includes("Connection refused (os error 10061)")) {
		throw new Error(
			`FAIL: the gate detail must carry the raw provider error verbatim (no obfuscation), got: ${detailText}`,
		);
	}
	const help = document.querySelector(".gate-help");
	const helpText = help === null ? "" : (help.textContent ?? "");
	for (const needle of ["running", ".env.local", "BASE_URL"]) {
		if (!helpText.includes(needle)) {
			throw new Error(
				`FAIL: the provider gate help must mention ${JSON.stringify(needle)}, got: ${helpText}`,
			);
		}
	}
	if (helpText.includes("CHAT_PATH")) {
		throw new Error(
			`FAIL: CHAT_PATH is chat-only and must not appear in the provider help, got: ${helpText}`,
		);
	}
	assertText(".gate-poll-note", "Retrying every 2s…");
	assertText(".gate-btn", "Retry now");
	if (intervalRecords.length !== 1) {
		throw new Error(
			`FAIL: the provider gate must register exactly one poll timer, got ${intervalRecords.length}`,
		);
	}
	if (intervalRecords[0].ms !== 2000) {
		throw new Error(
			`FAIL: the gate poll must keep the 2s cadence - got ${intervalRecords[0].ms}`,
		);
	}
	if (!fetchedPaths.has("/") || !fetchedPaths.has("/models")) {
		throw new Error(
			`FAIL: the gate must have probed health and the provider - fetched: ${[...fetchedPaths].join(", ")}`,
		);
	}
	for (const path of ["/tools", "/conversations", "/applications"]) {
		if (fetchedPaths.has(path)) {
			throw new Error(
				`FAIL: init must be suspended while the gate is up - ${path} was fetched: ${[...fetchedPaths].join(", ")}`,
			);
		}
	}
	if (document.getElementById("onboarding-landing")) {
		throw new Error(
			"FAIL: init must NOT proceed to onboarding while the provider gate holds",
		);
	}
});

Deno.test("provider recovers while the gate holds: the poll lifts the gate and init proceeds", async () => {
	await loadApp({ healthFails: false, modelsFails: true });
	if (!document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: the provider gate must be up before the recovery scenario",
		);
	}
	modelsFails = false;
	await intervalRecords[0].fn();
	await new Promise((r) => setTimeout(r, 10));
	if (document.getElementById("connection-gate")) {
		throw new Error("FAIL: a reachable provider must lift the gate overlay");
	}
	if (!clearedHandles.includes(1)) {
		throw new Error(
			`FAIL: lifting the gate must clear its poll timer - cleared: ${JSON.stringify(clearedHandles)}`,
		);
	}
	for (const path of ["/tools", "/conversations", "/applications"]) {
		if (!fetchedPaths.has(path)) {
			throw new Error(
				`FAIL: init must resume after the lift and fetch ${path} - fetched: ${[...fetchedPaths].join(", ")}`,
			);
		}
	}
	if (!document.getElementById("onboarding-landing")) {
		throw new Error(
			"FAIL: after the lift, the first-run landing must mount (genuinely empty list)",
		);
	}
});

Deno.test("Retry now against a still-down provider holds; against a recovered provider lifts", async () => {
	await loadApp({ healthFails: false, modelsFails: true });
	const btn = /** @type {HTMLButtonElement | null} */ (
		document.querySelector(".gate-btn")
	);
	if (btn === null) {
		throw new Error("FAIL: the provider gate must have a Retry now button");
	}
	if (btn.textContent !== "Retry now") {
		throw new Error(
			`FAIL: the gate button must read "Retry now", got: ${btn.textContent}`,
		);
	}
	modelsFails = true;
	await btn.click();
	await new Promise((r) => setTimeout(r, 10));
	if (!document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: Retry now against a still-down provider must hold the gate",
		);
	}
	modelsFails = false;
	await btn.click();
	await new Promise((r) => setTimeout(r, 10));
	if (document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: Retry now against a recovered provider must lift the gate",
		);
	}
	if (!clearedHandles.includes(1)) {
		throw new Error(
			`FAIL: lifting must clear the poll timer - cleared: ${JSON.stringify(clearedHandles)}`,
		);
	}
	if (!fetchedPaths.has("/tools")) {
		throw new Error(
			`FAIL: init must resume after a button-lift - fetched: ${[...fetchedPaths].join(", ")}`,
		);
	}
});

Deno.test("sequential gate states swap in place: backend-down becomes provider-unreachable without DOM churn", async () => {
	await loadApp({ healthFails: true, modelsFails: true });
	const overlayBefore = document.getElementById("connection-gate");
	if (!overlayBefore) {
		throw new Error(
			"FAIL: the backend-down gate must be up before the swap scenario",
		);
	}
	assertText(".gate-title-down", "Backend unreachable");
	assertIndicators(["Backend:err", "Provider:err"]);
	healthFails = false;
	await intervalRecords[0].fn();
	await new Promise((r) => setTimeout(r, 10));
	const overlayAfter = document.getElementById("connection-gate");
	if (overlayAfter !== overlayBefore) {
		throw new Error(
			"FAIL: the gate state swap must update the overlay in place, not delete-and-replace it",
		);
	}
	if (document.querySelectorAll("#connection-gate").length !== 1) {
		throw new Error("FAIL: the swap must not leave a duplicate overlay");
	}
	assertText(".gate-title-down", "Provider unreachable");
	assertIndicators(["Backend:ok", "Provider:err"]);
	const help = document.querySelector(".gate-help");
	const helpText = help === null ? "" : (help.textContent ?? "");
	if (!helpText.includes(".env.local")) {
		throw new Error(
			`FAIL: the swapped card must show the provider help, got: ${helpText}`,
		);
	}
	const detail = document.querySelector(".gate-detail");
	const detailText = detail === null ? "" : (detail.textContent ?? "");
	if (!detailText.includes("HTTP 502")) {
		throw new Error(
			`FAIL: the swapped card must show the raw provider error, got: ${detailText}`,
		);
	}
	if (intervalRecords.length !== 1) {
		throw new Error(
			`FAIL: the in-place swap must keep exactly one poll timer, got ${intervalRecords.length}`,
		);
	}
});

Deno.test("poll-overlap guard: ticks do not pile up while a provider probe is in flight", async () => {
	await loadApp({ healthFails: false, modelsFails: true });
	if (intervalRecords.length !== 1) {
		throw new Error(
			`FAIL: the provider gate must register exactly one poll timer, got ${intervalRecords.length}`,
		);
	}
	const probesAtBoot = modelsFetchCount;
	modelsHang = true;
	const pendingTick = /** @type {Promise<void>} */ (
		/** @type {unknown} */ (intervalRecords[0].fn())
	);
	await intervalRecords[0].fn();
	await intervalRecords[0].fn();
	await new Promise((r) => setTimeout(r, 0));
	if (modelsFetchCount !== probesAtBoot + 1) {
		throw new Error(
			`FAIL: poll ticks must not pile up while a probe is in flight - /models fetched ${modelsFetchCount} time(s), expected ${probesAtBoot + 1}`,
		);
	}
	if (modelsHangResolve === null) {
		throw new Error("FAIL: the hanging provider probe was never registered");
	}
	const release = modelsHangResolve;
	modelsHangResolve = null;
	release(
		new Response(
			JSON.stringify({
				error: "upstream provider unreachable",
				details: "connection refused while the probe was in flight",
			}),
			{ status: 502, headers: { "Content-Type": "application/json" } },
		),
	);
	await new Promise((r) => setTimeout(r, 10));
	if (!document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: the gate must hold after the released probe reports failure",
		);
	}
	await pendingTick;
	modelsHang = false;
	modelsFails = false;
	await intervalRecords[0].fn();
	await new Promise((r) => setTimeout(r, 10));
	if (document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: after the in-flight probe settles, the next tick must be able to lift",
		);
	}
});

Deno.test("healthy provider: no gate mounts, no timers, boot proceeds", async () => {
	await loadApp({ healthFails: false, modelsFails: false });
	if (document.getElementById("connection-gate")) {
		throw new Error(
			"FAIL: a reachable provider must never mount the connection gate",
		);
	}
	if (intervalRecords.length !== 0) {
		throw new Error(
			`FAIL: healthy boot must register zero timers, got ${intervalRecords.length}`,
		);
	}
	if (!fetchedPaths.has("/") || !fetchedPaths.has("/models")) {
		throw new Error(
			`FAIL: the healthy path must still run the normal fetch sequence - fetched: ${[...fetchedPaths].join(", ")}`,
		);
	}
	if (!document.getElementById("onboarding-landing")) {
		throw new Error(
			"FAIL: healthy boot with an empty conversation list must mount the onboarding landing",
		);
	}
});
