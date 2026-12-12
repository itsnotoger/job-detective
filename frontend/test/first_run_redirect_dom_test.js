/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
// Plan 0152 false-redirect guard: the first-run onboarding landing must mount
// only when the /conversations fetch SUCCEEDED and the list is genuinely
// empty. A failed fetch (network error, HTTP 500) must NOT look like a
// first run, or an existing user with the backend down is falsely redirected
// to the first-run scene.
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
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
const scriptsBlob = loadedTexts.join(";\n");

/**
 * Boot the full app (init included) against a scripted backend.
 * @param {"ok-empty" | "ok-items" | "network-fail" | "http-500"} conversationsMode
 */
async function loadApp(conversationsMode) {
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
		if (path === "/") {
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
			if (conversationsMode === "network-fail") {
				return Promise.reject(new TypeError("fetch failed"));
			}
			if (conversationsMode === "http-500") {
				return Promise.resolve(
					new Response(JSON.stringify({ error: "boom" }), {
						status: 500,
						headers: { "Content-Type": "application/json" },
					}),
				);
			}
			if (conversationsMode === "ok-items") {
				return Promise.resolve(
					jsonResponse([
						{
							id: "c1",
							title: "Existing conversation",
						},
					]),
				);
			}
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
	// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
	globalThis.eval(scriptsBlob);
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

/** @returns {HTMLElement | null} */
function landing() {
	return document.getElementById("onboarding-landing");
}

Deno.test("failed /conversations fetch (network error) must not mount the first-run landing", async () => {
	await loadApp("network-fail");
	if (landing())
		throw new Error(
			"FAIL: backend down looks like an empty list — the onboarding landing mounted on a failed fetch (false redirect)",
		);
});

Deno.test("failed /conversations fetch (HTTP 500) must not mount the first-run landing", async () => {
	await loadApp("http-500");
	if (landing())
		throw new Error(
			"FAIL: HTTP 500 on /conversations mounted the onboarding landing (false redirect)",
		);
});

Deno.test("successful empty /conversations still mounts the first-run landing", async () => {
	await loadApp("ok-empty");
	if (!landing())
		throw new Error(
			"FAIL: a genuinely empty conversation list must still mount the onboarding landing (first run)",
		);
});

Deno.test("successful non-empty /conversations mounts no landing", async () => {
	await loadApp("ok-items");
	if (landing())
		throw new Error(
			"FAIL: an existing conversation list must not mount the onboarding landing",
		);
});
