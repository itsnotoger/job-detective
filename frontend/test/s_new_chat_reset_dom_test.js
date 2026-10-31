/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * s_new_chat_reset_dom_test.js — plan 0115 defect #9: a "New Chat" while the
 * multi input bar is showing must clear the bar (the bar FOLLOWS THE VIEWPORT,
 * exactly like the attached stream and the stale-child state). RED BEFORE the
 * fix (resetConversationState never cleared the bar), GREEN after.
 *
 * SELF-CONTAINED harness: this test OWNS its own happy-dom world (its own
 * `window` alias + `document` + the REAL index.html `<body>`) and loads the
 * FULL index.html classic-script closure (every local `<script src>`, in index.html document
 * order) as
 * ONE indirect eval — one shared lexical environment, exactly as the browser
 * resolves the cross-file `const`/`function` refs (a SEPARATE indirect eval
 * cannot see another eval's top-level `const`/`let`, so the loaded set MUST be
 * one consistent closure in one eval). It drives the REAL new-chat path —
 * `window.createNewConversation()` → `resetConversationState()` (both app.js)
 * — which lives in app.js and is only reachable through the full closure
 * (the 5-file render path in render_cards_dom_test.js cannot reach it).
 *
 * Run in its OWN `deno test` process (the frontend `test` task invokes this
 * file in a separate invocation from render_cards_dom_test.js): the two DOM
 * tests each own a full classic-script world and CANNOT share one Deno
 * process — top-level `await`s interleave ACROSS files, so neither can rely on
 * the other having set the shared `globalThis.document` first (the fragile
 * import-order coupling a single-invocation harness would require — it
 * manifests as `ReferenceError: document is not defined` when the order
 * flips). Separate processes = separate globals = each test is independently
 * runnable and order-proof.
 *
 * init() (app.js's trailing IIFE) does real fetches and starts the generations
 * poll (a recurring 2s `setTimeout` that would HANG the Deno runner). We stub
 * `globalThis.fetch` BEFORE the eval (URL-aware, minimal valid JSON) and no-op
 * `window.discoverActiveGenerations` AFTER the eval (before init's microtask
 * cascade reaches it — init has only reached its first `await` when the eval
 * returns) to keep the runner from hanging. A single macrotask `await` then
 * lets init's fetch cascade settle, so `models.length > 0` and the post-reset
 * send button lands in chat mode (enabled).
 *
 * The render fixture mirrors render_cards_dom_test.js's cNode (the SAME
 * two-question pause): one run card for the C leaf, whose C/R terminal branch
 * signals `showMultiInputBar` and mounts the bar into the real body's
 * `#composer`. The REAL `attachMessageChrome` throws a contract violation for
 * this synthetic fixture (its first guard, "card c1 has no run_id":
 * appendRunCard never registers its fixture members in
 * `JD.state.messageById` — registration happens only in
 * conversation.js/branching.js/app.js — so the C is a leaf that was never
 * registered, NOT an unresolvable head); appendRunCard's try/catch tolerates
 * it, and the bar signaling (showMultiInputBar) is INDEPENDENT of that
 * try/catch (render_cards.js), so the bar mounts regardless — no capture-spy
 * needed.
 *
 * Part of the gate: `deno task --cwd frontend validate`.
 */

// --- The self-contained classic-script-faithful harness -----------------------

// This test's OWN happy-dom window (independent of render_cards_dom_test.js).
const win = new HappyDomWindow();
// `window` === the global object (classic-script `window.X` assignments land on
// the global, as in the browser); `document` === this test's happy-dom document.
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// The body is the REAL index.html `<body>` (extracted at test time), so every
// load-time `document.getElementById` ref the classic scripts make resolves,
// and the composer is the verbatim `#composer` the bar mounts into.
const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

