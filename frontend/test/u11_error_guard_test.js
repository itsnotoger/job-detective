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
 *  - record: showRunFailure (render_notices.js) ALWAYS records the
 *    raw text; if the conversation is the open one, the red bubble is ALSO
 *    rendered now and the record is marked viewed immediately (the user is
 *    looking at it — the sidebar stays clean).
 *  - render-on-open: showConversation (conversation.js) renders the recorded
 *    error via rerenderRunFailure after the sync re-render, marks it
 *    viewed (the sidebar error status CLEARS), and KEEPS the record — the
 *    error persists across navigation and re-renders on each open.
 *  - clear: the next edit operation IN that conversation (send/continue/
 *    branch/fork) or a sibling switch (navigateBranch) calls
 *    clearRunFailure (render_notices.js) - which HOLDS the rendered record
 *    bubble under the same grace mechanism as transients (it is NOT
 *    destroyed at the clear moment - a same-op failure re-emit wiggles the
 *    HELD bubble in place), and deletes the record + fades the bubble once
 *    the re-emission is ruled out (the op's response is a NON-2xx
 *    rejection, or the op's settle; a 2xx acceptance of a streaming run op
 *    does NOT arm - the relay can still fail later; navigateBranch arms
 *    immediately - no op follows). The sidebar follows the record's
 *    lifecycle. No other stray bubble type is touched.
 *
 * Rendered error bubbles carry the dedicated `conversation-error-bubble`
 * class (showRunFailure → appendStrayRegistered's extraClass) so the clear is a REAL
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
 *    rendered error bubble(s), and the sidebar - held at op start, faded
 *    after the grace window (the 404 response arms the clock) - scoped to
 *    that conversation.
 *  F (DOM clear): clearRunFailure HOLDS the rendered error bubble (grace,
 *    not destroyed - a same-op failure re-emit must find it) while leaving
 *    other stray bubble types (the gray notice, the render diagnostic)
 *    untouched; after the hold is armed the bubble fades and the record is
 *    deleted with it.
 *  G (re-show): a new error for a not-yet-viewed conversation (re)shows the
 *    sidebar error status (with the raw text as the tooltip).
 *  H (sibling switch): navigateBranch (the real entry point, driven against
 *    a seeded two-sibling tree) clears the record + rendered bubble +
 *    sidebar for the switched conversation - held at the switch, armed
 *    immediately (no op follows), faded after the grace window - scoped to
 *    it.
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
 * Facet A FAILS if the record branch is removed (showRunFailure
 * always records). Facet B FAILS if the record is not marked viewed for an
 * open conversation (or the bubble is not rendered). Facet C FAILS if
 * render-on-open deletes the record or if the sidebar status does not clear
 * on open. Facet D FAILS if navigation clears the record. Facet E FAILS if
 * the edit-op clear is missing (record, bubble, or sidebar) or if the record
 * bubble is DESTROYED at op start (the wiggle contract: a same-op
 * re-failure must find the held bubble). Facet F FAILS if the clear does not
 * HOLD the rendered bubble (or over-removes other strays). Facet G FAILS if
 * a new error does not (re)show the status. Facet H FAILS if navigateBranch
 * does not clear (or clears the wrong conversation, or destroys the record
 * bubble at the switch). Facet I FAILS if the record is not keyed to the minted id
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

// --- Facet L/M/N/P stub controls (plan 0147) -----------------------------------
// The new facets drive EXISTING-conversation sends, continues, branches, and a
// validation panel. The original stub only knew the new-chat POST / path, so it
// gains: (a) an existing-conversation send id override, (b) a 400 rejection for
// a send, (c) streaming continue/branch runs that hold their terminal line, and
// (d) a validate endpoint. All are one-shot / opt-in so the A–K + a–c facets are
// unaffected (they never set these).

/**
 * The next POST / send's conversation id override. When set to an existing id
 * (e.g. CONVA), the send behaves as an EXISTING-conversation send: the U node
 * and the held error line carry that id (so a failed run's RunFailedError is
 * keyed to it, not a minted id), and NO new-chat row is minted/pushed. When
 * null (default), the stub mints a fresh conv-new-N (the new-chat path).
 * One-shot (reset to null after use).
 * @type {string | null}
 */
let nextSendConvId = null;
/**
 * The next POST / send's HTTP status override (e.g. 400). When set, the stub
 * returns that status with nextSendBody (a non-stream rejection) instead of
 * streaming — exercising the !response.ok branch (a validation rejection).
 * One-shot (reset to null after use).
 * @type {number | null}
 */
let nextSendStatus = null;
/** @type {string | null} the body served when nextSendStatus is set. */
let nextSendBody = null;
/**
 * The in-flight continue run the stub holds: it streams a status line (which
 * triggers the in-progress ellipsis) immediately and WITHHOLDS the terminal
 * line until releaseHeldContinue (the test then makes the continue fail).
 * @type {ReadableStreamDefaultController<Uint8Array> | null}
 */
let heldContinue = null;
/**
 * The in-flight branch run the stub holds: it WITHHOLDS the terminal line
 * (no status/node — the branch is not adopted, it simply fails) until
 * releaseHeldBranch.
 * @type {ReadableStreamDefaultController<Uint8Array> | null}
 */
let heldBranch = null;
/**
 * The next POST / send's HANG mode. When true, the stub returns a streaming
 * response whose body never enqueues or closes (a stalled provider stream) —
 * jdFetch's streaming idle timer (REQUEST_TIMEOUT_SECS, read at call time)
 * fires a JDTimeoutError. One-shot (reset after use).
 * @type {boolean}
 */
let nextSendHang = false;
/**
 * The next POST / send's NETWORK-THROW mode. When set to a message, the stub
 * REJECTS the fetch with `new TypeError(msg)` (a network-level failure, e.g.
 * "Failed to fetch") — jdFetch's Promise.race rejects and the send's catch arm
 * records the raw throw. One-shot (reset to null after use).
 * @type {string | null}
 */
let nextSendThrowMsg = null;
/**
 * The next POST / send's LATE network-throw delay. When set (together with
 * nextSendThrowMsg), the stub's rejection fires after this many ms (a
 * setTimeout in the rejection path) instead of in a microtask: a transport
 * failure that arrives LATE, e.g. a backend that died and the socket only
 * learns about it after the fixed grace window has passed. One-shot (reset
 * to 0 after use).
 * @type {number}
 */
let nextSendThrowDelayMs = 0;
/**
 * The hung send stream's controller (stored for teardown so the abandoned
 * stream is closed rather than leaking). Set when nextSendHang fires.
 * @type {ReadableStreamDefaultController<Uint8Array> | null}
 */
let heldHang = null;
/**
 * The next /continue POST's NETWORK-THROW mode. When set to a message, the
 * stub REJECTS the fetch with `new TypeError(msg)` (a transport-level
 * failure, e.g. a dead backend) - the continue's catch arm records the raw
 * throw (no response ever arrives, so event (a) never fires). One-shot
 * (reset to null after use).
 * @type {string | null}
 */
let nextContinueThrowMsg = null;
/**
 * The next /continue POST's LATE network-throw delay (ms). When set together
 * with nextContinueThrowMsg, the rejection fires after this delay (the
 * socket only learns about the dead backend late) instead of in a
 * microtask. One-shot (reset to 0 after use).
 * @type {number}
 */
let nextContinueThrowDelayMs = 0;
/**
 * The next /branch POST's NETWORK-THROW mode. When set to a message, the
 * stub REJECTS the fetch with `new TypeError(msg)` (a transport-level
 * failure, e.g. a dead backend) - the branch's catch arm records the raw
 * throw (no response ever arrives, so event (a) never fires). One-shot
 * (reset to null after use).
 * @type {string | null}
 */
let nextBranchThrowMsg = null;
/**
 * The next /branch POST's LATE network-throw delay (ms). When set together
 * with nextBranchThrowMsg, the rejection fires after this delay (the socket
 * only learns about the dead backend late) instead of in a microtask.
 * One-shot (reset to 0 after use).
 * @type {number}
 */
let nextBranchThrowDelayMs = 0;

/**
 * The one-shot NDJSON line sequence the stub serves for
 * GET /conversations/:id/stream (the attachStream relay, the reload-resume
 * path): each entry is a full line including its trailing newline. The
 * /stream route consumes it (resets to null after one attach), so a facet
 * that does not set it gets an immediate empty (closed) stream. Set by the
 * facet, swept by resetSurfaces.
 * @type {string[] | null}
 */
let nextStreamLines = null;

// --- Issue A (send-nav facet) stub control -----------------------------------

/**
 * Mid-run detail override: the wire rows the stub serves for
 * GET /conversations/:id when that conversation's send has committed its U
 * node but the first real (assistant) message has not arrived yet — exactly
 * what production's detail returns mid-run. The U row carries run_id null
 * (the backend commits the U row before the provider call; the run identity
 * is learned only on the first assistant message), so the return navigation's
 * sync re-renders with NO run record — the send's provisional is client-only
 * DOM that the render-derived gate must re-derive from the client-initiation
 * bit. Ids not in the map keep their existing behavior (404 for seeded ids,
 * empty detail for minted ids). Set by the facet, swept by resetSurfaces.
 * @type {Record<string, JDWireMessage[]>}
 */
const midRunDetails = {};

/**
 * The committed U-node row the POST / stub streamed for the most recent send
 * (null before any send). The backend mints a fresh id per message row, so
 * the stub mints one per send (the `u_${convId}_${seq}` scheme) and records
 * the row here; the mid-run detail override serves exactly this row — the
 * same row the relay committed — so the return navigation's sync re-renders
 * the node the send actually committed (a colliding id would re-parent a
 * node onto itself — the corrupt shape the cycle guard must tolerate, which
 * a faithful stub must not produce).
 * @type {JDWireMessage | null}
 */
let lastSendUWire = null;

/** Per-send U-node id sequence (the backend's fresh-id-per-row analog). */
let uNodeSeq = 0;

/**
 * @returns {JDWireMessage | null} the row above (null before any send).
 */
function lastSendUWireRow() {
	return lastSendUWire;
}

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
		// POST /conversations/:id/continue → a streaming run: a status line
		// (the in-progress ellipsis) immediately, the terminal line held for
		// releaseHeldContinue. The continue's record is keyed to the captured
		// id, so the held error line's conversation_id is irrelevant here.
		if (id.endsWith("/continue") && method === "POST") {
			// A NETWORK-THROWING continue (XCD-continue): the fetch rejects
			// (a transport failure, no response) - the continue's catch arm
			// records the raw throw. nextContinueThrowDelayMs > 0 delays the
			// rejection (the failure arrives LATE, past the fixed grace
			// window).
			if (nextContinueThrowMsg !== null) {
				const m = nextContinueThrowMsg;
				const d = nextContinueThrowDelayMs;
				nextContinueThrowMsg = null;
				nextContinueThrowDelayMs = 0;
				if (d > 0) {
					return new Promise((_, reject) => {
						setTimeout(() => reject(new TypeError(m)), d);
					});
				}
				return Promise.reject(new TypeError(m));
			}
			const encoder = new TextEncoder();
			const stream = new ReadableStream({
				/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
				start(controller) {
					controller.enqueue(
						encoder.encode(`${JSON.stringify({ type: "status", seq: 1 })}\n`),
					);
					heldContinue = controller;
				},
			});
			return Promise.resolve(
				new Response(stream, {
					status: 200,
					headers: { "Content-Type": "application/x-ndjson" },
				}),
			);
		}
		// POST /conversations/:id/branch → a streaming run that holds its
		// terminal line for releaseHeldBranch (no status/node: the branch is
		// not adopted, it simply fails — the honest-label facet only needs the
		// catch arm's record).
		if (id.endsWith("/branch") && method === "POST") {
			// A NETWORK-THROWING branch (XCD-branch): the fetch rejects (a
			// transport failure, no response) - the branch's catch arm
			// records the raw throw. nextBranchThrowDelayMs > 0 delays the
			// rejection (the failure arrives LATE, past the fixed grace
			// window).
			if (nextBranchThrowMsg !== null) {
				const m = nextBranchThrowMsg;
				const d = nextBranchThrowDelayMs;
				nextBranchThrowMsg = null;
				nextBranchThrowDelayMs = 0;
				if (d > 0) {
					return new Promise((_, reject) => {
						setTimeout(() => reject(new TypeError(m)), d);
					});
				}
				return Promise.reject(new TypeError(m));
			}
			const stream = new ReadableStream({
				/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
				start(controller) {
					heldBranch = controller;
				},
			});
			return Promise.resolve(
				new Response(stream, {
					status: 200,
					headers: { "Content-Type": "application/x-ndjson" },
				}),
			);
		}
		// GET /conversations/:id/validate → the validation panel's payload
		// (always clean here — the panel renders, which is what the facets
		// assert on; the violations list is empty so no per-violation DOM).
		if (id.endsWith("/validate")) {
			return Promise.resolve(
				new Response(JSON.stringify({ violations: [] }), {
					status: 200,
					headers: { "Content-Type": "application/json" },
				}),
			);
		}
		// GET /conversations/:id/stream → the attachStream relay (the
		// reload-resume path): serves the one-shot NDJSON line sequence
		// (nextStreamLines) the facet set, then closes. Served BEFORE the
		// syncRequests push (a relay attach is not a sync).
		if (id.endsWith("/stream") && method === "GET") {
			const lines = nextStreamLines;
			nextStreamLines = null;
			const encoder = new TextEncoder();
			const stream = new ReadableStream({
				/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
				start(controller) {
					for (const line of lines ?? []) {
						controller.enqueue(encoder.encode(line));
					}
					controller.close();
				},
			});
			return Promise.resolve(
				new Response(stream, {
					status: 200,
					headers: { "Content-Type": "application/x-ndjson" },
				}),
			);
		}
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
		// Mid-run detail override (issue A, send-nav facet): the send committed
		// its U node before the provider call, so production's detail carries it
		// mid-run (run_id null — see midRunDetails). Serve it so the return
		// navigation's sync re-renders exactly like production; without it the
		// harness 404s the seeded ids and the return never re-renders.
		if (id in midRunDetails) {
			const rows = midRunDetails[id];
			/** @type {JDConversationDetail} */
			const detail = {
				id,
				model_id: "m1",
				selected_path_variants: rows.map((row) => [row.id, row.variant]),
				messages: rows,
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
		// A HANGING send (facet N timeout): the body never enqueues or closes —
		// a stalled provider stream that trips jdFetch's streaming idle timer.
		// The record is keyed to the captured id (the send body's
		// conversation_id), so no mint/row is involved here.
		if (nextSendHang) {
			nextSendHang = false;
			const stream = new ReadableStream({
				/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
				start(controller) {
					heldHang = controller; // never enqueue, never close
				},
			});
			return Promise.resolve(
				new Response(stream, {
					status: 200,
					headers: { "Content-Type": "application/x-ndjson" },
				}),
			);
		}
		// A NETWORK-THROWING send (facet N): the fetch rejects (a transport
		// failure) — jdFetch's Promise.race rejects and the send's catch arm
		// records the raw throw. nextSendThrowDelayMs > 0 delays the
		// rejection (facet NCD): the failure arrives LATE, past the fixed
		// grace window.
		if (nextSendThrowMsg !== null) {
			const m = nextSendThrowMsg;
			const d = nextSendThrowDelayMs;
			nextSendThrowMsg = null;
			nextSendThrowDelayMs = 0;
			if (d > 0) {
				return new Promise((_, reject) => {
					setTimeout(() => reject(new TypeError(m)), d);
				});
			}
			return Promise.reject(new TypeError(m));
		}
		// A send rejection (e.g. a 400 validation rejection) — a non-stream
		// response exercising the !response.ok branch.
		if (nextSendStatus !== null) {
			const s = nextSendStatus;
			const b = nextSendBody ?? "";
			nextSendStatus = null;
			nextSendBody = null;
			return Promise.resolve(
				new Response(b, {
					status: s,
					headers: { "Content-Type": "application/json" },
				}),
			);
		}
		// Existing-conversation send: reuse the captured id (no mint/row). The
		// U node and the held error line carry this id, so a failed run's
		// RunFailedError is keyed to the REAL conversation (not a minted id).
		const requested = nextSendConvId;
		nextSendConvId = null;
		const minted = requested !== null ? requested : `conv-new-${++mintCounter}`;
		if (requested === null) {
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
		}
		const encoder = new TextEncoder();
		// The U node is committed as a child of the send's parent leaf (the
		// request body's parent_id) — exactly what the backend does, so an
		// existing-conversation send lands the U node on the active branch and
		// its provisional ellipsis appears there (the send-nav sibling facet).
		let sentParentId = null;
		if (typeof init?.body === "string") {
			try {
				sentParentId = JSON.parse(init.body).parent_id ?? null;
			} catch {
				sentParentId = null;
			}
		}
		// The backend mints a fresh id per message row — the stub mirrors
		// that (a per-send seq), so one send's relayed node can never collide
		// with an earlier facet's row (a collision would re-parent a node
		// onto itself — the corrupt shape the cycle guard must tolerate,
		// which a faithful stub must not produce).
		/** @type {JDWireMessage} the U node (the full persisted row). */
		const uNode = {
			id: `u_${minted}_${++uNodeSeq}`,
			conversation_id: minted,
			role: "user",
			content: [{ type: "text", text: "hello" }],
			created_at: "2026-11-30T00:00:00Z",
			parent_message_id: sentParentId,
			variant: 1,
			branch_viewed_child_variant: 1,
			run_id: null,
			stop_reason: null,
			provisional: false,
			unseen: false,
		};
		lastSendUWire = uNode;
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

/**
 * The UNTYPED accessor for the NEW meaning-class API (plan 0147). The new
 * names (showRunFailure, showTransientError, showHint, clearRunFailure,
 * clearTransientSurfaces, rerenderRunFailure, registerTransientSurface) are
 * not yet in types/notices.d.ts (agent 2's file), so referencing them through
 * the typed `window` would hit a TYPECHECK wall before the tests could fail on
 * their genuine assertions. Routing through an `any` accessor keeps the red
 * phase lint/typecheck-clean: the new facets fail on a real TypeError (an
 * undefined name) or a genuine assertion — never a compile error.
 */
const w = /** @type {any} */ (window);

/**
 * Release the held terminal of the in-flight CONTINUE run as an ERROR line:
 * the stream's `{type:"error", error: detail}` line is enqueued and the stream
 * closes, so readRunResponse throws a RunFailedError(detail) and continueRun's
 * catch arm records it (keyed to the captured id, CONVA).
 * @param {string} detail the error line's detail (becomes the RunFailedError's
 * "run failed: <detail>" message body).
 */
function releaseHeldContinue(detail) {
	if (!heldContinue) throw new Error("test: no held continue line to release");
	const controller = heldContinue;
	heldContinue = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				type: "error",
				error: detail,
				conversation_id: CONVA,
				seq: 2,
			})}\n`,
		),
	);
	controller.close();
}

/**
 * Release the held terminal of the in-flight BRANCH run as an ERROR line (the
 * branch is not adopted — it simply fails): the stream's `{type:"error",
 * error: detail}` line is enqueued and the stream closes, so readRunResponse
 * throws a RunFailedError(detail) and branchMessage's catch arm records it
 * (keyed to the captured id, CONVA).
 * @param {string} detail the error line's detail.
 */
function releaseHeldBranch(detail) {
	if (!heldBranch) throw new Error("test: no held branch line to release");
	const controller = heldBranch;
	heldBranch = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				type: "error",
				error: detail,
				conversation_id: CONVA,
				seq: 2,
			})}\n`,
		),
	);
	controller.close();
}

