/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * error_guard_harness.js - the shared classic-script-faithful harness for the
 * error-guard test family. UNSEEN-DOT semantics: the sidebar error status (raw
 * text as a tooltip) is shown only while the conversation has not yet been
 * VIEWED. The record lifecycle (record on failure → render-on-open → clear on
 * the next edit op in that conversation) lives in the app code: state.js,
 * render_notices.js, conversation.js.
 *
 * Setup is re-invokable (DD3): an imported ES module caches its top-level side
 * effects per worker, so a later test file would inherit the mutated DOM;
 * setup() rebuilds window/document/fetch/st on every call.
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
 *   nextViewFailStatus: number | null,
 *   nextViewFailBody: string | null,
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
 * @returns {Promise<ErrorGuardState>} the fresh state object (the same object
 *   the fetch stub and the helpers operate on; tests mutate it via st.X).
 */
export async function setup() {
	const win = new HappyDomWindow();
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
		nextViewFailStatus: null,
		nextViewFailBody: null,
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
		// Seeded ids 404 here by design: syncConversation shows a sync error, and
		// the render-on-open block must still run (facet C).
		if (path.startsWith("/conversations/")) {
			const id = path.slice("/conversations/".length);
			if (id.endsWith("/continue") && method === "POST") {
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
			if (id.endsWith("/branch") && method === "POST") {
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
			if (id.endsWith("/validate")) {
				return Promise.resolve(
					new Response(JSON.stringify({ violations: [] }), {
						status: 200,
						headers: { "Content-Type": "application/json" },
					}),
				);
			}
			if (id.endsWith("/stop") && method === "POST") {
				// The backend's stop endpoint (POST /conversations/:id/stop)
				// returns 200 {"status":"stopped"} when a generation is active.
				return Promise.resolve(
					new Response(
						JSON.stringify({
							status: "stopped",
							conversation_id: id.slice(0, -"/stop".length),
						}),
						{
							status: 200,
							headers: { "Content-Type": "application/json" },
						},
					),
				);
			}
			if (id.endsWith("/view") && method === "PUT") {
				// Consume-once failure injection (nextViewFailStatus/Body):
				// production 400s a view flush whose bvcv is missing
				// branching-point entries. Default (no knob set) stays the
				// production-accepting 200 below.
				if (st.nextViewFailStatus !== null) {
					const failStatus = st.nextViewFailStatus;
					const failBody = st.nextViewFailBody ?? "";
					st.nextViewFailStatus = null;
					st.nextViewFailBody = null;
					return Promise.resolve(
						new Response(failBody, {
							status: failStatus,
							headers: { "Content-Type": "application/json" },
						}),
					);
				}
				// Production accepts the view flush with 200 and echoes the
				// accepted bvcv (status/branch_viewed_child_variant/just_seen/
				// unseen). Without this route the flush 404s, and under the
				// "transients are records" policy every navigation would record
				// a persist-failure transient.
				/** @type {{ branch_viewed_child_variant?: JDBvcv }} */
				let sent = {};
				if (typeof init?.body === "string") {
					try {
						sent = JSON.parse(init.body);
					} catch {
						sent = {};
					}
				}
				return Promise.resolve(
					new Response(
						JSON.stringify({
							status: "ok",
							branch_viewed_child_variant:
								sent.branch_viewed_child_variant ?? {},
							just_seen: [],
							unseen: false,
						}),
						{ status: 200, headers: { "Content-Type": "application/json" } },
					),
				);
			}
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
			if (id.endsWith("/applications")) {
				return Promise.resolve(
					new Response("[]", {
						status: 200,
						headers: { "Content-Type": "application/json" },
					}),
				);
			}
			// Mid-run detail override: production carries the U node (run_id null)
			// in the detail mid-run; serve it so return navigation re-renders like
			// production.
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
		// POST / - the chat endpoint: a null conversation_id is MINTED (the stub
		// mirrors the backend); the U node arrives immediately in the stream and
		// the ERROR line is withheld for releaseHeldError().
		if (path === "/" && method === "POST") {
			// A hanging send: a stalled provider stream that trips jdFetch's
			// streaming idle timer.
			if (st.nextSendHang) {
				st.nextSendHang = false;
				const stream = new ReadableStream({
					/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
					start(controller) {
						st.heldHang = controller;
					},
				});
				return Promise.resolve(
					new Response(stream, {
						status: 200,
						headers: { "Content-Type": "application/x-ndjson" },
					}),
				);
			}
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
					unseen: true,
					revision: 1,
					last_seen_revision: 0,
					updated_at: "2026-11-30T00:00:00Z",
				});
			}
			const encoder = new TextEncoder();
			// parent_id from the request body: the U node lands on the active
			// branch, as in production.
			let sentParentId = null;
			if (typeof init?.body === "string") {
				try {
					sentParentId = JSON.parse(init.body).parent_id ?? null;
				} catch {
					sentParentId = null;
				}
			}
			// Unique per-send row id: a collision would re-parent a node onto
			// itself.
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
	// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
	globalThis.eval(loadedTexts.join(";\n"));

	window.discoverActiveGenerations = async () => {};

	await new Promise((r) => setTimeout(r, 10));

	return st;
}
