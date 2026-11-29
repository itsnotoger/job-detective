/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * cache_ttl_gate_dom_test.js — plan-0139 round 3: the developer-mode gate on
 * the top-bar cache controls.
 *
 * The `#cache-ttl-area` (the `Cache:` select + the ⚠ cache note) is hidden
 * unless the developer-mode toggle is on, driven exactly like the
 * data-explorer button (`dataExplorerBtn.hidden = !JD.state.developerMode`).
 * The ⚠ note has MOVED out of the tool-bag area to after the cache select,
 * so it travels with the select (same visibility). When hidden the select
 * keeps its session state (nothing is persisted; hiding must not reset it).
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) is loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs — matching the other
 * DOM tests. init() runs at eval (the app.js IIFE) against the fetch stub
 * below, so the top bar is in its fresh-load state before any scenario runs.
 *
 * Covered:
 *  - fresh load (developer mode defaults OFF) → `#cache-ttl-area` hidden;
 *  - the ⚠ note lives AFTER the select, inside `#cache-ttl-area` (moved out
 *    of the tool-bag area, which no longer carries it);
 *  - developer mode ON (the public checkbox path) → the area is visible;
 *  - developer mode OFF again → hidden again;
 *  - hiding the area does NOT reset the select's session value.
 *
 * Run: `deno task --cwd frontend test-one test/cache_ttl_gate_dom_test.js`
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
 * The fetch stub: enough of the backend for init() to finish (connectivity,
 * models, tools, conversations, applications, generations). All 200.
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
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: a recurring setTimeout that would hang the runner.
window.discoverActiveGenerations = async () => {};

// Let init() (the app.js IIFE, started by the eval above) finish: the whole
// microtask chain of its awaited fetches drains before this macrotask.
await new Promise((r) => setTimeout(r, 10));

// --- Helpers ------------------------------------------------------------------

/** @returns {HTMLElement} the `#cache-ttl-area` top-bar area. */
const cacheArea = () => {
	const el = /** @type {HTMLElement | null} */ (
		document.getElementById("cache-ttl-area")
	);
	if (!el) throw new Error("harness: #cache-ttl-area missing from the DOM");
	return el;
};
/** @returns {HTMLSelectElement} the `#cache-ttl-select`. */
const cacheSelect = () => {
	const el = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("cache-ttl-select")
	);
	if (!el) throw new Error("harness: #cache-ttl-select missing from the DOM");
	return el;
};
/** @returns {HTMLInputElement} the developer-mode checkbox. */
const devModeToggle = () => {
	const el = /** @type {HTMLInputElement | null} */ (
		document.getElementById("developer-mode")
	);
	if (!el) throw new Error("harness: #developer-mode missing from the DOM");
	return el;
};
/**
 * Toggle the developer-mode checkbox through the public path: set `checked`
 * then fire `change` (the handler is wired as `onchange`).
 * @param {boolean} enabled
 */
function setDeveloperMode(enabled) {
	const cb = devModeToggle();
	cb.checked = enabled;
	cb.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("change", { bubbles: true }))
		),
	);
}
/**
 * Change the cache select through the public path: set `value` then fire
 * `change` (the handler is wired as `onchange`).
 * @param {string} value
 */
function setCacheTtl(value) {
	const sel = cacheSelect();
	sel.value = value;
	sel.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("change", { bubbles: true }))
		),
	);
}

// --- S1: fresh load (developer mode OFF) → the cache area is hidden ----------
Deno.test("S1 fresh load: developer mode defaults OFF and the cache area is hidden", () => {
	const cb = devModeToggle();
	if (cb.checked !== false)
		throw new Error("S1: developer mode should default to OFF");
	if (JD.state.developerMode !== false)
		throw new Error(
			"S1: JD.state.developerMode should default to false (got " +
				String(JD.state.developerMode) +
				")",
		);
	if (cacheArea().hidden !== true)
		throw new Error("S1: #cache-ttl-area should be hidden on a fresh load");
});