/**
 * A longer macrotask wait (for the streaming idle-timer timeout facet, where
 * the JDTimeoutError fires after REQUEST_TIMEOUT_SECS, not on a microtask).
 * @param {number} ms
 * @returns {Promise<void>}
 */
function wait(ms) {
	return new Promise((r) => setTimeout(r, ms));
}

/**
 * Isolation reset for the plan-0147 facets: clear every U11 record, refresh
 * the sidebar, and reset the one-shot stub controls (so a facet's opt-in stub
 * mode cannot leak into the next). The seeded CONVA/CONVB rows and the minted
 * new-chat rows from I–K / a–c are left alone (they are the sidebar's
 * pre-existing rows; the new facets key on CONVA/CONVB).
 */
function resetSurfaces() {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}
	window.renderConversationList();
	// Clear the in-flight op/generation guards. A facet that throws mid-op in
	// the RED phase (e.g. M's step-3 continueRun, left in-flight because it
	// threw before releasing its held line) would otherwise leak
	// inflightOps[CONVA] and make the NEXT facet's sendMessage/continueRun/
	// branchMessage early-return at the inflight guard (conversation.js)
	// without ever reaching the fetch — surfacing as a spurious "no held line
	// to release". The leaked op's dangling stream is left open on purpose
	// (consistent with the null-without-close of heldError/Continue/Branch
	// below): never read to completion, it never settles, so it cannot
	// pollute the next facet's shared state.
	for (const k of Object.keys(JD.state.inflightOps)) {
		delete JD.state.inflightOps[k];
	}
	for (const k of Object.keys(JD.state.inflightGenerations)) {
		delete JD.state.inflightGenerations[k];
	}
	for (const k of Object.keys(JD.state.activeGenerationRun)) {
		delete JD.state.activeGenerationRun[k];
	}
	nextSendConvId = null;
	nextSendStatus = null;
	nextSendBody = null;
	nextSendHang = false;
	nextSendThrowMsg = null;
	nextSendThrowDelayMs = 0;
	nextContinueThrowMsg = null;
	nextContinueThrowDelayMs = 0;
	nextBranchThrowMsg = null;
	nextBranchThrowDelayMs = 0;
	for (const k of Object.keys(midRunDetails)) {
		delete midRunDetails[k];
	}
	uNodeSeq = 0;
	lastSendUWire = null;
	heldError = null;
	heldContinue = null;
	heldBranch = null;
	nextStreamLines = null;
	if (heldHang) {
		try {
			heldHang.close();
		} catch {
			// already closed/errored by the timeout — nothing to do
		}
		heldHang = null;
	}
}

