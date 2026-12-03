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
// The sidebar's detached-rect fallback reads window.innerHeight; Deno's
// globalThis (the stand-in window) has no layout, so pin it.
Object.defineProperty(globalThis, "innerHeight", { value: 768 });

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

/**
 * The composer sends' POST bodies, in order (plan 0150 U2 wire test).
 * @type {Array<Record<string, unknown>>}
 */
const sentBodies = [];

// --- plan 0150 inc 4: composer input persistence (data + helpers) ----------

/**
 * The relayed DB-confirmation U-node (the backend commits the user row
 * BEFORE relaying it — chat.rs persist_chat_unit0).
 * @type {JDWireMessage}
 */
const uNode = {
	id: "u1",
	conversation_id: "c1",
	role: "user",
	content: /** @type {Array<JDContentBlock>} */ ([
		/** @type {Record<string, unknown>} */ ({
			type: "text",
			text: "hello\nworld",
		}),
	]),
	created_at: null,
	parent_message_id: null,
	variant: 0,
	branch_viewed_child_variant: 0,
	run_id: null,
	stop_reason: null,
	provisional: false,
	unseen: false,
};

/** The typeless final JDChatResponse line (the run's success terminal). */
/** @type {JDChatResponse} */
const chatCompletion = {
	reply: "ok",
	conversation_id: "c1",
	model_id: "m1",
	user_message_id: "u1",
	assistant_message_id: "u1",
	variant: 0,
	selected_path_variants: [["u1", 0]],
	branch_viewed_child_variant: {},
	new_messages: [],
};

/** The post-send sync's GET /conversations/c1 answer. */
/** @type {JDConversationDetail} */
const conversationDetail = {
	id: "c1",
	model_id: "m1",
	selected_path_variants: [["u1", 0]],
	messages: [uNode],
	branch_viewed_child_variant: {},
	last_seen_revision: 1,
	updated_at: "2026-12-02T00:00:00Z",
	active_generation_seq: null,
	just_seen: [],
};

/**
 * One-shot override for the next POST to `/`: the streaming send tests set
 * it to a 200 run-stream response; null (the default) keeps the 500 answer.
 * @type {Response | null}
 */
let nextPostResponse = null;

/**
 * A 200 run-stream response whose body is the given NDJSON lines in order
 * (the `type: "message"` relay lines, the `type: "stopped"` line, and the
 * typeless final JDChatResponse line, in protocol order).
 * @param {string[]} lines
 */
function runStreamResponse(lines) {
	const encoder = new TextEncoder();
	const body = new ReadableStream({
		/** @param {ReadableStreamDefaultController} ctrl */
		start(ctrl) {
			for (const line of lines) {
				ctrl.enqueue(encoder.encode(`${line}\n`));
			}
			ctrl.close();
		},
	});
	return new Response(body, {
		status: 200,
		headers: { "Content-Type": "application/x-ndjson" },
	});
}

/**
 * Isolate the send path: fresh node state, the messages pane cleared, and
 * the viewport on the existing conversation "c1" (whose sync endpoints are
 * stubbed below).
 */
function resetForSend() {
	JD.state.messageById = {};
	JD.state.activePath = [];
	JD.state.bvcv = {};
	JD.state.childrenByParent = new Map();
	JD.state.justSeenNodeIds = [];
	JD.state.activeGenerationRun = {};
	JD.state.activeGenerations = {};
	JD.state.inflightGenerations = {};
	JD.state.inflightOps = {};
	/** @type {HTMLElement} */ (document.getElementById("messages")).innerHTML =
		"";
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = "c1";
}

/**
 * Fire the composer's Enter keydown (the send routing).
 * @param {HTMLTextAreaElement} input
 */
function fireEnter(input) {
	input.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.KeyboardEvent("keydown", {
					key: "Enter",
					bubbles: true,
					cancelable: true,
				})
			)
		),
	);
}

/**
 * fetch stub: valid JSON per route; `/models` is non-empty so the
 * post-reset send button lands enabled (chat mode). A POST to `/` (the
 * composer send) is captured in `sentBodies` and answered by
 * `nextPostResponse` (one-shot; the streaming send tests) or 500 by default
 * (the clean !ok path that needs no stream).
 * @param {string | Request | URL} input
 * @param {RequestInit | undefined} init
 * @returns {Promise<Response>}
 */
