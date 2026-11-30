/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * u11_error_guard_test.js — the U11 live-only generation error guard.
 *
 * A generation error that surfaces for a conversation that is NOT the open one
 * must not drop a red bubble into the open conversation. Instead it is
 * recorded (in-memory only, JD.state.conversationErrors) and shown on the
 * sidebar row for that conversation — with UNSEEN-DOT semantics: the sidebar
 * error status (raw text as a tooltip) is shown only while the conversation
 * has not yet been VIEWED.
 *
 * The lifecycle (the record value is `{ text, viewed }`):
 *  - record: appendConversationError (render_notices.js) ALWAYS records the
 *    raw text; if the conversation is the open one, the red bubble is ALSO
 *    rendered now and the record is marked viewed immediately (the user is
 *    looking at it — the sidebar stays clean).
 *  - render-on-open: showConversation (conversation.js) renders the recorded
 *    error via the normal appendError path after the sync re-render, marks it
 *    viewed (the sidebar error status CLEARS), and KEEPS the record — the
 *    error persists across navigation and re-renders on each open.
 *  - clear: the next edit operation IN that conversation (send/continue/
 *    branch/fork) or a sibling switch (navigateBranch) calls
 *    clearConversationError (render_notices.js) — which deletes the record,
 *    AND, when the conversation is the open one, removes the rendered error
 *    bubble(s) (`.conversation-error-bubble`) from the live DOM. No other
 *    stray bubble type is touched.
 *
 * Rendered error bubbles carry the dedicated `conversation-error-bubble`
 * class (appendError → appendStray's extraClass) so the clear is a REAL
 * visual clear, not just an in-memory one.
 *
 * These facets drive the REAL app (full classic-script eval against the
 * stubbed fetch, like connectivity_chip_dom_test.js) and assert on the DOM +
 * state the real code produces:
 *  A (not-open): an error for a non-open conversation records (viewed=false)
 *    and shows the sidebar error status + tooltip; no bubble.
 *  B (open): an error for the open conversation bubbles now, records
 *    (viewed=true), and leaves the sidebar CLEAN.
 *  C (render-on-open): opening a conversation with a record renders the
 *    bubble, marks it viewed (the sidebar error status CLEARS), and KEEPS
 *    the record.
 *  D (persists): the record survives navigate-away + re-open — the bubble
 *    re-renders on each open; opening/navigating never deletes the record.
 *  E (edit-op clear): the next edit operation in the conversation (driven
 *    through the real forkConversation entry point) clears the record, the
 *    rendered error bubble(s), and the sidebar — scoped to that conversation.
 *  F (DOM clear): clearConversationError removes the rendered error bubble
 *    from the live DOM while leaving other stray bubble types (the gray
 *    notice, the render diagnostic) untouched.
 *  G (re-show): a new error for a not-yet-viewed conversation (re)shows the
 *    sidebar error status (with the raw text as the tooltip).
 *  H (sibling switch): navigateBranch (the real entry point, driven against
 *    a seeded two-sibling tree) clears the record + rendered bubble +
 *    sidebar for the switched conversation, scoped to it.
 *  I (new chat, navigated away): a failed NEW chat (the real sendMessage
 *    entry point, sent from the new-conversation state — the stub's POST /
 *    mints an id and its in-stream ERROR line carries it) records
 *    (viewed=false) against the REAL minted id; the sidebar row shows the
 *    error status (precedence over the unseen dot) and NO bubble lands in
 *    the (different) open viewport.
 *  J (new chat, stay put): the same failed new chat, with the viewport
 *    still on the new view at error-line time, adopts the minted id into
 *    the viewport, bubbles the error there, and records viewed.
 *  K (new chat, render-on-open): opening the failed new chat (facet I's
 *    minted id) renders the recorded bubble, marks it viewed, and clears
 *    the sidebar error status.
 *
 * Facet A FAILS if the record branch is removed (appendConversationError
 * always records). Facet B FAILS if the record is not marked viewed for an
 * open conversation (or the bubble is not rendered). Facet C FAILS if
 * render-on-open deletes the record or if the sidebar status does not clear
 * on open. Facet D FAILS if navigation clears the record. Facet E FAILS if
 * the edit-op clear is missing (record, bubble, or sidebar). Facet F FAILS
 * if the clear does not remove the rendered bubble (or over-removes other
 * strays). Facet G FAILS if a new error does not (re)show the status.
 * Facet H FAILS if navigateBranch does not clear (or clears the wrong
 * conversation). Facet I FAILS if the record is not keyed to the minted id
 * (or is keyed to the empty captured id), if a bubble leaks into a
 * different open viewport, or if the sidebar row does not show the error
 * status over the unseen dot. Facet J FAILS if the minted id is not adopted
 * into the viewport or if the error does not bubble into the new view.
 * Facet K FAILS if the recorded error does not render on open or if the
 * sidebar status does not clear on open. No fallback is exercised: the
 * record branch is asserted on directly by A–K.
 *
 * Run: `deno task --cwd frontend test-one test/u11_error_guard_test.js`;
 * also part of `deno task --cwd frontend validate`.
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

const css = await Deno.readTextFile(new URL("../shell.css", import.meta.url));
document.head.innerHTML = `<style>${css}</style>`;

// --- The two conversations + their (raw) generation errors ---------------------

const CONVA = "convA";
const CONVB = "convB";
const CONV_A_ERROR = "Generation error: convA-boom";
const CONV_B_ERROR = "Generation error: convB-boom";

/** @returns {Array<JDConversationListItem>} the two stub conversations. */
function makeConversations() {
	return [
		{
			id: CONVA,
			title: "Alpha",
			kind: "chat",
			model_id: "m1",
			unseen: false,
			revision: 1,
			last_seen_revision: 0,
			updated_at: "2026-11-01T00:00:00Z",
		},
		{
			id: CONVB,
			title: "Beta",
			kind: "chat",
			model_id: "m1",
			unseen: false,
			revision: 1,
			last_seen_revision: 0,
			updated_at: "2026-11-01T00:00:00Z",
		},
	];
}
const conversations = makeConversations();

// --- New-chat minting (the POST / stub) ----------------------------------------

let mintCounter = 0;
/**
 * Facet I's minted id (facet K opens it). Null until facet I mints.
 * @type {string | null}
 */
let firstMintedId = null;
/**
 * The in-flight chat run the stub holds: it streams the U node immediately and
 * WITHHOLDS the terminal line (the error, or a stopped line) until the test
 * releases it — so the test can navigate the viewport in the gap, exactly like
 * a real user who moves away while the run is still in flight.
 * @type {{ id: string, controller: ReadableStreamDefaultController<Uint8Array> } | null}
 */
let heldError = null;
/**
 * Every /conversations/:id sync request's id portion, in order ("" for the
 * buggy GET /conversations/ that the pre-fix stopped arm would issue). The
 * STOP-path facets assert the sync hit the ADOPTED id, not the captured "".
 * @type {string[]}
 */
const syncRequests = [];

// --- The fetch stub (the backend the real app talks to) ------------------------

/**
 * @param {string | Request | URL} input
 * @param {RequestInit} [init]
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
	const method = init?.method ?? "GET";
	// No detail endpoint: the conversation sync 404s (graceful —
	// syncConversation returns false and shows a sync error; the U11
	// render-on-open block still runs after the try/catch, which is what facet
	// C asserts on). Also 404s the facet-E fork POST (the real forkConversation
	// entry point drives the operation-start clear, then hits the HTTP
	// rejection branch, which does NOT re-record — showError only), and the
	// facet-H debounced view PUT (neutralized by cancelViewFlush before it
	// can fire). Returned before the JSON path below.
	if (path.startsWith("/conversations/")) {
		const id = path.slice("/conversations/".length);
		syncRequests.push(id);
		// /conversations/:id/applications → the linked jobs (always empty here).
		if (id.endsWith("/applications")) {
			return Promise.resolve(
				new Response("[]", {
					status: 200,
					headers: { "Content-Type": "application/json" },
				}),
			);
		}
		// Detail endpoint: serve a valid (empty) detail for minted new-chat ids
		// so the STOP-path sync SUCCEEDS (no "Failed to sync" bubble, unseen
		// cleared). Keep 404 for the seeded CONVA/CONVB (the A–J facets rely on
		// that graceful-404 behavior).
		if (id.startsWith("conv-new-")) {
			/** @type {JDConversationDetail} */
			const detail = {
				id,
				model_id: "m1",
				selected_path_variants: [],
				messages: [],
				branch_viewed_child_variant: {},
				last_seen_revision: 1,
				updated_at: "2026-11-01T00:00:00Z",
				active_generation_seq: null,
				just_seen: [],
			};
			return Promise.resolve(
				new Response(JSON.stringify(detail), {
					status: 200,
					headers: { "Content-Type": "application/json" },
				}),
			);
		}
		return Promise.resolve(
			new Response("not found", {
				status: 404,
				headers: { "Content-Type": "text/plain" },
			}),
		);
	}
	// POST / — the chat endpoint. For a null conversation_id the backend
	// MINTS a new id; the stub does the same and streams the run: the U node
	// (committed before the provider call, relayed mid-run) arrives
	// immediately, and the ERROR line — carrying the minted conversation_id,
	// the only place it reaches the client for a new chat — is withheld for
	// releaseHeldError() (the test navigates the viewport in the gap).
	if (path === "/" && method === "POST") {
		mintCounter++;
		const minted = `conv-new-${mintCounter}`;
		conversations.push({
			id: minted,
			title: "New chat",
			kind: "chat",
			model_id: "m1",
			// The U node committed before the provider call bumped the
			// revision — the row is unseen until viewed (the blue dot).
			unseen: true,
			revision: 1,
			last_seen_revision: 0,
			updated_at: "2026-11-30T00:00:00Z",
		});
		const encoder = new TextEncoder();
		/** @type {JDWireMessage} the U node (the full persisted row). */
		const uNode = {
			id: `u_${minted}`,
			conversation_id: minted,
			role: "user",
			content: [{ type: "text", text: "hello" }],
			created_at: "2026-11-30T00:00:00Z",
			parent_message_id: null,
			variant: 1,
			branch_viewed_child_variant: 1,
			run_id: null,
			stop_reason: null,
			provisional: false,
			unseen: false,
		};
		const stream = new ReadableStream({
			/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
			start(controller) {
				controller.enqueue(
					encoder.encode(
						`${JSON.stringify({ type: "message", message: uNode, seq: 1 })}\n`,
					),
				);
				heldError = { id: minted, controller };
			},
		});
		return Promise.resolve(
			new Response(stream, {
				status: 200,
				headers: { "Content-Type": "application/x-ndjson" },
			}),
		);
	}
	/** @type {unknown} */
	let body;
	if (path === "/") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = conversations;
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
	} else if (path === "/user-background") {
		body = {
			content: "test background",
			derived_from_model: null,
			derived_at: null,
			draft: null,
		};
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

// Let init() (the app.js IIFE, started by the eval above) finish: the whole
// init resolves within a tick against the (immediately-resolving) fetch stub.
await new Promise((r) => setTimeout(r, 10));

// --- Helpers -------------------------------------------------------------------

/**
 * Set the open conversation (the #current-conversation-id input the guard and
 * the render-on-open path read). "" = none open.
 * @param {string} value
 */
function setOpenConversation(value) {
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!input) throw new Error("precondition: #current-conversation-id missing");
	input.value = value;
}

