/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * s_new_chat_reset_dom_test.js — DOM test: a "New Chat" while the multi
 * input bar is showing clears the bar (the bar follows the viewport).
 *
 * Self-contained happy-dom harness: owns its own `window`/`document` + the
 * real index.html `<body>`; the full classic-script closure of index.html
 * (every local `<script src>`, in document order) is loaded in a SINGLE
 * indirect eval — one shared lexical environment, exactly as the browser
 * resolves the cross-file refs; then drives the REAL
 * `window.createNewConversation()` (app.js).
 *
 * Run: `deno test --config test/deno.json test/s_new_chat_reset_dom_test.js`
 * from `frontend/` (that config resolves the `happy-dom` import under its
 * own `test/deno.lock`); also part of `deno task --cwd frontend validate`.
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
 * fetch stub: valid JSON per route; `/models` is non-empty so the
 * post-reset send button lands enabled (chat mode).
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
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

// No-op the recurring 2s generations poll (it would hang the runner); the
// synchronous override lands before init's microtask cascade reaches it.
window.discoverActiveGenerations = async () => {};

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

await new Promise((r) => setTimeout(r, 10));

Deno.test("new chat clears the multi input bar (0115 defect #9)", () => {
	appendRunCard([cNode], true);
	if (!window.isMultiInputBarActive()) {
		throw new Error("precondition: the multi input bar is not showing");
	}
	if (document.querySelector(".multi-input-bar") === null) {
		throw new Error("precondition: .multi-input-bar is not in the DOM");
	}

	window.createNewConversation();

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