// --- The tests -------------------------------------------------------------------

Deno.test("U11 A (not-open): an error for a non-open conversation is recorded (viewed=false) and shown on the sidebar, not bubbled", () => {
	// convB is open; the error belongs to convA (not open).
	setOpenConversation(CONVB);
	w.showRunFailure(CONVA, CONV_A_ERROR);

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
	w.showRunFailure(CONVB, CONV_B_ERROR);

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

	// The recorded error was rendered as a bubble (the rerenderRunFailure path).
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

Deno.test("U11 E (edit-op clear): the next edit operation in the conversation (real forkConversation) clears the record, the rendered bubble, and the sidebar - held at op start, faded after the grace window", async () => {
	// Precondition: convA is open (facet D) with its record kept (viewed) and
	// its error rendered as a live bubble.
	expectRecord(CONVA, CONV_A_ERROR, true);
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error("precondition: convA's error bubble is not in the DOM");
	}
	// Drive the REAL fork entry point (an edit operation in convA). The
	// operation-start clear HOLDS the record bubble (it is not destroyed - a
	// same-op failure re-emit would wiggle it in place); the fork then 404s
	// on the stub (its response arms the held clocks, event (a); HTTP
	// rejection - showError only, no re-record), so the held record fades
	// after the grace window and its record is deleted with it.
	await window.forkConversation("u1");

	// The record SURVIVES the op start (held, not destroyed) - the wiggle
	// contract: a same-op failure re-emit must find it.
	expectRecord(CONVA, CONV_A_ERROR, true);
	// The rendered RECORD error bubble (CONV_A_ERROR) is STILL in the live
	// DOM (held, not destroyed).
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: the op-start clear must HOLD the rendered record error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}
	// The sidebar error status stays clean (the record is viewed).
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: a viewed record must not show a sidebar error status",
		);
	}
	// The clear is scoped to the operated-on conversation: convB's record
	// survives.
	expectRecord(CONVB, CONV_B_ERROR, true);

	// The held record (and the held transient-errors from the facet-D opens)
	// fade after the grace window (the fork's 404 response armed the clocks,
	// event (a)); the record is deleted with its bubble. After grace the
	// live DOM carries no .conversation-error-bubble at all.
	await wait(500);
	expectNoRecord(CONVA);
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: after the grace window the op-start clear must leave no error bubble in the live DOM",
		);
	}
});

Deno.test("U11 F (DOM clear): clearRunFailure HOLDS the rendered error bubble (grace); other stray bubble types are untouched; after the grace window the bubble fades and the record is deleted with it", async () => {
	// Precondition: facet E cleared convA's record.
	expectNoRecord(CONVA);
	setOpenConversation(CONVA);

	// Seed the live DOM with three stray bubble types: the gray neutral
	// notice, a render diagnostic, and (via the public path) the red error.
	const gray = "U11-F gray notice";
	w.showHint(gray);
	window.appendTurnDiagnostic([["n1", 1]], new Error("diag-boom-F"));
	const err = "Generation error: convA-boom-F";
	w.showRunFailure(CONVA, err);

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

	// Clear through the public entry point: the record bubble is HELD, not
	// destroyed (a same-op failure re-emit must find it); the record
	// survives with it; the other stray types are untouched.
	w.clearRunFailure(CONVA);

	if (!bubbleContains(err)) {
		throw new Error(
			"FAIL: clearRunFailure must HOLD the rendered error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}
	expectRecord(CONVA, err, true);
	// The other stray types are UNTOUCHED.
	if (!bubbleContains(gray)) {
		throw new Error("FAIL: the gray notice stray must survive the clear");
	}
	if (document.querySelector(".render-diagnostic") === null) {
		throw new Error("FAIL: the render-diagnostic stray must survive the clear");
	}

	// The hold is armed when the re-emission is ruled out (here: directly,
	// as the op's settle would do - event (b)); the held record then fades
	// after the grace window, and its record is deleted with it (the state
	// follows the surface's lifecycle).
	w.armHoldExpiry(CONVA);
	await wait(500);
	if (bubbleContains(err)) {
		throw new Error(
			"FAIL: the held record bubble must fade after the grace window",
		);
	}
	expectNoRecord(CONVA);
	// The gray hint was never held by clearRunFailure (it is not a record);
	// it must still be here, untouched.
	if (!bubbleContains(gray)) {
		throw new Error(
			"FAIL: the gray notice stray must survive the record clear + grace",
		);
	}
	if (document.querySelector(".render-diagnostic") === null) {
		throw new Error(
			"FAIL: the render-diagnostic stray must survive the record clear + grace",
		);
	}
});

Deno.test("U11 G (re-show): a new error for a not-yet-viewed conversation (re)shows the sidebar error status", () => {
	// Precondition: facet F cleared convA's record.
	expectNoRecord(CONVA);
	// convA is not the open one anymore.
	setOpenConversation(CONVB);
	const err = "Generation error: convA-boom-G";
	w.showRunFailure(CONVA, err);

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

Deno.test("U11 H (sibling switch): navigateBranch (the real entry point) clears the record, the rendered bubble, and the sidebar - held at the switch, armed immediately, faded after the grace window - scoped to the switched conversation", async () => {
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
	w.showRunFailure(CONVA, errA);
	const errB = "Generation error: convB-boom-H";
	w.showRunFailure(CONVB, errB);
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

	// The switch HOLDS the record bubble (not destroyed) and the record
	// survives - the wiggle contract: a same-op failure re-emit must find it.
	expectRecord(CONVA, errA, true);
	if (!bubbleContains(errA)) {
		throw new Error(
			"FAIL: the sibling switch must HOLD the rendered record error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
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
	// stub) BEFORE the wait below, so its stray error bubble cannot land
	// mid-wait.
	window.cancelViewFlush();

	// navigateBranch arms the held clocks immediately (no op follows), so
	// after the grace window: the bubble is gone, the record deleted with it,
	// the sidebar status clean.
	await wait(500);
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: after the grace window the sibling switch must leave no error bubble in the live DOM",
		);
	}
	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sibling switch must clear the switched conversation's sidebar error status",
		);
	}
	// convB's unviewed status still shows after the grace window.
	if (statusOf(CONVB).title !== errB) {
		throw new Error(
			`FAIL: the sibling switch must not touch convB's sidebar status after the grace window (got ${JSON.stringify(statusOf(CONVB).title)})`,
		);
	}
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

// --- Plan 0147 (error-bubble unification) test-first facets ---------------------
// These facets are RED on current code (no unified framework exists yet) and
// GREEN-correct once agent 2 implements the meaning-class API. New API names
// are routed through the untyped `w` accessor (see its JSDoc above) so the red
// phase fails on a real TypeError / genuine assertion — never a compile error.

Deno.test("U11 L (clear triggers): an authoritative op start clears ALL transient surfaces + the record, then a fresh failure re-records", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	const hint = "U11-L hint";
	const transient = "U11-L transient";
	const runFail = "U11-L run failure";

	// Seed every transient surface type + a run-failure record. The 400
	// surface is a transient-error bubble carrying the in-bubble validation
	// action (the one-surface 400: the action lives INSIDE the bubble).
	w.showHint(hint);
	w.showTransientError(transient);
	w.showTransientError("U11-L 400", {
		label: "Show validation",
		title:
			"Inspect this conversation for violations (validate) and read their solutions",
		onclick: () => window.openValidation(),
	});
	await window.openValidation();
	w.showRunFailure(CONVA, runFail);

	// Precondition: every surface is present.
	if (!bubbleContains(hint))
		throw new Error("precondition: hint surface missing");
	if (!bubbleContains(transient))
		throw new Error("precondition: transient-error surface missing");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") ===
		null
	)
		throw new Error("precondition: the in-bubble validation action missing");
	if (!document.querySelector(".validation-panel"))
		throw new Error("precondition: validation panel missing");
	if (!bubbleContains(runFail))
		throw new Error("precondition: run-failure bubble missing");
	expectRecord(CONVA, runFail, true);

	// Trigger an op start (send). The op-start clear HOLDS the transient
	// surfaces (grace window, issue B) AND the record (run-failure) surface
	// (grace window, Inc 8). The 2xx acceptance does NOT arm the expiry
	// clocks (event-based grace, Inc 10 - the relay can still fail later and
	// must find the held surface to wiggle it), so the hold is armed only at
	// the op settle (the finally): the record PERSISTS through the op. The
	// BUBBLES, however, are gone already: the relayed U node's renderTree
	// wipes the stray bubbles (detached, still held in the registry).
	nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("U11-L trigger");
	await wait(500);
	if (bubbleContains(hint))
		throw new Error("FAIL: op start must clear the hint surface");
	if (bubbleContains(transient))
		throw new Error("FAIL: op start must clear the transient-error surface");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") !==
		null
	)
		throw new Error(
			"FAIL: op start must clear the in-bubble validation action",
		);
	if (document.querySelector(".validation-panel"))
		throw new Error("FAIL: op start must clear the validation panel");
	if (bubbleContains(runFail))
		throw new Error("FAIL: op start must clear the run-failure bubble");
	// The record PERSISTS mid-op (un-armed until the settle): the late relay
	// re-emit must still find it and wiggle its held bubble in place.
	expectRecord(CONVA, runFail, true);

	// Let the op run, then fail it: the fresh failure re-records (clear-then-
	// re-record intact).
	await settle();
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();
	expectRecordWith(CONVA, "provider exploded: convA-boom", true);
	if (!bubbleContains("provider exploded: convA-boom"))
		throw new Error("FAIL: the fresh failure must re-render its bubble");

	// The settle (the finally) armed the held surfaces' expiry clocks: wait
	// past the window and assert the NEWER cross-op re-record survived the
	// OLD record surface's expiry (the text guard - a held record surface
	// only deletes the record when its text still matches).
	await wait(500);
	if (bubbleContains(runFail))
		throw new Error("FAIL: the old run-failure bubble must not reappear");
	expectRecordWith(CONVA, "provider exploded: convA-boom", true);
});

Deno.test("U11 L2 (deleteMessage clears transients, keeps the record): a non-generation op-start clears the transients but KEEPS the run-failure record", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	// Seed a user leaf u1 (a deletable message).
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
	JD.state.messageById.u1 = u1;

	const transient = "U11-L2 transient";
	const hint = "U11-L2 hint";
	const runFail = "U11-L2 run failure";
	w.showTransientError(transient);
	w.showHint(hint);
	w.showRunFailure(CONVA, runFail);

	// Precondition: every surface is present.
	if (!bubbleContains(transient))
		throw new Error("precondition: transient-error surface missing");
	if (!bubbleContains(hint))
		throw new Error("precondition: hint surface missing");
	if (!bubbleContains(runFail))
		throw new Error("precondition: run-failure bubble missing");
	expectRecord(CONVA, runFail, true);

	// deleteMessage prompts via confirm (not stubbed in the harness) — stub it.
	window.confirm = () => true;
	await window.deleteMessage("u1");
	// The op-start clear HOLDS the transients (grace, issue B) — wait past the
	// window (grace + fade) before asserting they are gone.
	await wait(500);

	// The transients are cleared (deleteMessage is a transient-clear moment)...
	if (bubbleContains(transient))
		throw new Error(
			"FAIL: deleteMessage op start must clear the transient-error surface",
		);
	if (bubbleContains(hint))
		throw new Error("FAIL: deleteMessage op start must clear the hint surface");
	// ...but the run-failure record is KEPT (deleteMessage is NOT a record-clear
	// moment — only send/continue/branch/fork op-start + sibling switch clear it).
	expectRecord(CONVA, runFail, true);
	if (!bubbleContains(runFail))
		throw new Error(
			"FAIL: deleteMessage must KEEP the run-failure record + bubble",
		);
});