globalThis.fetch = (input, init) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	if (path === "/" && init?.method === "POST") {
		sentBodies.push(JSON.parse(/** @type {string} */ (init.body)));
		if (nextPostResponse !== null) {
			const override = nextPostResponse;
			nextPostResponse = null;
			return Promise.resolve(override);
		}
		return Promise.resolve(
			new Response("error", {
				status: 500,
				headers: { "Content-Type": "application/json" },
			}),
		);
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
						: path === "/conversations/c1"
							? conversationDetail
							: path === "/conversations/c1/applications"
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
	const input = /** @type {HTMLTextAreaElement | null} */ (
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

// --- plan 0150 U2: composer keydown routing + newline wire passthrough ---

/**
 * Let the (unawaited) send chain settle: the stubbed POST resolves as a
 * microtask, the !ok branch restores the field's value, the finally
 * re-evaluates the send gate.
 */
async function settleSend() {
	await new Promise((r) => setTimeout(r, 10));
}

Deno.test("composer: Enter sends, and the interior newline reaches the POST body verbatim (edge-trim only)", async () => {
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	const before = sentBodies.length;
	input.value = "  line1\nline2  ";
	input.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.KeyboardEvent("keydown", {
					key: "Enter",
					bubbles: true,
					cancelable: true,
				})
			)
		),
	);
	await settleSend();
	if (sentBodies.length !== before + 1)
		throw new Error(
			`Enter must fire the send path — expected exactly one more captured POST body, got ${sentBodies.length - before}`,
		);
	const sent = sentBodies[sentBodies.length - 1];
	if (sent.message !== "line1\nline2")
		throw new Error(
			`the wire body must be edge-trim only (interior newline verbatim) — expected ${JSON.stringify("line1\nline2")}, got ${JSON.stringify(sent.message)}`,
		);
});

Deno.test("composer: Shift+Enter does NOT send, and the value keeps the newline", async () => {
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	const before = sentBodies.length;
	input.value = "a\nb";
	input.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.KeyboardEvent("keydown", {
					key: "Enter",
					shiftKey: true,
					bubbles: true,
					cancelable: true,
				})
			)
		),
	);
	await settleSend();
	if (sentBodies.length !== before)
		throw new Error(
			`Shift+Enter must NOT fire the send path — expected no new POST body, got ${sentBodies.length - before}`,
		);
	if (input.value !== "a\nb")
		throw new Error(
			`Shift+Enter must leave the value (newline included) intact — got ${JSON.stringify(input.value)}`,
		);
});

// --- plan 0150 inc 4: composer input persistence ---------------------------

Deno.test("inc 4: a relayed role:user row (the DB confirmation) clears the field through the write channel (no JS height mutation)", async () => {
	resetForSend();
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	window.setMessageInputValue("hello\nworld");

	// Existing chat (the viewport is "c1"): the stream relays the
	// DB-confirmation U-node, then the success terminal.
	nextPostResponse = runStreamResponse([
		JSON.stringify({ type: "message", message: uNode }),
		JSON.stringify(chatCompletion),
	]);
	fireEnter(input);
	await settleSend();

	const valueAfter = input.value;
	if (valueAfter !== "")
		throw new Error(
			`the relayed role:user row must clear the field (the DB confirmation), got ${JSON.stringify(valueAfter)}`,
		);
	const heightAfter = input.style.height;
	if (heightAfter !== "")
		throw new Error(
			`the cleared field must carry NO JS inline height (native field-sizing owns the box) - got ${JSON.stringify(heightAfter)}`,
		);
});

Deno.test("inc 4: a non-2xx send leaves the field EXACTLY as typed (not trimmed, not cleared)", async () => {
	resetForSend();
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	const exact = "  exact  text  ";
	input.value = exact;
	fireEnter(input);
	await settleSend();
	if (input.value !== exact)
		throw new Error(
			`a pre-confirmation failure must leave the field EXACTLY as typed (not trimmed, not cleared) — expected ${JSON.stringify(exact)}, got ${JSON.stringify(input.value)}`,
		);
});

Deno.test("inc 4: the Stop path does NOT clear the field", async () => {
	resetForSend();
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	const exact = "exact typed text";
	input.value = exact;
	// The stream ends with a Stop and NO relayed U-node (the stop landed
	// before the DB confirmation): the RunStoppedError branch runs.
	nextPostResponse = runStreamResponse([
		JSON.stringify({ type: "stopped", seq: 1 }),
	]);
	fireEnter(input);
	await settleSend();
	if (input.value !== exact)
		throw new Error(
			`the Stop path must NOT clear the field (no U-node was relayed, so the exact typed text remains) — got ${JSON.stringify(input.value)}`,
		);
});