// --- S2: the ⚠ note moved to after the select, inside the cache area ----------
Deno.test("S2 the ⚠ cache note is inside #cache-ttl-area, after the select", () => {
	const area = cacheArea();
	const note = /** @type {HTMLElement | null} */ (
		area.querySelector(".cache-note")
	);
	if (!note)
		throw new Error(
			"S2: no .cache-note inside #cache-ttl-area (the note did not move)",
		);
	// The note must come AFTER the select (its visibility travels with it).
	const select = cacheSelect();
	const pos = note.compareDocumentPosition(select);
	// DOCUMENT_POSITION_PRECEDING (bit 2): set if `select` precedes `note`,
	// i.e. the note follows the select in document order.
	if ((pos & 2) === 0) {
		throw new Error(
			"S2: the .cache-note does not follow #cache-ttl-select in the area",
		);
	}
	// The visible text is unchanged.
	if (note.textContent !== "⚠ cache")
		throw new Error(
			"S2: the note's visible text changed (got " +
				JSON.stringify(note.textContent) +
				")",
		);
	// The old class name is gone from the whole top bar (renamed).
	if (document.querySelector(".tool-cache-note"))
		throw new Error(
			"S2: the old .tool-cache-note class is still in the DOM (not renamed)",
		);
	// The tool-bag area no longer carries the note.
	const toolArea = /** @type {HTMLElement | null} */ (
		document.getElementById("tool-selection-area")
	);
	if (toolArea?.querySelector(".cache-note"))
		throw new Error(
			"S2: the note is still inside #tool-selection-area (it should have moved)",
		);
});

// --- S3: developer mode ON → the cache area is visible ------------------------
Deno.test("S3 developer mode ON (public checkbox path) → the cache area is visible", () => {
	// Precondition: start from the fresh-load (hidden) state.
	if (cacheArea().hidden !== true)
		throw new Error("S3: precondition — the cache area should start hidden");
	setDeveloperMode(true);
	if (JD.state.developerMode !== true)
		throw new Error(
			"S3: JD.state.developerMode should be true after the toggle",
		);
	if (cacheArea().hidden !== false)
		throw new Error(
			"S3: #cache-ttl-area should be visible when developer mode is on",
		);
});

// --- S4: developer mode OFF again → hidden again ------------------------------
Deno.test("S4 developer mode OFF again → the cache area is hidden again", () => {
	// Precondition: start visible (from S3).
	if (cacheArea().hidden !== false)
		throw new Error("S4: precondition — the cache area should start visible");
	setDeveloperMode(false);
	if (JD.state.developerMode !== false)
		throw new Error(
			"S4: JD.state.developerMode should be false after the toggle",
		);
	if (cacheArea().hidden !== true)
		throw new Error(
			"S4: #cache-ttl-area should be hidden again when developer mode is off",
		);
});

// --- S5: hiding the area does NOT reset the select's session value ------------
Deno.test("S5 hiding the area does not reset the select's session value", () => {
	// Choose a non-default value while visible.
	setDeveloperMode(true);
	if (cacheArea().hidden !== false)
		throw new Error("S5: precondition — the area should be visible");
	setCacheTtl("long");
	if (JD.state.cacheTtl !== "long")
		throw new Error(
			"S5: JD.state.cacheTtl should be 'long' (got " +
				String(JD.state.cacheTtl) +
				")",
		);
	// Hide the area (developer mode OFF): the value must survive.
	setDeveloperMode(false);
	if (cacheArea().hidden !== true)
		throw new Error("S5: the area should be hidden after the toggle");
	if (cacheSelect().value !== "long")
		throw new Error(
			"S5: hiding the area reset the select's value (got " +
				JSON.stringify(cacheSelect().value) +
				")",
		);
	if (JD.state.cacheTtl !== "long")
		throw new Error(
			"S5: hiding the area reset JD.state.cacheTtl (got " +
				String(JD.state.cacheTtl) +
				")",
		);
	// Re-show: the value is still what the user picked.
	setDeveloperMode(true);
	if (cacheSelect().value !== "long")
		throw new Error(
			"S5: re-showing the area lost the select's value (got " +
				JSON.stringify(cacheSelect().value) +
				")",
		);
});