Deno.test("U11 M (the repro end-to-end): the 7-step validation repro — transients cleared at op start, the record persists across navigation, step 7 symmetric", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	// Seed a user leaf u1 so continueRun can address a run.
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
	JD.state.messageById.u1 = u1;
	// Seed the active path wholesale (the established pattern): the send's
	// parent is the active tail — u1, not a prior facet's residual leaf (a
	// residual leaf would re-parent the re-minted U node onto its own stale
	// row — the corrupt shape the cycle guard must throw on, which would mask
	// this facet's own arm).
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1]);

	// step1: send → release held `stopped` line (gray hint).
	nextSendConvId = CONVA;
	const p1 = window.sendMessage("M step1 send");
	await settle();
	releaseHeldStopped(2);
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a stopped run resolves false");
	await settle();
	if (!bubbleContains("Generation stopped"))
		throw new Error("FAIL: step1 — the stopped arm must show the gray hint");

	// step2: send again → 400 (red transient bubble carrying the in-bubble
	// validation action, no record).
	nextSendStatus = 400;
	nextSendBody = JSON.stringify({
		details: "childless U: no leaf to branch from",
	});
	const ok2 = await window.sendMessage("M step2 send");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	if (!bubbleContains("childless U"))
		throw new Error("FAIL: step2 — the 400 rejection must bubble");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") ===
		null
	)
		throw new Error(
			"FAIL: step2 — the 400 must carry the in-bubble validation action",
		);
	expectNoRecord(CONVA);

	// step3: Continue → op start HOLDS the transients (repro step 3, inverted)
	// and the ellipsis is present. The 2xx acceptance does NOT arm the expiry
	// clocks (event-based grace, Inc 10 - the relay can still fail later and
	// must find the held surface to wiggle it), so the held 400 bubble (with
	// its in-bubble action) PERSISTS mid-op (the known accepted side effect);
	// the op settle arms it.
	const p3 = window.continueRun("u1");
	await settle();
	if (!document.querySelector(".in-progress"))
		throw new Error(
			"FAIL: step3 — the continue must show the in-progress ellipsis",
		);
	// Mid-op: the held 400 bubble (with its in-bubble action) is STILL
	// present (un-armed until the settle).
	if (!bubbleContains("childless U"))
		throw new Error(
			"FAIL: step3 — the held 400 bubble must persist mid-op (un-armed)",
		);
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") ===
		null
	)
		throw new Error(
			"FAIL: step3 — the in-bubble validation action must persist mid-op",
		);

	// step4: release the held error line (RunFailedError → record + bubble).
	releaseHeldContinue("provider exploded: M-continue-boom");
	const ok3 = await p3;
	if (ok3 !== false) throw new Error("a failed continue resolves false");
	await settle();
	if (!bubbleContains("provider exploded: M-continue-boom"))
		throw new Error("FAIL: step4 — the failed continue must bubble");
	expectRecordWith(CONVA, "provider exploded: M-continue-boom", true);
	// The settle armed the held 400 surface's expiry clock: it fades out
	// after CLEAR_GRACE_MS (the known accepted side effect - the old bubble
	// stays visible during the run, fades right after the op resolves).
	await wait(500);
	if (bubbleContains("childless U"))
		throw new Error(
			"FAIL: step4 — the held 400 bubble must expire after settle + grace",
		);

	// step5: navigate to a sibling and back → ONLY the recorded bubble
	// re-renders (the cleared transient does not come back).
	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	if (!bubbleContains("provider exploded: M-continue-boom"))
		throw new Error(
			"FAIL: step5 — the recorded bubble must re-render on re-open",
		);
	if (bubbleContains("childless U"))
		throw new Error("FAIL: step5 — the cleared transient must NOT re-render");

	// step6: openValidation → panel.
	await window.openValidation();
	await settle();
	if (!document.querySelector(".validation-panel"))
		throw new Error("FAIL: step6 — the validation panel must open");

	// step7: Continue again → op start HOLDS the panel (repro step 7, now
	// symmetric). The 2xx acceptance does NOT arm the expiry clocks (Inc 10),
	// so the held panel PERSISTS mid-op; the op settle arms it and it is
	// cleared after settle + grace.
	const p7 = window.continueRun("u1");
	await settle();
	// Mid-op: the held panel is STILL present (un-armed until the settle).
	if (!document.querySelector(".validation-panel"))
		throw new Error(
			"FAIL: step7 — the held panel must persist mid-op (un-armed)",
		);
	releaseHeldContinue("M step7 held release");
	await p7;
	await settle();
	// The settle armed the held panel's expiry clock: it fades out after
	// CLEAR_GRACE_MS.
	await wait(500);
	if (document.querySelector(".validation-panel"))
		throw new Error("FAIL: step7 — op start must clear the validation panel");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") !==
		null
	)
		throw new Error(
			"FAIL: step7 — op start must clear the in-bubble validation action",
		);
});

Deno.test("U11 D3 (cycle guard): a cyclic parent chain in a relayed row must THROW — the raw cycle path is recorded and the path is not advanced", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	// Plant a DORMANT cycle: a detail whose single row is its own parent
	// (corrupt backend data — the real backend cannot mint a self-parent, but
	// the walk must terminate on ANY data). The mid-run detail override serves
	// it wholesale; the EMPTY selected path means the sync renders nothing, so
	// the cycle sits dormant in messageById until a walk reaches it.
	/** @type {JDWireMessage} */
	const selfParent = {
		id: "u_sp",
		conversation_id: CONVA,
		role: "assistant",
		content: [{ type: "text", text: "cycle" }],
		created_at: "2026-11-30T00:00:00Z",
		parent_message_id: "u_sp",
		variant: 1,
		branch_viewed_child_variant: 1,
		run_id: null,
		stop_reason: null,
		provisional: false,
		unseen: false,
	};
	midRunDetails[CONVA] = [selfParent];
	await window.showConversation(CONVA, "");
	await settle();
	if (JD.state.messageById.u_sp?.parent_id !== "u_sp") {
		throw new Error("precondition: the self-parent row was not planted");
	}
	// Seed the active path onto the cycle (the established wholesale-seed
	// pattern) — the send's parent is the active tail. The prior path is
	// saved for the teardown (the next facet must not inherit the cycle).
	const savedPath = /** @type {Array<[string, number]>} */ (
		JD.state.activePath.slice()
	);
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u_sp", 1]);

	// Send: the relayed U node is parented at the current leaf (u_sp), so the
	// placeRelayedRow parent walk reaches the self-parent. A silent break
	// (truncating the walk) would hide the corrupt data — the guard must
	// THROW the raw cycle path; the throw propagates to sendMessage's catch,
	// which records it as a run failure (the "Error: " prefix marks it as a
	// non-run error).
	const before = Object.keys(JD.state.messageById).length;
	nextSendConvId = CONVA;
	const p = window.sendMessage("D3 cycle send");
	await settle();
	// Assert the record BEFORE awaiting the send: a non-throwing walk leaves
	// the stream held and the send pending, so this fails fast (RED) instead
	// of hanging.
	expectRecordWith(
		CONVA,
		"Error: placeRelayedRow: revisit of node u_sp (walked: u_sp -> u_convA_1 -> u_sp) — a parent cycle in the message graph",
		true,
	);
	if (!bubbleContains("placeRelayedRow: revisit of node u_sp")) {
		throw new Error(
			"FAIL (D3): the raw cycle path must surface in the open conversation's bubble",
		);
	}
	const ok = await p;
	if (ok !== false) throw new Error("a thrown relay resolves false");
	await settle();
	// The node WAS stored (the store precedes the walk) ...
	const after = Object.keys(JD.state.messageById).length;
	if (after !== before + 1) {
		throw new Error(
			`FAIL (D3): the relayed U node was not stored (messageById ${before} -> ${after})`,
		);
	}
	// ... but the active path was NOT advanced (the throw precedes the path
	// update) and no ellipsis was derived (the throw precedes the render).
	const tail = JD.state.activePath.at(-1);
	if (tail?.[0] !== "u_sp") {
		throw new Error(
			"FAIL (D3): the active path moved — the throw must precede the path update",
		);
	}
	if (document.querySelector("#messages .in-progress") !== null) {
		throw new Error(
			"FAIL (D3): a thrown relay must not leave an in-progress ellipsis",
		);
	}
	// The held stream is dangling (the reader was abandoned at the throw) —
	// nothing to release (the established dangling-stream pattern); the next
	// test's resetSurfaces nulls the hold without closing it.
	delete midRunDetails[CONVA];
	// Teardown: remove the test-created rows (the planted self-parent and the
	// minted relay node the store-before-walk left behind) and restore the
	// active path — the next facet must not inherit the planted cycle (a
	// re-minted U node parented at a residual leaf would re-walk it).
	delete JD.state.messageById.u_sp;
	delete JD.state.messageById[`u_${CONVA}_1`];
	JD.state.activePath.length = 0;
	JD.state.activePath.push(...savedPath);
});