Deno.test("inc 4: setMessageInputValue sets the value (the write channel) and leaves NO JS inline height (native sizing)", () => {
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	// Fresh reads after each write: TS keeps a property's literal
	// narrowing across the channel calls, so the assertions read
	// through new locals.
	window.setMessageInputValue("abc\ndef");
	const grownValue = input.value;
	if (grownValue !== "abc\ndef")
		throw new Error(
			`setMessageInputValue must set the value - got ${JSON.stringify(grownValue)}`,
		);
	const grownHeight = input.style.height;
	if (grownHeight !== "")
		throw new Error(
			`setMessageInputValue must NOT set the field's inline height (CSS field-sizing: content resizes the field natively) - got ${JSON.stringify(grownHeight)}`,
		);
	window.setMessageInputValue("");
	const clearedValue = input.value;
	if (clearedValue !== "")
		throw new Error(
			`setMessageInputValue("") must clear the value - got ${JSON.stringify(clearedValue)}`,
		);
	const clearedHeight = input.style.height;
	if (clearedHeight !== "")
		throw new Error(
			`an emptied field must carry NO JS inline height - got ${JSON.stringify(clearedHeight)}`,
		);
});

// --- plan 0150: native composer sizing (field-sizing: content) ----------
//
// The field's box is owned by CSS, not JS (chat.css): field-sizing:
// content grows/shrinks the field in exact line-box increments, the
// field's font-size/line-height are pinned, and the field's min-height
// and #send-btn's height are the SAME --composer-rest token, so the
// resting match is 0.0px by construction. JS never touches the field's
// height, and the old hidden measurement mirror (#composer-measure) is
// gone. happy-dom has no layout engine, so these tests assert the
// CONTRACT, not pixels: the write channel still sets/clears the value,
// no JS inline-height mutation of the field remains (programmatic or
// typing), the mirror DOM is gone, and the CSS declares the mechanism.

Deno.test("composer: the measurement mirror is gone from the DOM (#composer-measure removed)", () => {
	const measure = document.querySelector("#composer-measure");
	if (measure !== null)
		throw new Error(
			"FAIL: #composer-measure is still in the DOM (the native field-sizing mechanism needs no JS measurement mirror)",
		);
});

Deno.test("composer: a programmatic write through the write channel leaves NO JS inline height on the field (native sizing owns the box)", () => {
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	// Fresh reads after each write: TS keeps a property's literal
	// narrowing across the channel calls, so the assertions read
	// through new locals.
	window.setMessageInputValue("line1\nline2\nline3");
	const grownValue = input.value;
	if (grownValue !== "line1\nline2\nline3")
		throw new Error(
			`the write channel must set the value - got ${JSON.stringify(grownValue)}`,
		);
	const grownHeight = input.style.height;
	if (grownHeight !== "")
		throw new Error(
			`a programmatic write must NOT set the field's inline height (CSS field-sizing: content grows the field natively) - got ${JSON.stringify(grownHeight)}`,
		);
	window.setMessageInputValue("");
	const clearedValue = input.value;
	if (clearedValue !== "")
		throw new Error(
			`the write channel must clear the value - got ${JSON.stringify(clearedValue)}`,
		);
	const clearedHeight = input.style.height;
	if (clearedHeight !== "")
		throw new Error(
			`a programmatic clear must NOT leave a JS inline height on the field - got ${JSON.stringify(clearedHeight)}`,
		);
});

Deno.test("composer: typing (the input event) leaves NO JS inline height on the field (no JS sizer remains)", () => {
	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#message-input")
	);
	if (!input) throw new Error("harness: #message-input missing");
	input.value = "typed\nlines";
	input.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("input", { bubbles: true }))
		),
	);
	const height = input.style.height;
	if (height !== "")
		throw new Error(
			`the input event must NOT size the field via JS inline height (the native field-sizing reflows on its own) - got ${JSON.stringify(height)}`,
		);
});

/**
 * Extract one CSS rule block's declarations from a stylesheet's text.
 * @param {string} css
 * @param {string} selector
 * @returns {string | null}
 */
function cssRule(css, selector) {
	const m = css.match(new RegExp(`${selector}\\s*\\{([^}]*)\\}`));
	return m ? m[1] : null;
}