/**
 * @param {string} needle
 * @returns {boolean} whether any stray (data-msg-id="") bubble in #messages
 * contains the needle text.
 */
function bubbleContains(needle) {
	const bubbles = [...document.querySelectorAll('#messages [data-msg-id=""]')];
	return bubbles.some((el) => el.textContent.includes(needle));
}

/**
 * The sidebar row's status span for a conversation (throws if the row is
 * missing — the conversation list must have rendered).
 * @param {string} convId
 * @returns {HTMLElement}
 */
function statusOf(convId) {
	const li = /** @type {HTMLElement | null} */ (
		document.querySelector(`li[data-conv-id="${convId}"]`)
	);
	if (!li) throw new Error(`precondition: no sidebar row for ${convId}`);
	const status = /** @type {HTMLElement | null} */ (
		li.querySelector(".conv-status")
	);
	if (!status) {
		throw new Error(`precondition: no .conv-status in row for ${convId}`);
	}
	return status;
}

/** @param {string} convId */
function hasErrorStatus(convId) {
	return statusOf(convId).classList.contains("conv-status-error");
}

/**
 * Assert the live-only record for convId is exactly { text, viewed } (throws
 * on any mismatch, including the record being absent).
 * @param {string} convId
 * @param {string} text
 * @param {boolean} viewed
 */