Deno.test("U11 N-send (honest label): a failed send's record starts with 'run failed:' and carries the raw detail — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	// Seed the send's parent leaf wholesale (the established pattern): the
	// send's parent is the active tail — u1, not a prior facet's residual
	// leaf (a residual leaf would re-parent the re-minted U node onto its own
	// stale row — the corrupt shape the cycle guard must throw on, which would
	// mask this facet's own failure line).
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
	JD.state.messageById.u1 = u1;
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1]);
	nextSendConvId = CONVA;
	const p = window.sendMessage("N send");
	await settle();
	releaseHeldError();
	const ok = await p;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the failed send must record for the captured conversation",
		);
	if (!rec.text.startsWith("run failed:")) {
		throw new Error(
			`FAIL: the honest send label must start with 'run failed:' (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (!rec.text.includes("provider exploded: convA-boom")) {
		throw new Error(
			`FAIL: the record must carry the raw provider detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing")) {
		throw new Error(
			`FAIL: the record must not carry the continue label (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-continue (honest label): a failed continue's record starts with 'Continue: run failed:' — never 'Error continuing run'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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
	JD.state.messageById.u1 = u1;

	const p = window.continueRun("u1");
	await settle();
	releaseHeldContinue("provider exploded: N-continue-boom");
	const ok = await p;
	if (ok !== false) throw new Error("a failed continue resolves false");
	await settle();
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the failed continue must record for the captured conversation",
		);
	if (!rec.text.startsWith("Continue: run failed:")) {
		throw new Error(
			`FAIL: the honest continue label must start with 'Continue: run failed:' (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (!rec.text.includes("provider exploded: N-continue-boom")) {
		throw new Error(
			`FAIL: the record must carry the raw provider detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing run")) {
		throw new Error(
			`FAIL: the retired 'Error continuing run' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-branch (honest label): a failed branch's record starts with 'Branch: run failed:' — never 'Failed to branch message'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;

	const p = window.branchMessage("a1");
	await settle();
	releaseHeldBranch("provider exploded: N-branch-boom");
	await p;
	await settle();
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the failed branch must record for the captured conversation",
		);
	if (!rec.text.startsWith("Branch: run failed:")) {
		throw new Error(
			`FAIL: the honest branch label must start with 'Branch: run failed:' (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (!rec.text.includes("provider exploded: N-branch-boom")) {
		throw new Error(
			`FAIL: the record must carry the raw provider detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Failed to branch message")) {
		throw new Error(
			`FAIL: the retired 'Failed to branch message' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-timeout (honest label): a timed-out send's record carries the raw 'timed out after' detail — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const orig = w.REQUEST_TIMEOUT_SECS;
	w.REQUEST_TIMEOUT_SECS = 0.05;
	nextSendConvId = CONVA;
	nextSendHang = true;
	const p = window.sendMessage("N timeout");
	await wait(150);
	const ok = await p;
	await settle();
	w.REQUEST_TIMEOUT_SECS = orig;
	if (ok !== false) throw new Error("a timed-out send resolves false");
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the timed-out send must record for the captured conversation",
		);
	if (!rec.text.includes("timed out after")) {
		throw new Error(
			`FAIL: the timeout record must carry the raw timeout detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing")) {
		throw new Error(
			`FAIL: the record must not carry the continue label (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-network (honest label): a network-throwing send's record carries the raw 'Error: Failed to fetch' — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	nextSendConvId = CONVA;
	nextSendThrowMsg = "Failed to fetch";
	const p = window.sendMessage("N network");
	await settle();
	const ok = await p;
	await settle();
	if (ok !== false) throw new Error("a network-throwing send resolves false");
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the network-throwing send must record for the captured conversation",
		);
	if (!rec.text.includes("Error: Failed to fetch")) {
		throw new Error(
			`FAIL: the network record must carry the raw throw (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing")) {
		throw new Error(
			`FAIL: the record must not carry the continue label (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 P1 (persistence by meaning): only a run-failure creates a record — transient + hint do not", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("P1 transient");
	w.showHint("P1 hint");
	if (Object.keys(JD.state.conversationErrors).length !== 0) {
		throw new Error(
			`FAIL: transient + hint must NOT create a record (got ${JSON.stringify(JD.state.conversationErrors)})`,
		);
	}
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: a transient + hint must NOT show the sidebar error status",
		);
	}
	w.showRunFailure(CONVA, "P1 run failure");
	if (JD.state.conversationErrors[CONVA] === undefined) {
		throw new Error("FAIL: a run-failure MUST create a record");
	}
});

Deno.test("U11 P2 (API contract): the old U11 names are removed from the public API", () => {
	resetSurfaces();
	const oldNames = [
		"appendError",
		"appendConversationError",
		"appendInfo",
		"recordConversationError",
		"clearConversationError",
	];
	for (const name of oldNames) {
		if (w[name] !== undefined) {
			throw new Error(
				`FAIL: the old name ${name} must be removed from the public API in the unified framework`,
			);
		}
	}
});

Deno.test("U11 P3 (identity-based clearing): the registry is the sole clear source — an unregistered raw bubble survives clearRunFailure + clearTransientSurfaces", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("P3 transient");
	w.showRunFailure(CONVA, "P3 run failure");

	// Append a RAW unregistered bubble (simulating a bypass of the registry).
	const messagesEl = /** @type {HTMLElement | null} */ (
		document.getElementById("messages")
	);
	if (!messagesEl) throw new Error("precondition: #messages missing");
	const raw = document.createElement("div");
	raw.className = "message assistant conversation-error-bubble";
	raw.setAttribute("data-msg-id", "");
	raw.textContent = "P3 raw unregistered";
	messagesEl.appendChild(raw);

	w.clearRunFailure(CONVA);
	w.clearTransientSurfaces(CONVA);

	// Event-based grace: the hold is armed but NOT ticking until the
	// re-emission is ruled out - simulate the op settling here (event (b)),
	// which arms the hold expiry clocks. The held registered transient AND
	// the held record (run-failure, held by clearRunFailure - Inc 8) then
	// fade after the grace + fade window; the record is deleted with its
	// bubble. Wait past the grace window before asserting they are gone.
	w.clearInflightGuard(CONVA);
	await wait(500);
	if (bubbleContains("P3 transient"))
		throw new Error(
			"FAIL: clearTransientSurfaces must remove the registered transient",
		);
	if (bubbleContains("P3 run failure"))
		throw new Error(
			"FAIL: clearRunFailure must remove the registered run-failure bubble",
		);
	expectNoRecord(CONVA);
	if (!bubbleContains("P3 raw unregistered")) {
		throw new Error(
			"FAIL: an unregistered raw bubble must SURVIVE the identity-based clears (clearing must not be class-based)",
		);
	}
});

Deno.test("U11 lock-in 1 (wiggle preserved): a repeated identical transient error wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("LW transient");
	w.showTransientError("LW transient");
	const matches = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === "LW transient");
	if (matches.length !== 1) {
		throw new Error(
			`FAIL: a repeated identical transient must yield exactly one bubble (got ${matches.length})`,
		);
	}
	if (!matches[0].classList.contains("shake-once")) {
		throw new Error(
			"FAIL: the duplicate transient must re-trigger shake-once on the existing bubble",
		);
	}
});

Deno.test("U11 lock-in 2 (wiggle preserved): a repeated identical hint wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showHint("LW hint");
	w.showHint("LW hint");
	const matches = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === "LW hint");
	if (matches.length !== 1) {
		throw new Error(
			`FAIL: a repeated identical hint must yield exactly one bubble (got ${matches.length})`,
		);
	}
	if (!matches[0].classList.contains("shake-once")) {
		throw new Error(
			"FAIL: the duplicate hint must re-trigger shake-once on the existing bubble",
		);
	}
});

Deno.test("U11 lock-in 3 (wiggle preserved): a repeated identical validation error wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("LW validation error");
	w.showTransientError("LW validation error");
	const matches = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === "LW validation error");
	if (matches.length !== 1) {
		throw new Error(
			`FAIL: a repeated identical validation error must yield exactly one bubble (got ${matches.length})`,
		);
	}
	if (!matches[0].classList.contains("shake-once")) {
		throw new Error(
			"FAIL: the duplicate validation error must re-trigger shake-once on the existing bubble",
		);
	}
});

Deno.test("U11 Q1 (grace, issue B): the same failure across two ops wiggles the HELD bubble — no clear→reappear flash", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "Q1 same failure";

	// op1: a 400 send → a red transient (no record).
	nextSendStatus = 400;
	nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("Q1 op1");
	if (ok1 !== false) throw new Error("a 400 send resolves false");
	await settle();
	const matches1 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.includes(needle));
	if (matches1.length !== 1)
		throw new Error(
			`precondition: exactly one op1 transient expected (got ${matches1.length})`,
		);
	const X = matches1[0];
	if (!X.isConnected)
		throw new Error("precondition: the op1 transient is not in the DOM");

	// op2: the SAME 400 → op start HOLDS X (no immediate removal), and the
	// same-text re-show wiggles the held element in place — no clear→reappear.
	nextSendStatus = 400;
	nextSendBody = JSON.stringify({ details: needle });
	const ok2 = await window.sendMessage("Q1 op2");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	const matches2 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.includes(needle));
	if (matches2.length !== 1)
		throw new Error(
			`FAIL: the repeated failure must keep exactly one transient (got ${matches2.length})`,
		);
	if (matches2[0] !== X)
		throw new Error(
			"FAIL: the repeated failure must reuse the HELD element — a fresh element means the clear→reappear flash (issue B)",
		);
	if (!X.isConnected)
		throw new Error(
			"FAIL: the held element must still be in the DOM after the wiggle",
		);
	if (!X.classList.contains("shake-once"))
		throw new Error(
			"FAIL: the repeated failure must re-trigger shake-once on the held element",
		);
});

Deno.test("U11 Q2 (grace expiry): a held transient fades out after CLEAR_GRACE_MS + fade — element and registry clean", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const T = "Q2 grace transient";
	w.showTransientError(T);
	const matches0 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches0.length !== 1)
		throw new Error(
			`precondition: exactly one T bubble (got ${matches0.length})`,
		);
	const X = matches0[0];

	// clearTransientSurfaces HOLDS the transient (no immediate removal;
	// armed but NOT ticking).
	w.clearTransientSurfaces(CONVA);
	if (!X.isConnected)
		throw new Error(
			"FAIL: a held transient must stay in the DOM within the grace window",
		);

	// The op's first response arrives (event (a)): the hold expiry clock
	// arms. A same-text re-show before the clock fires wiggles the held
	// element (un-holding it and releasing the clock) instead of appending
	// a duplicate.
	w.armHoldExpiry(CONVA);
	w.showTransientError(T);
	const wiggleCount = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T).length;
	if (wiggleCount !== 1)
		throw new Error(
			`FAIL: the registry must still list the held transient within grace (a same-text re-show must wiggle, not append — got ${wiggleCount} bubbles)`,
		);
	if (!X.classList.contains("shake-once"))
		throw new Error(
			"FAIL: the wiggle must re-trigger shake-once on the held element",
		);
	if (!X.isConnected)
		throw new Error("FAIL: the wiggle must target the held element");

	// Re-hold (a second op start) → the element stays in the DOM again
	// (armed but not ticking); the op settles (event (b)), then it fades on
	// its own clock.
	w.clearTransientSurfaces(CONVA);
	if (!X.isConnected)
		throw new Error("FAIL: the re-hold must keep the element in the DOM");
	w.armHoldExpiry(CONVA);
	await wait(500);
	if (X.isConnected)
		throw new Error(
			"FAIL: the expired held transient must be removed from the DOM after grace + fade",
		);

	// After expiry the registry is clean: a re-show appends fresh (does not
	// reuse the expired element).
	w.showTransientError(T);
	const matches1 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches1.length !== 1)
		throw new Error(
			`FAIL: exactly one fresh T bubble after expiry (got ${matches1.length})`,
		);
	if (matches1[0] === X)
		throw new Error(
			"FAIL: the registry must be clean after expiry — re-show must not reuse the expired element",
		);
});

Deno.test("U11 Q3 (grace scoping): a different failure appends fresh; the held T fades on its own clock", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const T = "Q3 held transient";
	const T2 = "Q3 fresh failure";
	w.showTransientError(T);
	const matches0 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches0.length !== 1)
		throw new Error(
			`precondition: exactly one T bubble (got ${matches0.length})`,
		);
	const X = matches0[0];

	// Hold T (armed but not ticking), the op's first response arrives
	// (event (a): the clock arms), then a DIFFERENT failure is re-emitted
	// (appends fresh; does not evict T).
	w.clearTransientSurfaces(CONVA);
	w.armHoldExpiry(CONVA);
	w.showTransientError(T2);
	const t2s = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T2);
	if (t2s.length !== 1) throw new Error("FAIL: exactly one T2 bubble expected");
	const Y = t2s[0];
	if (!X.isConnected)
		throw new Error(
			"FAIL: a different failure must not evict the held T before its own grace",
		);

	// T fades on its own clock; the never-held fresh Y persists.
	await wait(500);
	if (X.isConnected)
		throw new Error("FAIL: T must fade on its own clock after grace + fade");
	if (!Y.isConnected)
		throw new Error("FAIL: a never-held fresh surface must persist");
});

Deno.test("U11 Q4 (grace precedence): the owner's removal of a held surface is immediate — no fade", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showInflightGuard(CONVA);
	const guard = document.querySelector(".inflight-guard-bubble");
	if (!guard)
		throw new Error("precondition: the inflight guard bubble is missing");

	// clearTransientSurfaces HOLDS the guard (it is a registered non-record
	// surface).
	w.clearTransientSurfaces(CONVA);
	if (!guard.isConnected)
		throw new Error(
			"precondition: the held guard must stay in the DOM within grace",
		);

	// The owner's own removal (clearInflightGuard) takes precedence — immediate,
	// no grace, no fade.
	w.clearInflightGuard(CONVA);
	if (guard.isConnected)
		throw new Error(
			"FAIL: the owner's removal must be immediate (no grace, no fade)",
		);
});

Deno.test("U11 send-nav (issue A): navigating away from an in-flight send and back re-derives the in-progress ellipsis — the send learns no run record before the first real message", async () => {
	resetSurfaces();

	// --- Part 1: an existing-conversation send --------------------------------
	setOpenConversation(CONVA);
	// Wholesale seed (the sync 404s in this harness): an empty tree, so the
	// send's relayed U node lands on the current branch and its provisional
	// ellipsis appears on the relay.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	JD.state.activePath.length = 0;
	JD.state.bvcv = {};
	window.buildTree();

	nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("send nav");
	await settle();
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight send's ellipsis is not in the DOM",
		);
	}

	// The mid-run detail: the send's committed U node (run_id null — the run
	// identity is learned only on the first assistant message), served on the
	// return navigation's sync — exactly the row the stub streamed (the
	// backend mints a fresh id per message row), so the sync re-renders the
	// node the relay committed.
	const uWire = lastSendUWireRow();
	if (uWire === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	midRunDetails[CONVA] = [uWire];
	// The poll's anchor_node: the send's committed U node (uWire) IS the
	// anchor. The identity gate re-derives the ellipsis from it on the return
	// navigation - the send learns no run record before the first real
	// message, so the gate is the !record identity path (tail.id === anchor).
	JD.state.activeGenerationAnchor[CONVA] = uWire.id;

	// Navigate AWAY before the first real message (the held stream guarantees
	// none arrives), then BACK — the return's sync re-renders the committed U
	// node, and the render-derived gate must re-derive the ellipsis.
	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();

	// THE ASSERTION (issue A): the in-progress ellipsis is back.
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"FAIL (issue A): the in-flight send's in-progress ellipsis is lost on navigate-away + back — the send learned no run record before the first real message (the U row's run_id is NULL), so the render-derived gate must re-derive the provisional from reload-surviving data (the path ending at the send's anchor U + the server's active-generation set)",
		);
	}

	// Teardown: settle the held run as an explicit stop (the stopped arm's
	// sync re-renders while the bit is still set, then the op's finally clears
	// the bit + the ellipsis).
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
	delete midRunDetails[CONVA];
	delete JD.state.activeGenerationAnchor[CONVA];

	// --- Part 2: a new-chat send (the inflight bit remapped "" → minted) ------
	window.createNewConversation();
	await settle();
	const sendPromise2 = window.sendMessage("send nav new chat");
	await settle();
	const minted = heldErrorId(); // throws if the stub has not started the run
	// The U node's relay already ADOPTED the minted id into the viewport (the
	// inflight bit remapped from the captured "" to it); the mid-run detail
	// now serves the committed U node for that id — exactly the row the stub
	// streamed (the backend mints a fresh id per message row), so the sync
	// re-renders the node the relay committed.
	const uWire2 = lastSendUWireRow();
	if (uWire2 === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	midRunDetails[minted] = [uWire2];
	// The poll's anchor_node for the new-chat send: the committed U node
	// (uWire2) IS the anchor. The identity gate re-derives the ellipsis from
	// it on the return navigation - the send learns no run record before the
	// first real message, so the gate is the !record identity path.
	JD.state.activeGenerationAnchor[minted] = uWire2.id;
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight new-chat send's ellipsis is not in the DOM",
		);
	}

	// Navigate away (CONVA's detail still 404s in this harness — the DOM wipe
	// is what matters) and back to the minted conversation.
	await window.showConversation(CONVA, "");
	await settle();
	await window.showConversation(minted, "");
	await settle();

	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"FAIL (issue A, new chat): the in-flight new-chat send's in-progress ellipsis is lost on navigate-away + back — the send learned no run record before the first real message (the U row's run_id is NULL), so the render-derived gate must re-derive the provisional from reload-surviving data (the path ending at the send's anchor U + the server's active-generation set)",
		);
	}

	releaseHeldStopped(2);
	const ok2 = await sendPromise2;
	if (ok2 !== false) throw new Error("a stopped run resolves false");
	await settle();
	delete midRunDetails[minted];
	delete JD.state.activeGenerationAnchor[minted];
});

Deno.test("U11 D1 (send-nav sibling): the provisional ellipsis does NOT follow navigation into a sibling branch — it stays anchored to the send's own branch tail", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	// Seed a two-sibling assistant tree under user node u1 (the sync 404s in
	// this harness, so messageById is seeded wholesale). The active path is
	// u1 → a1; the send will commit its U node under a1 (the active leaf).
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
	window.renderTree();

	// Send: the U node commits under a1 (the active leaf) and its provisional
	// ellipsis appears there — the send learns no run record before the first
	// real message, so its provisional is client-only DOM.
	nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("D1 send");
	await settle();
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight send's ellipsis is not on the send branch",
		);
	}

	// Navigate to the sibling (a1 → a2). The render-derived gate must NOT
	// re-derive the send's provisional on the sibling's tail — the ellipsis
	// position is a pure function of the send's OWN branch tail (its U node),
	// not the currently-viewed branch.
	window.navigateBranch("a1", 1);
	const last = JD.state.activePath.at(-1);
	if (last?.[0] !== "a2" || last[1] !== 2) {
		throw new Error(
			`precondition: navigateBranch did not switch to the sibling (activePath tail: ${JSON.stringify(last)})`,
		);
	}
	if (document.querySelector("#messages .in-progress") !== null) {
		throw new Error(
			"FAIL (D1): the provisional ellipsis FOLLOWED navigation into the sibling branch — the send's provisional is a pure function of the send's own branch tail (its U node), so a render on the sibling must not re-derive it there",
		);
	}

	// Neutralize the debounced view persist (navigateBranch is fully
	// synchronous — the assertions above have all run), then settle the held
	// run as an explicit stop (the op's finally clears the bits + ellipsis).
	window.cancelViewFlush();
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 D2 (repeated 400): one error bubble with one in-bubble action — element identity stable across repeated 400s, the wiggle re-triggers shake-once on the same element", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "D2 childless U";

	/** @type {HTMLElement | null} op1's bubble — the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on op1's bubble. */
	let shakeAdds = 0;

	/**
	 * Assert exactly one error bubble FOR THIS FAILURE (scoped on the needle
		— unrelated residue from earlier facets may share #messages)
	 * containing exactly one in-bubble action; when op1's bubble is set,
	 * check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubbleOneAction = (stage) => {
		const bubbles = [
			...document.querySelectorAll("#messages .conversation-error-bubble"),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (D2 ${stage}): expected exactly ONE error bubble for the 400 (count=${bubbles.length})`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		const btns = b.querySelectorAll(".error-action-btn");
		if (btns.length !== 1) {
			throw new Error(
				`FAIL (D2 ${stage}): the bubble must contain exactly ONE in-bubble action (count=${btns.length})`,
			);
		}
		if (!btns[0].textContent?.includes("Show validation")) {
			throw new Error(
				`FAIL (D2 ${stage}): the in-bubble action must be the "Show validation" slot`,
			);
		}
		if (stage !== "op1" && b !== bubble1) {
			throw new Error(
				`FAIL (D2 ${stage}): the bubble element CHANGED identity — the same-text re-issue must wiggle the SAME held element, not re-create one`,
			);
		}
		return b;
	};

	// op1: a 400 → exactly one error bubble, exactly one in-bubble action.
	nextSendStatus = 400;
	nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("D2 op1");
	if (ok1 !== false) throw new Error("a 400 send resolves false");
	await settle();
	if (!bubbleContains(needle))
		throw new Error("precondition: op1's 400 must bubble");
	bubble1 = assertOneBubbleOneAction("op1");
	// Spy on op1's bubble's classList.add to count shake-once re-triggers
	// (the wiggle's classList.add("shake-once")).
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) if (t === "shake-once") shakeAdds++;
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// op2: the SAME 400. The op-start clear HOLDS the bubble (the in-bubble
	// action included); the same-text re-issue must WIGGLE the held element —
	// un-holding it (so it survives this and future clears) and re-triggering
	// shake-once — instead of letting it fade out at expiry.
	nextSendStatus = 400;
	nextSendBody = JSON.stringify({ details: needle });
	const ok2 = await window.sendMessage("D2 op2");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	await wait(500); // past the 200ms grace + 200ms fade
	if (!bubbleContains(needle))
		throw new Error(
			"FAIL (D2 op2): the repeated 400's error bubble is gone — it must be wiggled (un-held), not faded",
		);
	assertOneBubbleOneAction("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (D2 op2): the wiggle must re-trigger shake-once exactly once on the SAME element (adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);

	// op3: a third 400 — the same bubble, the same action, one more shake
	// (no odd/even flicker, no re-creation).
	const shakesAfterOp2 = shakeAdds;
	nextSendStatus = 400;
	nextSendBody = JSON.stringify({ details: needle });
	const ok3 = await window.sendMessage("D2 op3");
	if (ok3 !== false) throw new Error("a 400 send resolves false");
	await settle();
	await wait(500);
	assertOneBubbleOneAction("op3");
	if (shakeAdds !== shakesAfterOp2 + 1)
		throw new Error(
			`FAIL (D2 op3): the wiggle must re-trigger shake-once exactly once more on the SAME element (adds ${shakesAfterOp2} -> ${shakeAdds})`,
		);
});

Deno.test("U11 LB (wiggle key): a same-text re-issue wiggles by the STORED text — a surface that gains a child after registration does not duplicate", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	window.renderTree(); // wipes #messages (clearMessages)
	const probe = "U11 LB probe";
	window.showTransientError(probe);
	const first = /** @type {Element | null} */ (
		document.querySelector('#messages [data-msg-id=""]')
	);
	if (!first)
		throw new Error(
			"precondition: the transient error bubble is not in the DOM",
		);
	if (document.querySelectorAll('#messages [data-msg-id=""]').length !== 1)
		throw new Error("precondition: exactly one stray bubble expected");

	// Simulate the latent-bug trigger: the element gains a child after
	// registration, so its RENDERED text diverges from the STORED text.
	const extra = document.createElement("span");
	extra.textContent = " (extra child)";
	first.appendChild(extra);

	window.showTransientError(probe);
	const count = document.querySelectorAll('#messages [data-msg-id=""]').length;
	if (count !== 1)
		throw new Error(
			`FAIL (LB): a same-text re-issue DUPLICATED the bubble (count=${count}) — the wiggle key must be the STORED registration text (s.text), not the rendered text (s.el.textContent), which diverges once the element gains a child`,
		);
	if (!first.isConnected)
		throw new Error(
			"FAIL (LB): the original bubble was removed instead of wiggled",
		);
});

Deno.test("U11 S (attachStream error terminal): the run-failure bubble is appended AFTER the terminal re-sync re-render (it survives), and the record is set viewed for the open conversation", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	// Clean tree: an empty messageById/activePath puts the relayed U row ON
	// the current branch (placeRelayedRow's onCurrentBranch), and the
	// terminal re-sync's detail (midRunDetails below) re-renders and wipes
	// #messages for real. A premature error bubble (appended BEFORE
	// onGenerationTerminal) is exactly what that re-render wipes.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	JD.state.activePath.length = 0;
	/** @type {JDWireMessage} the relayed U row (the full persisted row). */
	const u1Wire = {
		id: "u1",
		conversation_id: CONVA,
		role: "user",
		content: [{ type: "text", text: "hi" }],
		created_at: "2026-11-01T00:00:00Z",
		parent_message_id: null,
		variant: 1,
		branch_viewed_child_variant: 1,
		run_id: null,
		stop_reason: null,
		provisional: false,
		unseen: false,
	};
	// The terminal re-sync's detail: the relayed U row, so the sync SUCCEEDS
	// and re-renders (without it the harness 404s the seeded CONVA and
	// syncConversation would not re-render, hiding the wipe).
	midRunDetails[CONVA] = [u1Wire];
	// The relay: the U row (seq 1, above the attach's watermark of 0), then
	// the terminal ERROR line.
	nextStreamLines = [
		`${JSON.stringify({ type: "message", message: u1Wire, seq: 1 })}\n`,
		`${JSON.stringify({
			type: "error",
			error: `provider exploded: ${CONVA}-boom`,
			conversation_id: CONVA,
			seq: 2,
		})}\n`,
	];
	await window.attachStream(CONVA, 0);
	await settle();

	// Precondition: the terminal re-sync re-rendered the U card (the re-render
	// happened, so a premature bubble would be gone).
	if (!document.querySelector(`[data-msg-id="u1"]`))
		throw new Error(
			"precondition: the terminal re-sync did not re-render the U card",
		);
	// The run-failure bubble SURVIVED the re-render: it must be appended
	// AFTER onGenerationTerminal (mirroring the stopped hint's ordering).
	if (!bubbleContains("Generation error:"))
		throw new Error(
			"FAIL (S): the run-failure bubble was wiped by the terminal re-sync re-render; it must be appended AFTER onGenerationTerminal (the stopped hint already does)",
		);
	// The record is set for ANY conversation, viewed=true (CONVA is open).
	expectRecord(
		CONVA,
		`Generation error:\nprovider exploded: ${CONVA}-boom`,
		true,
	);
});

Deno.test("U11 NC (new chat, backend down): a repeated failed send wiggles the SAME transient bubble (no stacking) - the no-open-conversation view registers under the empty key, and the next new-chat op start sweeps it per hold/grace semantics", async () => {
	resetSurfaces();
	setOpenConversation("");
	// Precondition: a genuine new-chat view (no open conversation id at all -
	// openConversationId() is null, not an empty string).
	if (window.openConversationId() !== null)
		throw new Error(
			"precondition: the new-chat view must have no open conversation id",
		);
	const needle = "Failed to fetch";

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (NC ${stage}): expected exactly ONE error bubble for the failed new-chat send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (NC ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one`,
			);
		}
		return b;
	};

	// Send 1: the backend is down (a pre-stream network throw - no minted id,
	// no relayed U node, no adoption; the captured id stays ""). The degraded
	// transient bubble must be registered under the empty key (the new-chat
	// view IS the open view), so the framework can wiggle and sweep it.
	nextSendThrowMsg = "Failed to fetch";
	const p1 = window.sendMessage("NC send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectNoRecord("");
	bubble1 = assertOneBubble("op1");
	// Spy on send 1's bubble's classList.add to count shake-once re-triggers
	// (the wiggle's classList.add("shake-once")).
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) if (t === "shake-once") shakeAdds++;
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME failure. The op-start clear (beginAuthoritativeOp("")
	// -> clearTransientSurfaces("")) HOLDS the bubble; the same-text re-issue
	// must WIGGLE the held element - un-holding it (so it survives past the
	// grace window) and re-triggering shake-once - instead of stacking a
	// second bare bubble.
	nextSendThrowMsg = "Failed to fetch";
	const p2 = window.sendMessage("NC send two");
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (NC op2): the wiggle must re-trigger shake-once exactly once on the SAME element (adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (NC op2): the repeated failure must re-trigger shake-once on the existing bubble",
		);
	// The wiggle UN-HOLDS the bubble: it must survive past the grace + fade
	// window (a wiggle that fails to un-hold lets the expiry clock fade it).
	await wait(500); // past the 200ms grace + 200ms fade
	assertOneBubble("op2-survive");

	// The op-start clear path for the empty key: a new-chat op start performs
	// clearTransientSurfaces("") which HOLDS the bubble (armed but not
	// ticking); the op settles (event (b), clearInflightGuard) and the clock
	// arms, and the held bubble fades out (the same hold/grace semantics
	// that sweep real-conversation transients).
	w.clearTransientSurfaces("");
	if (!bubble1.isConnected)
		throw new Error(
			"FAIL (NC clear): a held new-chat transient must stay in the DOM within the grace window",
		);
	w.clearInflightGuard("");
	await wait(500);
	if (bubble1.isConnected)
		throw new Error(
			"FAIL (NC clear): the expired held new-chat transient must be removed from the DOM after grace + fade (clearTransientSurfaces('') must sweep the empty key)",
		);
});

Deno.test("U11 NCD (new chat, backend down, LATE rejection): a repeated failure whose rejection arrives AFTER the fixed grace window still wiggles the SAME bubble in place (event-based grace)", async () => {
	resetSurfaces();
	setOpenConversation("");
	if (window.openConversationId() !== null)
		throw new Error(
			"precondition: the new-chat view must have no open conversation id",
		);
	const needle = "Failed to fetch";
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): the fixed clock cannot outlast it

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on send 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (NCD ${stage}): expected exactly ONE error bubble for the failed new-chat send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (NCD ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble faded out and a new one was appended: the clear->reappear flash)`,
			);
		}
		return b;
	};

	// Send 1: the backend is down and the transport rejection arrives LATE
	// (after CLEAR_GRACE_MS). The degraded transient bubble registers under
	// the empty key (the new-chat view IS the open view).
	nextSendThrowMsg = needle;
	nextSendThrowDelayMs = LATE_MS;
	const p1 = window.sendMessage("NCD send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectNoRecord("");
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME late failure. The op-start clear HOLDS the bubble;
	// the re-emission arrives LATE (past any fixed grace window) and must
	// still WIGGLE the held element - un-holding it and re-triggering
	// shake-once - instead of the held bubble having faded and a fresh one
	// being appended (the flash).
	nextSendThrowMsg = needle;
	nextSendThrowDelayMs = LATE_MS;
	const p2 = window.sendMessage("NCD send two");
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (NCD op2): the late re-emission must wiggle the held bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (NCD op2): the held bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out (the op settles or its first response arrives), never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (NCD op2): the late re-emission must re-trigger shake-once on the existing bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (NCD op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
});

Deno.test("U11 XCD-send (existing chat, backend down, LATE rejection): a repeated failed SEND in an EXISTING conversation wiggles the SAME record bubble in place (hold + grace)", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "Failed to fetch (XCD-send)";
	const recordText = `Error: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a fixed clock cannot outlast it

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on send 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XCD-send ${stage}): expected exactly ONE error bubble for the failed send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XCD-send ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble was destroyed at op start and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Send 1: the backend is down and the transport rejection arrives LATE
	// (no response ever arrives, so event (a) never fires). The op's catch
	// re-emit records against the EXISTING conversation id (kind "record").
	nextSendConvId = CONVA;
	nextSendThrowMsg = needle;
	nextSendThrowDelayMs = LATE_MS;
	const p1 = window.sendMessage("XCD-send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME late failure on the SAME conversation. The op-start
	// clear must HOLD the record bubble (not destroy it); the late re-emission
	// must WIGGLE the held element in place (event (b) only fires at settle,
	// AFTER the catch re-emit, so no clock has been armed yet).
	nextSendConvId = CONVA;
	nextSendThrowMsg = needle;
	nextSendThrowDelayMs = LATE_MS;
	const p2 = window.sendMessage("XCD-send two");
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XCD-send op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-send op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out, never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XCD-send op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-send op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XCD-continue (existing chat, backend down, LATE rejection): a repeated failed CONTINUE in an EXISTING conversation wiggles the SAME record bubble in place (hold + grace)", async () => {
	resetSurfaces();
	// Seed a single childless user leaf so continueRun can address a run.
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
	JD.state.messageById.u1 = u1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "Failed to fetch (XCD-continue)";
	const recordText = `Continue: Error: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a fixed clock cannot outlast it

	/** @type {HTMLElement | null} continue 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on continue 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on continue 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XCD-continue ${stage}): expected exactly ONE error bubble for the failed continue (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XCD-continue ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble was destroyed at op start and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Continue 1: the backend is down and the transport rejection arrives
	// LATE (no response ever arrives, so event (a) never fires). The op's
	// catch re-emit records against the EXISTING conversation id (kind
	// "record"), prefixed with the operation name.
	nextContinueThrowMsg = needle;
	nextContinueThrowDelayMs = LATE_MS;
	const p1 = window.continueRun("u1");
	const ok1 = await p1;
	if (ok1 !== false)
		throw new Error("a network-throwing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Continue 2: the SAME late failure. The op-start clear must HOLD the
	// record bubble (not destroy it); the late re-emission must WIGGLE the
	// held element in place (event (b) only fires at settle, AFTER the catch
	// re-emit, so no clock has been armed yet).
	nextContinueThrowMsg = needle;
	nextContinueThrowDelayMs = LATE_MS;
	const p2 = window.continueRun("u1");
	const ok2 = await p2;
	if (ok2 !== false)
		throw new Error("a network-throwing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XCD-continue op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-continue op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out, never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XCD-continue op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-continue op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XCD-branch (existing chat, backend down, LATE rejection): a repeated failed BRANCH in an EXISTING conversation wiggles the SAME record bubble in place (hold + grace)", async () => {
	resetSurfaces();
	// Seed a user node + one assistant leaf (with a run) so branchMessage can
	// address the run to branch from.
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
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "Failed to fetch (XCD-branch)";
	const recordText = `Branch: Error: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a fixed clock cannot outlast it

	/** @type {HTMLElement | null} branch 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on branch 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on branch 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XCD-branch ${stage}): expected exactly ONE error bubble for the failed branch (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XCD-branch ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble was destroyed at op start and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Branch 1: the backend is down and the transport rejection arrives LATE
	// (no response ever arrives, so event (a) never fires). The op's catch
	// re-emit records against the EXISTING conversation id (kind "record"),
	// prefixed with the operation name.
	nextBranchThrowMsg = needle;
	nextBranchThrowDelayMs = LATE_MS;
	const p1 = window.branchMessage("a1");
	await p1;
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Branch 2: the SAME late failure. The op-start clear must HOLD the
	// record bubble (not destroy it); the late re-emission must WIGGLE the
	// held element in place (event (b) only fires at settle, AFTER the catch
	// re-emit, so no clock has been armed yet).
	nextBranchThrowMsg = needle;
	nextBranchThrowDelayMs = LATE_MS;
	const p2 = window.branchMessage("a1");
	await p2;
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XCD-branch op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-branch op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out, never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XCD-branch op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-branch op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

// --- Inc 10 (plan 0150): 2xx-accepted-then-relay-failure wiggle (XAF) --------
// The three streaming run ops return 200 at ACCEPTANCE; the provider failure
// arrives LATER as a relayed error line (RunFailedError). The 2xx acceptance
// must NOT arm the grace (the relay can still fail): the grace arms only on a
// NON-2xx response (synchronous failure) or at op settle. A same-text
// re-failure must wiggle the SAME bubble in place (hold + grace), including
// across the mid-op full re-render that relaying the U node triggers (the
// held element is re-attached - same DOM element identity, no fade, no fresh
// append).

Deno.test("U11 XAF-send (existing chat, 2xx accepted, LATE relay failure): a repeated failed SEND wiggles the SAME record bubble in place (the 2xx acceptance never arms the grace)", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "provider exploded: convA-boom";
	const recordText = `run failed: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a 2xx-armed clock would fire first

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on send 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XAF-send ${stage}): expected exactly ONE error bubble for the failed send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XAF-send ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the held bubble was destroyed at the 2xx acceptance and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Send 1: the 200 acceptance arrives (the U node is relayed, holding the
	// stream open); the provider failure is relayed LATE (past CLEAR_GRACE_MS,
	// so a grace clock armed at the 2xx would have expired the held record by
	// then). The op's catch re-emit records against the EXISTING conversation
	// id (kind "record").
	nextSendConvId = CONVA;
	const p1 = window.sendMessage("XAF-send one");
	await settle();
	if (!heldError)
		throw new Error(
			"XAF-send op1: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldError();
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a relay-failing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME late relay failure. The op-start clear HOLDS the record
	// bubble; the 200 acceptance must NOT arm the grace (the relay can still
	// fail); the late re-emission must WIGGLE the held element in place -
	// re-attaching it across the mid-op full re-render the relayed U node
	// triggers (same DOM element identity, no fade, no fresh append).
	nextSendConvId = CONVA;
	const p2 = window.sendMessage("XAF-send two");
	await settle();
	if (!heldError)
		throw new Error(
			"XAF-send op2: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldError();
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a relay-failing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XAF-send op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-send op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the 2xx acceptance must never arm the grace (the relay can still fail)`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XAF-send op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-send op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XAF-continue (existing chat, 2xx accepted, LATE relay failure): a repeated failed CONTINUE wiggles the SAME record bubble in place (the 2xx acceptance never arms the grace)", async () => {
	resetSurfaces();
	// Seed a single childless user leaf so continueRun can address a run.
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
	JD.state.messageById.u1 = u1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "provider exploded: xaf-continue-boom";
	const recordText = `Continue: run failed: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a 2xx-armed clock would fire first

	/** @type {HTMLElement | null} continue 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on continue 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on continue 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XAF-continue ${stage}): expected exactly ONE error bubble for the failed continue (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XAF-continue ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the held bubble was destroyed at the 2xx acceptance and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Continue 1: the 200 acceptance arrives (only the status line is relayed
	// before the hold - no re-render); the provider failure is relayed LATE.
	// The op's catch re-emit records against the EXISTING conversation id
	// (kind "record"), prefixed with the operation name.
	const p1 = window.continueRun("u1");
	await settle();
	if (!heldContinue)
		throw new Error(
			"XAF-continue op1: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldContinue(needle);
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a relay-failing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Continue 2: the SAME late relay failure. The op-start clear HOLDS the
	// record bubble; the 200 acceptance must NOT arm the grace; the late
	// re-emission must WIGGLE the held element in place.
	const p2 = window.continueRun("u1");
	await settle();
	if (!heldContinue)
		throw new Error(
			"XAF-continue op2: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldContinue(needle);
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a relay-failing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XAF-continue op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-continue op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the 2xx acceptance must never arm the grace (the relay can still fail)`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XAF-continue op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-continue op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XAF-branch (existing chat, 2xx accepted, LATE relay failure): a repeated failed BRANCH wiggles the SAME record bubble in place (the 2xx acceptance never arms the grace)", async () => {
	resetSurfaces();
	// Seed a user node + one assistant leaf (with a run) so branchMessage can
	// address the run to branch from.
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
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "provider exploded: xaf-branch-boom";
	const recordText = `Branch: run failed: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a 2xx-armed clock would fire first

	/** @type {HTMLElement | null} branch 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on branch 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on branch 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XAF-branch ${stage}): expected exactly ONE error bubble for the failed branch (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XAF-branch ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the held bubble was destroyed at the 2xx acceptance and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Branch 1: the 200 acceptance arrives (the stream holds immediately - no
	// status line, no rows: the branch is never adopted); the provider failure
	// is relayed LATE. The op's catch re-emit records against the EXISTING
	// conversation id (kind "record"), prefixed with the operation name.
	const p1 = window.branchMessage("a1");
	await settle();
	if (!heldBranch)
		throw new Error(
			"XAF-branch op1: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldBranch(needle);
	await p1;
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Branch 2: the SAME late relay failure. The op-start clear HOLDS the
	// record bubble; the 200 acceptance must NOT arm the grace; the late
	// re-emission must WIGGLE the held element in place.
	const p2 = window.branchMessage("a1");
	await settle();
	if (!heldBranch)
		throw new Error(
			"XAF-branch op2: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldBranch(needle);
	await p2;
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XAF-branch op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-branch op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the 2xx acceptance must never arm the grace (the relay can still fail)`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XAF-branch op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-branch op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});