Deno.test("CSS: #message-input grows/shrinks natively (field-sizing: content with pinned line metrics; the 50vh scroll cap kept)", async () => {
	const css = await Deno.readTextFile(new URL("../chat.css", import.meta.url));
	const field = cssRule(css, "#message-input");
	if (field === null)
		throw new Error("chat.css: #message-input rule not found");
	if (!/field-sizing:\s*content/.test(field))
		throw new Error(
			"chat.css: #message-input must declare field-sizing: content (the native grow/shrink; no JS sizer)",
		);
	if (!/font-size:\s*13\.3333px/.test(field))
		throw new Error(
			"chat.css: #message-input must pin its font-size at 13.3333px (the UA form-control font made explicit, so the line box is deterministic instead of inheriting 16px)",
		);
	if (!/line-height:\s*var\(--composer-line\)/.test(field))
		throw new Error(
			"chat.css: #message-input must pin its line-height to the shared --composer-line token",
		);
	if (!/min-height:\s*var\(--composer-rest\)/.test(field))
		throw new Error(
			"chat.css: #message-input's min-height must be the shared --composer-rest token (the resting box, the send button's height)",
		);
	if (!/max-height:\s*50vh/.test(field))
		throw new Error(
			"chat.css: #message-input must keep its 50vh max-height cap",
		);
	if (!/overflow-y:\s*auto/.test(field))
		throw new Error(
			"chat.css: #message-input must keep overflow-y: auto (the field scrolls once past the cap)",
		);
	if (!/box-sizing:\s*border-box/.test(field))
		throw new Error(
			"chat.css: #message-input must stay border-box (the rest calc counts the 1px borders)",
		);
});

Deno.test("CSS: the field's min-height and #send-btn's height are the SAME shared token; the mirror rule is gone", async () => {
	const css = await Deno.readTextFile(new URL("../chat.css", import.meta.url));
	const composer = cssRule(css, "#composer");
	if (composer === null)
		throw new Error(
			"chat.css: #composer rule not found (it defines the shared sizing tokens)",
		);
	if (!/--composer-line:\s*15\.8px/.test(composer))
		throw new Error(
			"chat.css: --composer-line must pin the field's line box at 15.8px (the user-validated mockup value)",
		);
	const field = cssRule(css, "#message-input");
	const padM = field === null ? null : /padding:\s*([^;]+);/.exec(field);
	const vpadM = /--composer-vpad:\s*([^;]+);/.exec(composer);
	if (padM === null || vpadM === null)
		throw new Error(
			"chat.css: cannot find the vpad/padding pair (#message-input padding or --composer-vpad missing) - the 0.0px resting match needs both",
		);
	// The resting match (field min-height == #send-btn height, both
	// --composer-rest) is 0.0px ONLY when --composer-vpad equals the
	// field's vertical padding; pin that coupling, resolving the field's
	// --jd-sp-* token against base.css.
	const base = await Deno.readTextFile(new URL("../base.css", import.meta.url));
	/** @param {string} v */
	const toRem = (v) => {
		const t = v.trim();
		const tok = /^var\((--jd-sp-\w+)\)$/.exec(t);
		if (tok) {
			const def = new RegExp(`${tok[1]}:\\s*([\\d.]+)rem;`).exec(base);
			return def ? def[1] : null;
		}
		const lit = /^([\d.]+)rem$/.exec(t);
		return lit ? lit[1] : null;
	};
	const padRem = toRem(padM[1]);
	const vpadRem = toRem(vpadM[1]);
	if (padRem === null || vpadRem === null)
		throw new Error(
			`chat.css: cannot resolve the vpad/padding pair to rem (padding: ${padM[1]}, --composer-vpad: ${vpadM[1]})`,
		);
	if (padRem !== vpadRem)
		throw new Error(
			`chat.css: --composer-vpad (${vpadM[1]}) must equal #message-input's vertical padding (${padM[1]}) - otherwise the field and #send-btn rest at different heights`,
		);
	if (
		!/--composer-rest:\s*calc\(var\(--composer-line\) \+ var\(--composer-vpad\) \* 2 \+ 2px\)/.test(
			composer,
		)
	)
		throw new Error(
			"chat.css: --composer-rest must be calc(line + vpad*2 + 2px) (line box + both paddings + the field's 1px border, twice)",
		);
	const btn = cssRule(css, "#send-btn");
	if (btn === null) throw new Error("chat.css: #send-btn rule not found");
	if (!/height:\s*var\(--composer-rest\)/.test(btn))
		throw new Error(
			"chat.css: #send-btn's height must be the SAME --composer-rest token as #message-input's min-height (the resting match is 0.0px by construction)",
		);
	if (/#composer-measure/.test(css))
		throw new Error(
			"chat.css: the #composer-measure rule must be gone (the native mechanism has no mirror)",
		);
});