function expectRecord(convId, text, viewed) {
	const rec = JD.state.conversationErrors[convId];
	if (!rec || rec.text !== text || rec.viewed !== viewed) {
		throw new Error(
			`FAIL: record for ${convId} mismatch (got ${JSON.stringify(rec)}, want ${JSON.stringify({ text, viewed })})`,
		);
	}
}

/** Assert there is no live-only record for convId. @param {string} convId */
function expectNoRecord(convId) {
	if (JD.state.conversationErrors[convId] !== undefined) {
		throw new Error(
			`FAIL: record for ${convId} should be absent (got ${JSON.stringify(JD.state.conversationErrors[convId])})`,
		);
	}
}

/**
 * Assert the live-only record for convId exists, its text contains the
 * needle, and its viewed flag matches (throws on any mismatch, including the
 * record being absent).
 * @param {string} convId
 * @param {string} needle
 * @param {boolean} viewed
 */
function expectRecordWith(convId, needle, viewed) {
	const rec = JD.state.conversationErrors[convId];
	if (
		rec === undefined ||
		!rec.text.includes(needle) ||
		rec.viewed !== viewed
	) {
		throw new Error(
			`FAIL: record for ${convId} mismatch (got ${JSON.stringify(rec)}, want text containing ${JSON.stringify(needle)}, viewed=${viewed})`,
		);
	}
}

