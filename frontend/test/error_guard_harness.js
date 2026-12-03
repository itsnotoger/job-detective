/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * error_guard_harness.js — the shared classic-script-faithful harness for the
 * error-guard test family (plans 0147/0150; extracted from the former
 * u11_error_guard_test.js lines 1-734).
 *
 * The U11 live-only generation error guard: a generation error that surfaces
 * for a conversation that is NOT the open one must not drop a red bubble into
 * the open conversation. Instead it is recorded (in-memory only,
 * JD.state.conversationErrors) and shown on the sidebar row for that
 * conversation — with UNSEEN-DOT semantics: the sidebar error status (raw text
 * as a tooltip) is shown only while the conversation has not yet been VIEWED.
 *
 * The lifecycle (the record value is `{ text, viewed }`):
 *  - record: showRunFailure (render_notices.js) ALWAYS records the raw text;
 *    if the conversation is the open one, the red bubble is ALSO rendered now
 *    and the record is marked viewed immediately (the user is looking at it —
 *    the sidebar stays clean).
 *  - render-on-open: showConversation (conversation.js) renders the recorded
 *    error via rerenderRunFailure after the sync re-render, marks it viewed
 *    (the sidebar error status CLEARS), and KEEPS the record — the error
 *    persists across navigation and re-renders on each open.
 *  - clear: the next edit operation IN that conversation (send/continue/
 *    branch/fork) or a sibling switch (navigateBranch) calls clearRunFailure
 *    (render_notices.js) - which HOLDS the rendered record bubble under the
 *    same grace mechanism as transients (it is NOT destroyed at the clear
 *    moment - a same-op failure re-emit wiggles the HELD bubble in place), and
 *    deletes the record + fades the bubble once the re-emission is ruled out
 *    (the op's response is a NON-2xx rejection, or the op's settle; a 2xx
 *    acceptance of a streaming run op does NOT arm - the relay can still fail
 *    later; navigateBranch arms immediately - no op follows). The sidebar
 *    follows the record's lifecycle. No other stray bubble type is touched.
 *
 * Rendered error bubbles carry the dedicated `conversation-error-bubble` class
 * (showRunFailure → appendStrayRegistered's extraClass) so the clear is a REAL
 * visual clear, not just an in-memory one.
 *
 * These facets drive the REAL app (full classic-script eval against the stubbed
 * fetch, like connectivity_chip_dom_test.js) and assert on the DOM + state the
 * real code produces. The per-facet assertions live in the four concern test
 * files (error_guard_record/unified/grace/late_test.js); this module is the
 * shared harness + stub they import.
 *
 * Fresh state per consumer (DD3): the original file did its window/document/
 * fetch setup as top-level side effects ONCE per file. An imported ES module
 * with top-level side effects would be import-cached per worker, so the setup
 * would run once and a later test file in the same worker would inherit the
 * earlier file's mutated DOM. setup() is therefore RE-INVOKABLE: every call
 * creates a fresh window, a fresh state object (st), a fresh fetch stub closed
 * over that st, and a fresh eval of the app scripts. A consuming test file does
 * `const st = await setup();` at its top. The `current` live binding is read by
 * error_guard_helpers.js so the shared helpers operate on the active st.
 *
 * Run (via the consuming test files): `deno task --cwd frontend validate`.
 */

/**
 * The per-setup mutable state the fetch stub and the helpers share. A fresh
 * instance is created by every setup() call (DD3: fresh state per consumer).
 * @typedef {{
 *   conversations: Array<JDConversationListItem>,
 *   mintCounter: number,
 *   firstMintedId: string | null,
 *   heldError: { id: string, controller: ReadableStreamDefaultController<Uint8Array> } | null,
 *   syncRequests: string[],
 *   nextSendConvId: string | null,
 *   nextSendStatus: number | null,
 *   nextSendBody: string | null,
 *   heldContinue: ReadableStreamDefaultController<Uint8Array> | null,
 *   heldBranch: ReadableStreamDefaultController<Uint8Array> | null,
 *   nextSendHang: boolean,
 *   nextSendThrowMsg: string | null,
 *   nextSendThrowDelayMs: number,
 *   heldHang: ReadableStreamDefaultController<Uint8Array> | null,
 *   nextContinueThrowMsg: string | null,
 *   nextContinueThrowDelayMs: number,
 *   nextBranchThrowMsg: string | null,
 *   nextBranchThrowDelayMs: number,
 *   nextStreamLines: string[] | null,
 *   midRunDetails: Record<string, JDWireMessage[]>,
 *   lastSendUWire: JDWireMessage | null,
 *   uNodeSeq: number,
 * }} ErrorGuardState
 */

// --- The two conversations + their (raw) generation errors ---------------------

export const CONVA = "convA";
export const CONVB = "convB";
export const CONV_A_ERROR = "Generation error: convA-boom";
export const CONV_B_ERROR = "Generation error: convB-boom";

/**
 * The state object the current setup() produced (null before setup()). A live
 * binding: error_guard_helpers.js reads it at call time, so the helpers always
 * operate on the st of the most recent setup() in this worker.
 * @type {ErrorGuardState | null}
 */
let current = /** @type {ErrorGuardState | null} */ (null);

export { current };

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

/**
 * Set up a fresh, isolated harness: a new happy-dom window (window/document),
 * the two seed conversations, the new-chat minting + facet stub controls, the
 * fetch stub (closed over this st), and a fresh eval of the app scripts.
 *
 * Re-invokable (DD3): every call yields fresh state. The consuming test file
 * does `const st = await setup();` at its top and then drives the real app.
 *
 * @returns {Promise<ErrorGuardState>} the fresh state object (the same object
 *   the fetch stub and the helpers operate on; tests mutate it via st.X).
 */
export async function setup() {
	// --- The self-contained classic-script-faithful harness -----------------------

	const win = new HappyDomWindow();
	// `window` === the global object (classic-script `window.X` assignments land
	// on the global, as in the browser); `document` === this test's happy-dom
	// document.
	globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
	globalThis.document = /** @type {Document} */ (
		/** @type {unknown} */ (win.document)
	);

	const html = await Deno.readTextFile(
		new URL("../index.html", import.meta.url),
	);
	const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
	if (!bodyMatch)
		throw new Error("harness: could not extract <body> from index.html");
	if (!document.body)
		throw new Error("harness: happy-dom's document has no body");
	document.body.innerHTML = bodyMatch[1];

	const css = await Deno.readTextFile(new URL("../shell.css", import.meta.url));
	document.head.innerHTML = `<style>${css}</style>`;

	// --- New-chat minting + the facet L/M/N/P + issue A stub controls -------------
	//
	// The new facets drive EXISTING-conversation sends, continues, branches, and
	// a validation panel. The original stub only knew the new-chat POST / path,
	// so it gains: (a) an existing-conversation send id override, (b) a 400
	// rejection for a send, (c) streaming continue/branch runs that hold their
	// terminal line, and (d) a validate endpoint. All are one-shot / opt-in so
	// the A–K + a–c facets are unaffected (they never set these).
	//
	// The per-control one-shot / opt-in semantics (nextSendConvId, nextSendStatus,
	// nextSendBody, nextSendHang, nextSendThrowMsg, nextSendThrowDelayMs,
	// nextContinueThrowMsg, nextContinueThrowDelayMs, nextBranchThrowMsg,
	// nextBranchThrowDelayMs, nextStreamLines, midRunDetails) are documented on
	// the fetch stub below and swept by resetSurfaces (error_guard_helpers.js).
	/** @type {ErrorGuardState} */
	const st = {
		conversations: makeConversations(),
		mintCounter: 0,
		firstMintedId: null,
		heldError: null,
		syncRequests: [],
		nextSendConvId: null,
		nextSendStatus: null,
		nextSendBody: null,
		heldContinue: null,
		heldBranch: null,
		nextSendHang: false,
		nextSendThrowMsg: null,
		nextSendThrowDelayMs: 0,
		heldHang: null,
		nextContinueThrowMsg: null,
		nextContinueThrowDelayMs: 0,
		nextBranchThrowMsg: null,
		nextBranchThrowDelayMs: 0,
		nextStreamLines: null,
		midRunDetails: {},
		lastSendUWire: null,
		uNodeSeq: 0,
	};
	current = st;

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
				if (st.nextContinueThrowMsg !== null) {
					const m = st.nextContinueThrowMsg;
					const d = st.nextContinueThrowDelayMs;
					st.nextContinueThrowMsg = null;
					st.nextContinueThrowDelayMs = 0;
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
						st.heldContinue = controller;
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
				if (st.nextBranchThrowMsg !== null) {
					const m = st.nextBranchThrowMsg;
					const d = st.nextBranchThrowDelayMs;
					st.nextBranchThrowMsg = null;
					st.nextBranchThrowDelayMs = 0;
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
						st.heldBranch = controller;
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
				const lines = st.nextStreamLines;
				st.nextStreamLines = null;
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
			st.syncRequests.push(id);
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
			if (id in st.midRunDetails) {
				const rows = st.midRunDetails[id];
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
			if (st.nextSendHang) {
				st.nextSendHang = false;
				const stream = new ReadableStream({
					/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
					start(controller) {
						st.heldHang = controller; // never enqueue, never close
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
			if (st.nextSendThrowMsg !== null) {
				const m = st.nextSendThrowMsg;
				const d = st.nextSendThrowDelayMs;
				st.nextSendThrowMsg = null;
				st.nextSendThrowDelayMs = 0;
				if (d > 0) {
					return new Promise((_, reject) => {
						setTimeout(() => reject(new TypeError(m)), d);
					});
				}
				return Promise.reject(new TypeError(m));
			}
			// A send rejection (e.g. a 400 validation rejection) — a non-stream
			// response exercising the !response.ok branch.
			if (st.nextSendStatus !== null) {
				const s = st.nextSendStatus;
				const b = st.nextSendBody ?? "";
				st.nextSendStatus = null;
				st.nextSendBody = null;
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
			const requested = st.nextSendConvId;
			st.nextSendConvId = null;
			const minted =
				requested !== null ? requested : `conv-new-${++st.mintCounter}`;
			if (requested === null) {
				st.conversations.push({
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
				id: `u_${minted}_${++st.uNodeSeq}`,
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
			st.lastSendUWire = uNode;
			const stream = new ReadableStream({
				/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
				start(controller) {
					controller.enqueue(
						encoder.encode(
							`${JSON.stringify({ type: "message", message: uNode, seq: 1 })}\n`,
						),
					);
					st.heldError = { id: minted, controller };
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
			body = st.conversations;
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
		throw new Error(
			"harness: app.js (the entry point) missing from index.html",
		);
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

	return st;
}