/**
 * URL-aware fetch stub for init's cascade (and any incidental fetch): minimal
 * valid JSON per route. `/models` returns one model so the post-reset send
 * button is enabled (chat mode); the rest are empty-but-valid so the defensive
 * `if (!Array.isArray(data))` paths take no error branch.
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
							: path === "/generations"
								? { generations: [] }
								: {};
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status: 200,
			headers: { "Content-Type": "application/json" },
		}),
	);
};

// Derive the classic-script load list from index.html itself (the source of
// truth for which scripts the app loads and in what order), rather than a
// hand-kept copy that could drift. Match every `<script src="...">` in document
// order, keep only LOCAL (scheme-less) srcs, and resolve each against
// index.html's own URL — exactly as a browser does (the test lives in test/,
// so resolving against import.meta.url would look in the wrong directory).
const indexUrl = new URL("../index.html", import.meta.url);
const localSrcs = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)]
	.map((m) => m[1])
	.filter((src) => !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(src));
if (localSrcs.length === 0)
	throw new Error("harness: derived no local <script src> from index.html");
// app.js is the entry point (always the last <script> in index.html); guard
// that a restructure did not drop it from the derived local set.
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

// No-op the generations poll BEFORE init's microtask cascade reaches
// window.discoverActiveGenerations(): the poll is a recurring 2s setTimeout
// that would otherwise hang the Deno test runner. init's IIFE has only reached
// its first `await` (the eval returned), so this synchronous override lands in
// time. (async: the real signature returns a Promise.)
window.discoverActiveGenerations = async () => {};

// Drive the render path to mount the N=2 multi input bar in the REAL body's
// #composer (the fixture mirrors render_cards_dom_test.js's cNode — the SAME
// Q1/Q2 pause).
const Q1 = "How much experience do you have with Rust?";
const Q2 = "What kind of role are you targeting?";

/** @type {Message} */
const cNode = {
	id: "c1",
	role: "tool_use",
	content: [
		{
			type: "tool_use",
			id: "tu_1",
			name: "ask_calibration",
			input: { question: Q1, choices: ["A1", "B1"] },
		},
		{
			type: "tool_use",
			id: "tu_2",
			name: "ask_calibration",
			input: { question: Q2, choices: ["A2", "B2"] },
		},
	],
	content_type: "tool_use",
	run_id: "r_x",
	stop_reason: null,
	variant: 0,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
appendRunCard([cNode], true);

// Let init's fetch cascade settle (all microtasks drain before this macrotask
// fires) so models.length > 0 and the post-reset send button lands in chat mode.
await new Promise((r) => setTimeout(r, 10));

// --- The RED assertion: New Chat clears the multi input bar (defect #9) ------

Deno.test("new chat clears the multi input bar (0115 defect #9)", () => {
	// Precondition: the bar is showing (N=2 multi-pause). Re-drive the render
	// path to GUARANTEE it (showMultiInputBar is idempotent: it removes a prior
	// bar first and rebuilds).
	appendRunCard([cNode], true);
	if (!window.isMultiInputBarActive()) {
		throw new Error("precondition: the multi input bar is not showing");
	}
	if (document.querySelector(".multi-input-bar") === null) {
		throw new Error("precondition: .multi-input-bar is not in the DOM");
	}

	// Drive the REAL new-chat path (the #new-conv-btn action). window
	// .createNewConversation is set at app.js top-level (synchronously) and is
	// the very function the button calls, so invoking it directly drives the
	// real path deterministically (resetConversationState runs synchronously
	// inside it).
	window.createNewConversation();

	// The user-visible contract: the bar is cleared, the input is restored, the
	// bar is no longer active, and the send button is back in chat mode.
	const bar = document.querySelector(".multi-input-bar");
	if (bar?.isConnected) {
		throw new Error(
			"FAIL: .multi-input-bar is still in the DOM after New Chat (defect #9)",
		);
	}
	const input = /** @type {HTMLInputElement | null} */ (
		document.querySelector("#message-input")
	);
	if (input === null || input.hidden !== false) {
		throw new Error(
			"FAIL: #message-input is still hidden after New Chat (defect #9)",
		);
	}
	if (window.isMultiInputBarActive() !== false) {
		throw new Error(
			"FAIL: isMultiInputBarActive() is still true after New Chat (defect #9)",
		);
	}
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.querySelector("#send-btn")
	);
	if (sendBtn === null || sendBtn.disabled !== false) {
		throw new Error(
			"FAIL: #send-btn is not enabled (chat mode) after New Chat (defect #9)",
		);
	}
});