/**
 * The held run's minted id (throws if no run is in flight). A function read
 * (not a narrowed module-level read — the stub's closure assigns heldError,
 * which defeats control-flow narrowing).
 * @returns {string}
 */
function heldErrorId() {
	if (!heldError) throw new Error("test: no held error line to read");
	return heldError.id;
}

/**
 * Release the held error line of the in-flight chat run: the stream's ERROR
 * line (carrying the minted conversation_id) is enqueued and the stream
 * closes.
 */
function releaseHeldError() {
	if (!heldError) throw new Error("test: no held error line to release");
	const { id, controller } = heldError;
	heldError = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				type: "error",
				error: `provider exploded: ${id}-boom`,
				conversation_id: id,
				seq: 2,
			})}\n`,
		),
	);
	controller.close();
}

/**
 * Release the held terminal of the in-flight chat run as a STOPPED line (an
 * explicit user Stop — the run ended at a resumable leaf): the stream's
 * `{type:"stopped", seq}` line is enqueued and the stream closes, so
 * readRunResponse throws a RunStoppedError and sendMessage's stopped arm runs.
 * @param {number} seq
 */
function releaseHeldStopped(seq) {
	if (!heldError) throw new Error("test: no held terminal line to release");
	const { controller } = heldError;
	heldError = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(`${JSON.stringify({ type: "stopped", seq })}\n`),
	);
	controller.close();
}

/**
 * One macrotask tick: drains every pending microtask chain (the stub's
 * immediately-resolving fetches and their follow-on state updates).
 * @returns {Promise<void>}
 */
function settle() {
	return new Promise((r) => setTimeout(r, 10));
}

// --- The tests -------------------------------------------------------------------

Deno.test("U11 A (not-open): an error for a non-open conversation is recorded (viewed=false) and shown on the sidebar, not bubbled", () => {
	// convB is open; the error belongs to convA (not open).
	setOpenConversation(CONVB);
	window.appendConversationError(CONVA, CONV_A_ERROR);

	// Recorded in shared state (the live-only record, not viewed yet).
	expectRecord(CONVA, CONV_A_ERROR, false);
	// The sidebar row shows the error status, with the raw text as a tooltip.
	const status = statusOf(CONVA);
	if (!status.classList.contains("conv-status-error")) {
		throw new Error(
			`FAIL: convA's sidebar row should show the error status (classes: ${status.className})`,
		);
	}
	if (status.title !== CONV_A_ERROR) {
		throw new Error(
			`FAIL: the tooltip carries the raw error text (got ${JSON.stringify(status.title)})`,
		);
	}
	// No bubble dropped into the (convB) open conversation.
	if (bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: a not-open conversation's error must not bubble into the open one",
		);
	}
});

Deno.test("U11 B (open): an error for the open conversation bubbles now, is recorded viewed, and leaves the sidebar clean", () => {
	// convB is open; the error belongs to convB (open) → render now AND record.
	setOpenConversation(CONVB);
	window.appendConversationError(CONVB, CONV_B_ERROR);

	// Rendered as a red bubble in the open conversation.
	if (!bubbleContains(CONV_B_ERROR)) {
		throw new Error("FAIL: an open conversation's error must bubble now");
	}
	// ALSO recorded — and marked viewed immediately (the user is looking at
	// it, so the sidebar stays clean: unseen-dot semantics).
	expectRecord(CONVB, CONV_B_ERROR, true);
	if (hasErrorStatus(CONVB)) {
		throw new Error(
			"FAIL: an error arriving while its conversation is the open one is viewed immediately — the sidebar must stay clean",
		);
	}
});

Deno.test("U11 C (render-on-open): opening a conversation with a record renders the bubble, marks it viewed (the sidebar error status clears), and KEEPS the record", async () => {
	// Precondition: facet A recorded convA's error (not viewed; never cleared).
	expectRecord(CONVA, CONV_A_ERROR, false);
	// Unselect (no conversation open), then open convA through the REAL path.
	setOpenConversation("");
	await window.showConversation(CONVA, "");

	// The recorded error was rendered as a bubble (the normal appendError path).
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: opening convA must render the recorded error as a bubble",
		);
	}
	// The record is KEPT (the error persists across navigation) and now
	// viewed (opening counts as viewed — unseen-dot semantics).
	expectRecord(CONVA, CONV_A_ERROR, true);
	// The sidebar error status CLEARED on open (the user is looking at it).
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: opening convA must clear its sidebar error status (unseen-dot semantics)",
		);
	}
});

Deno.test("U11 D (persists): the record survives navigate-away + re-open — the bubble re-renders on each open", async () => {
	// Preconditions: convA is open (facet C) with its record kept (viewed);
	// convB has its record from facet B (recorded while convB was open).
	expectRecord(CONVA, CONV_A_ERROR, true);
	expectRecord(CONVB, CONV_B_ERROR, true);

	// Navigate away (convA → convB): convB's recorded error — which happened
	// while convB was open — must re-render as a bubble on this open.
	await window.showConversation(CONVB, "");
	if (!bubbleContains(CONV_B_ERROR)) {
		throw new Error(
			"FAIL: re-opening convB must re-render its recorded error as a bubble (it persists across navigation)",
		);
	}
	// Opening convB did not delete convB's record.
	expectRecord(CONVB, CONV_B_ERROR, true);

	// Navigate back (convB → convA): convA's bubble re-renders on re-open, and
	// BOTH records still exist — navigation never clears.
	await window.showConversation(CONVA, "");
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: re-opening convA must re-render its recorded error as a bubble (it persists across navigation)",
		);
	}
	expectRecord(CONVA, CONV_A_ERROR, true);
	expectRecord(CONVB, CONV_B_ERROR, true);
});

Deno.test("U11 E (edit-op clear): the next edit operation in the conversation (real forkConversation) clears the record, the rendered bubble, and the sidebar", async () => {
	// Precondition: convA is open (facet D) with its record kept (viewed) and
	// its error rendered as a live bubble.
	expectRecord(CONVA, CONV_A_ERROR, true);
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error("precondition: convA's error bubble is not in the DOM");
	}
	// Drive the REAL fork entry point (an edit operation in convA). The
	// operation-start clear runs; the fork then 404s on the stub (HTTP
	// rejection — showError only, no re-record), so the cleared record stays
	// cleared.
	await window.forkConversation("u1");

	// The record for the operated-on conversation is gone.
	expectNoRecord(CONVA);
	// The rendered error bubble(s) are REMOVED from the live DOM (the clear is
	// a real visual clear, not just in-memory) — and no other stray carries
	// the error text.
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: the op-start clear must remove the rendered error bubble(s) from the live DOM",
		);
	}
	if (bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: the op-start clear must leave no rendered error bubble behind",
		);
	}
	// The sidebar error status disappeared.
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the next edit operation in convA must clear its sidebar error status",
		);
	}
	// The clear is scoped to the operated-on conversation: convB's record
	// survives.
	expectRecord(CONVB, CONV_B_ERROR, true);
});

Deno.test("U11 F (DOM clear): clearConversationError removes the rendered error bubble; other stray bubble types are untouched", () => {
	// Precondition: facet E cleared convA's record.
	expectNoRecord(CONVA);
	setOpenConversation(CONVA);

	// Seed the live DOM with three stray bubble types: the gray neutral
	// notice, a render diagnostic, and (via the public path) the red error.
	const gray = "U11-F gray notice";
	window.appendInfo(gray);
	window.appendTurnDiagnostic([["n1", 1]], new Error("diag-boom-F"));
	const err = "Generation error: convA-boom-F";
	window.appendConversationError(CONVA, err);

	// All three stray types are present; the error was recorded viewed (open).
	if (!bubbleContains(gray)) {
		throw new Error("precondition: the gray notice stray is missing");
	}
	const diag = /** @type {HTMLElement | null} */ (
		document.querySelector(".render-diagnostic")
	);
	if (!diag?.textContent.includes("diag-boom-F")) {
		throw new Error("precondition: the render-diagnostic stray is missing");
	}
	if (!bubbleContains(err)) {
		throw new Error("precondition: the error bubble is missing");
	}
	expectRecord(CONVA, err, true);

	// Clear through the public entry point.
	window.clearConversationError(CONVA);

	// The rendered error bubble is GONE (found by its dedicated class).
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: clearConversationError must remove the rendered error bubble(s) from the live DOM",
		);
	}
	if (bubbleContains(err)) {
		throw new Error(
			"FAIL: the cleared error text must not remain in any stray bubble",
		);
	}
	// The other stray types are UNTOUCHED.
	if (!bubbleContains(gray)) {
		throw new Error("FAIL: the gray notice stray must survive the clear");
	}
	if (document.querySelector(".render-diagnostic") === null) {
		throw new Error("FAIL: the render-diagnostic stray must survive the clear");
	}
	expectNoRecord(CONVA);
});

Deno.test("U11 G (re-show): a new error for a not-yet-viewed conversation (re)shows the sidebar error status", () => {
	// Precondition: facet F cleared convA's record.
	expectNoRecord(CONVA);
	// convA is not the open one anymore.
	setOpenConversation(CONVB);
	const err = "Generation error: convA-boom-G";
	window.appendConversationError(CONVA, err);

	// Recorded not-viewed (convA is not open) → the sidebar status shows again.
	expectRecord(CONVA, err, false);
	const status = statusOf(CONVA);
	if (!status.classList.contains("conv-status-error")) {
		throw new Error(
			`FAIL: a new error for a not-yet-viewed conversation must (re)show the sidebar error status (classes: ${status.className})`,
		);
	}
	if (status.title !== err) {
		throw new Error(
			`FAIL: the tooltip carries the raw error text (got ${JSON.stringify(status.title)})`,
		);
	}
	// Not open → no bubble.
	if (bubbleContains(err)) {
		throw new Error("FAIL: a not-open conversation's error must not bubble");
	}
});

Deno.test("U11 H (sibling switch): navigateBranch (the real entry point) clears the record, the rendered bubble, and the sidebar — scoped to the switched conversation", () => {
	// Seed a two-sibling assistant tree under user node u1. The sync 404s in
	// this harness, so messageById is empty — seeding is safe wholesale.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	/** @type {Message} */
	const u1 = {
		id: "u1",
		role: "user",
		content: [{ type: "text", text: "hi" }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	/** @type {Message} */
	const a1 = {
		id: "a1",
		role: "assistant",
		content: [{ type: "text", text: "answer one" }],
		run_id: "r_a1",
		stop_reason: "end_turn",
		variant: 1,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
	/** @type {Message} */
	const a2 = {
		id: "a2",
		role: "assistant",
		content: [{ type: "text", text: "answer two" }],
		run_id: "r_a2",
		stop_reason: "end_turn",
		variant: 2,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;
	JD.state.messageById.a2 = a2;
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1], ["a1", 1]);
	window.buildTree();

	// convA is the open conversation.
	setOpenConversation(CONVA);
	window.renderTree();

	// convA (open) has a recorded error rendered as a bubble; convB (not
	// open) has a fresh unviewed one (sidebar status shown) — the scoping
	// witness that must survive the switch.
	const errA = "Generation error: convA-boom-H";
	window.appendConversationError(CONVA, errA);
	const errB = "Generation error: convB-boom-H";
	window.appendConversationError(CONVB, errB);
	expectRecord(CONVA, errA, true);
	expectRecord(CONVB, errB, false);
	if (!bubbleContains(errA)) {
		throw new Error("precondition: convA's error bubble is not in the DOM");
	}
	if (!hasErrorStatus(CONVB)) {
		throw new Error("precondition: convB's unviewed error status is missing");
	}

	// Drive the REAL entry point: switch a1 → a2 (the next sibling).
	window.navigateBranch("a1", 1);

	// The switch actually happened (a2 is now the active leaf).
	const last = JD.state.activePath.at(-1);
	if (last?.[0] !== "a2" || last[1] !== 2) {
		throw new Error(
			`FAIL: navigateBranch did not switch to the sibling (activePath tail: ${JSON.stringify(last)})`,
		);
	}

	// Record + rendered bubble + sidebar all cleared for the switched conv.
	expectNoRecord(CONVA);
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: the sibling switch must remove the rendered error bubble(s) from the live DOM",
		);
	}
	if (bubbleContains(errA)) {
		throw new Error(
			"FAIL: the sibling switch must leave no rendered error bubble behind",
		);
	}
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sibling switch must clear the switched conversation's sidebar error status",
		);
	}

	// Scoped: convB's unviewed record + status survive the switch.
	expectRecord(CONVB, errB, false);
	if (statusOf(CONVB).title !== errB) {
		throw new Error(
			`FAIL: the sibling switch must not touch convB's sidebar status (got ${JSON.stringify(statusOf(CONVB).title)})`,
		);
	}

	// Neutralize the debounced view persist (500 ms PUT, which 404s on the
	// stub) so its stray error bubble cannot land mid-suite: navigateBranch is
	// fully synchronous, so every assertion above has already run.
	window.cancelViewFlush();
});

Deno.test("U11 I (new chat, navigated away): a failed NEW chat records (viewed=false) against the REAL minted id — sidebar error status, no bubble in the different open viewport", async () => {
	// The real new-conversation entry point: #current-conversation-id empty,
	// the tree reset, the request body's conversation_id null.
	window.createNewConversation();
	await settle();
	if (heldError !== null) {
		throw new Error("precondition: no run in flight before the send");
	}

	// Send from the new-conversation state through the REAL entry point. The
	// stub mints the id and streams the U node immediately, holding the
	// ERROR line.
	const sendPromise = window.sendMessage("hello new chat");
	await settle();
	const minted = heldErrorId(); // throws if the stub has not started the run
	firstMintedId = minted;

	// Navigate to a DIFFERENT conversation before the error line arrives —
	// the viewport at error-line processing time is not the new chat.
	await window.showConversation(CONVA, "");

	// Now the run fails.
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle(); // the finally's refetch chain (the sidebar row appears)

	// (a) The U11 record exists keyed to the REAL minted id (not the empty
	// captured id), not viewed (the user is not looking at the new chat).
	expectRecordWith(minted, `provider exploded: ${minted}-boom`, false);
	expectNoRecord("");

	// (b) NO bubble in the (CONVA) open viewport: the error text must not be
	// in the DOM (the old bug dropped it into the then-current view).
	if (bubbleContains(`${minted}-boom`)) {
		throw new Error(
			"FAIL: a failed new chat's error must not bubble into a different open viewport",
		);
	}

	// The sidebar row for the minted conversation shows the RECORD-ERROR
	// status — it takes precedence over the row's unseen (blue) dot.
	if (!hasErrorStatus(minted)) {
		throw new Error(
			`FAIL: the minted conversation's sidebar row must show the recorded-error status over the unseen dot (classes: ${statusOf(minted).className})`,
		);
	}
});

Deno.test("U11 J (new chat, stay put): a failed NEW chat adopts the minted id into the viewport, bubbles the error there, and records viewed", async () => {
	// The real new-conversation entry point again (facet I left CONVA open).
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("hello again");
	await settle();
	const minted = heldErrorId(); // throws if the stub has not started the run

	// STAY PUT: no navigation between the U node and the error line — the
	// new view is still the open viewport at error-line time.
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();

	// The catch arm ADOPTED the minted id into the viewport (the
	// success-path adoption's mirror).
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput.value !== minted) {
		throw new Error(
			`FAIL: the viewport must adopt the minted id (got ${JSON.stringify(convIdInput.value)}, want ${JSON.stringify(minted)})`,
		);
	}
	// (d) The error bubbled into the (adopted) new viewport…
	if (!bubbleContains(`${minted}-boom`)) {
		throw new Error(
			"FAIL: a failed new chat's error must bubble into the new conversation's viewport (the adopted one)",
		);
	}
	// …and the record exists, viewed (the user is looking at it).
	expectRecordWith(minted, `provider exploded: ${minted}-boom`, true);
	// Viewed → the sidebar error status is absent (the row's unseen dot shows
	// instead — the record no longer takes precedence).
	if (hasErrorStatus(minted)) {
		throw new Error(
			"FAIL: a viewed record must not show the sidebar error status",
		);
	}
});

Deno.test("U11 K (new chat, render-on-open): opening the failed NEW chat renders the recorded bubble, marks it viewed, and clears the sidebar error status", async () => {
	if (!firstMintedId) {
		throw new Error("precondition: facet I must have minted a conversation");
	}
	// The record is unviewed (facet I: the user had navigated away).
	expectRecordWith(
		firstMintedId,
		`provider exploded: ${firstMintedId}-boom`,
		false,
	);

	// Open the new conversation through the REAL path.
	await window.showConversation(firstMintedId, "");
	await settle();

	// (c) The recorded error rendered as a bubble…
	if (!bubbleContains(`${firstMintedId}-boom`)) {
		throw new Error(
			"FAIL: opening the failed new chat must render its recorded error as a bubble",
		);
	}
	// …viewed now (the sidebar error status CLEARS — unseen-dot semantics)…
	expectRecordWith(
		firstMintedId,
		`provider exploded: ${firstMintedId}-boom`,
		true,
	);
	if (hasErrorStatus(firstMintedId)) {
		throw new Error(
			"FAIL: opening the conversation must clear its sidebar error status",
		);
	}
});

// --- The STOP-path facets (eager adoption, stay put) -------------------------
// For a NEW chat the captured id is ""; the minted id only surfaces on the
// relayed U node (row.conversation_id). These facets drive the run far enough
// that the U node is relayed (so the eager adoption fires in onMessage) but the
// terminal line is still held, and assert the minted id was adopted into the
// viewport — the precondition for the Stop path working on a new chat.

Deno.test("U11 a (stay put): a NEW chat ADOPTS the minted id into the viewport as soon as the U node is relayed (before any terminal line)", async () => {
	window.createNewConversation();
	await settle();
	if (heldError !== null) {
		throw new Error("precondition: no run in flight before the send");
	}

	const sendPromise = window.sendMessage("stay put a");
	await settle(); // the U node is relayed → onMessage (eager adoption)
	const minted = heldErrorId(); // throws if the stub has not started the run

	// The minted id was adopted into the viewport (the input the Stop path
	// reads via openConversationId). RED before the fix: the input is still "".
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput.value !== minted) {
		throw new Error(
			`FAIL: the viewport must eagerly adopt the minted id on the U node (got ${JSON.stringify(convIdInput.value)}, want ${JSON.stringify(minted)})`,
		);
	}

	// Cleanup: resolve the run (the stopped arm) so the finally's state
	// teardown runs before the next facet.
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 b (stay put): a NEW chat shows the Stop button (the in-flight generation is keyed to the adopted id)", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("stay put b");
	await settle(); // the U node is relayed → onMessage (eager adoption)

	// The Stop button is visible and clickable: openConversationId() returns the
	// adopted (non-null) id and isConversationGenerating(adopted) is true (the
	// in-flight generation was remapped onto it). RED before the fix: the
	// button reads "Send" (open id is "" → null → not generating).
	const sendBtn = /** @type {HTMLButtonElement} */ (
		document.getElementById("send-btn")
	);
	if (sendBtn.innerText !== "Stop" || sendBtn.disabled !== false) {
		throw new Error(
			`FAIL: a new chat in flight must show an enabled Stop button (got text=${JSON.stringify(sendBtn.innerText)}, disabled=${sendBtn.disabled})`,
		);
	}

	// Cleanup.
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 c (stay put): stopping a NEW chat syncs the ADOPTED (minted) id, not the captured empty id", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("stay put c");
	await settle(); // the U node is relayed → onMessage (eager adoption)
	const minted = heldErrorId();
	const syncCountBefore = syncRequests.length;

	// Stop through the REAL entry point (the Stop button's handler): the
	// backend drops the generation, the stream's `stopped` line arrives (held
	// until releaseHeldStopped), and sendMessage's stopped arm syncs the
	// conversation.
	await window.stopGeneration(minted);
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();

	// The stopped arm's sync hit the ADOPTED (minted) id — not the captured ""
	// (which would issue a buggy GET /conversations/ and fail to sync). RED
	// before the fix: the syncs contain "" (the captured id), not the minted id.
	// Note: each sync pushes BOTH the detail id and the applications sub-fetch id
	// (e.g. "<id>" and "<id>/applications"), so assert membership, not at(-1).
	if (syncRequests.length <= syncCountBefore) {
		throw new Error(
			"FAIL: the stopped arm issued no /conversations/:id sync (the run's terminal did not reach the stopped arm)",
		);
	}
	if (!syncRequests.includes(minted)) {
		throw new Error(
			`FAIL: the stopped arm must sync the adopted minted id (syncs: ${JSON.stringify(syncRequests)}, want to include ${JSON.stringify(minted)})`,
		);
	}
});
