/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * failed_generation_bvcv_heal_test.js - a failed generation must heal the
 * local dense bvcv map in-session (plan 0105).
 *
 * Both gaps are the same hole. A failed generation still commits the run's
 * units (the backend commits post-unit): a U node, and often an A child
 * under a childless U. That U becomes a branching point that REQUIRES a
 * bvcv entry, but the failure catch paths never heal JD.state.bvcv, so the
 * next edit op sends the stale map and the backend 400s it. Reopening the
 * conversation self-heals this in production, which masks the gap; the
 * tests expose it in-session.
 *
 * GAP #1 (conversation.js sendMessage catch): the errorConvId !==
 * conversationId guard excludes the existing-conversation case, so a failed
 * generation on the VIEWED conversation gets no sync+persist recovery. T1:
 * chat fails on viewed c1; the local map must gain the entry for the U
 * node the failed run committed, and the next (successful) send must carry
 * it. Unfixed, the retry's POST / 400s.
 *
 * GAP #2 (conversation_continue.js continueRun generic catch): the same
 * hole for the continue flow - the generic catch only shows the failure.
 * T2: continue fails on viewed c2; same assertions as T1.
 *
 * The emulated backend validates the density of every map the frontend
 * sends (POST / chat, POST /conversations/:id/continue, PUT /view) the
 * way bvcv.rs does, so both gaps fail honestly against the unfixed frontend
 * and pass once the catch paths heal the map in-session (sync the GET,
 * then persist the healed map), matching the RunStoppedError catch
 * behavior.
 */

// --- The self-contained classic-script-faithful harness -----------------------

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

// --- The stateful backend emulation ------------------------------------------
//
// Mirrors the backend's dense-bvcv validator so the test exercises the real
// frontend logic against honest wire behavior, not a hardcoded response:
// - POST / (chat) and POST /conversations/:id/continue validate the
//   request's branch_viewed_child_variant the way bvcv.rs does (every
//   branching-point node with >=1 child - a user row here - must have an
//   entry), else HTTP 400 writes NOTHING. On acceptance they commit the
//   run's units and stream the terminal lines for the scenario's mode.
// - PUT /view validates the payload's map the same way; on acceptance it
//   marks everything seen and returns the echoed map.

/** @typedef {{ id: string, role: string, content: Array<Record<string, unknown>>, parent: string | null, variant: number, run_id: string | null, stop_reason: string | null, revision: number, lastSeen: number, convId: string }} StubRow */

/** @type {StubRow[]} insertion order; per conversation this is the linear selected path */
const table = [];
let revisionCounter = 0;

/**
 * Fresh rows are unseen: revision bumps, lastSeen starts at 0 (migration 0028's default).
 * @param {Omit<StubRow, "revision" | "lastSeen">} row
 */
function insertRow(row) {
	revisionCounter++;
	table.push({ ...row, revision: revisionCounter, lastSeen: 0 });
}

/**
 * @param {StubRow} row
 * @returns {JDWireMessage}
 */
function toWireRow(row) {
	return {
		id: row.id,
		conversation_id: row.convId,
		role: row.role,
		content: /** @type {Array<JDContentBlock>} */ (row.content),
		created_at: "2026-12-12T00:00:00Z",
		parent_message_id: row.parent,
		variant: row.variant,
		branch_viewed_child_variant: 0,
		run_id: row.run_id,
		stop_reason: row.stop_reason,
		provisional: false,
		unseen: false,
	};
}

/**
 * The dense bvcv the backend would return: every U node with children maps
 * to its viewed child's variant.
 * @param {string} convId
 */
function bvcvMap(convId) {
	/** @type {Record<string, number>} */
	const map = {};
	for (const row of table) {
		if (row.convId !== convId || row.role !== "user") continue;
		const children = table.filter((r) => r.parent === row.id);
		if (children.length === 1) map[row.id] = children[0].variant;
	}
	return map;
}

/**
 * The backend's dense-bvcv validator (bvcv.rs) requires an entry for every
 * branching-point node with >=1 child (a user row here); a missing entry is a
 * 400 that writes nothing.
 * @param {string} convId
 * @param {Record<string, number>} payload
 * @returns {string[]} the missing entry ids, sorted
 */
function missingBvcvEntries(convId, payload) {
	return table
		.filter((r) => r.convId === convId && r.role === "user")
		.filter((r) => table.some((child) => child.parent === r.id))
		.filter((r) => payload[r.id] === undefined)
		.map((r) => r.id)
		.sort();
}

/**
 * Stable comparison for the bvcv maps: sort keys so the assertion does not
 * depend on JSON key insertion order.
 * @param {Record<string, number>} map
 * @returns {string}
 */
function stableStringify(map) {
	return JSON.stringify(
		Object.fromEntries(
			Object.keys(map)
				.sort()
				.map((k) => [k, map[k]]),
		),
	);
}

// --- Scenario knobs ---------------------------------------------------------

/**
 * The wire shape the emulated chat endpoint produces for the next send.
 * "complete" ends with the typeless final line; "error" ends with an
 * error line, after which the committed rows honestly exist (the backend
 * commits post-unit).
 * @type {"complete" | "error"}
 */
let chatStreamMode = "complete";

/** The same two modes for the emulated continue endpoint. @type {"complete" | "error"} */
let continueStreamMode = "complete";

/** Shared minting counter for every row the emulated backend commits. */
let mintedRowCounter = 0;

/** @type {number} new-conversation id minting counter */
let newConvCounter = 0;

/** @type {number} the conversations.last_seen_revision watermark */
let convWatermark = 0;

/** @type {{ id: string, title: string, kind: string }[]} */
const conversationRegistry = [
	{ id: "c1", title: "T1 conversation", kind: "chat" },
	{ id: "c2", title: "T2 conversation", kind: "chat" },
];

/** Every PUT /view payload the frontend sent, in order. */
const viewPutPayloads = /** @type {Array<Record<string, number>>} */ ([]);

/**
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
	const method = init?.method ?? "GET";

	const contMatch = path.match(/^\/conversations\/([^/]+)\/continue$/);
	if (contMatch && method === "POST") {
		// The continue endpoint: validate the request's map against the
		// PRE-generation tree, then commit the run's head A node under the
		// conversation's current leaf and stream the terminal lines. In this
		// linear table the viewed leaf is the last row.
		const convId = contMatch[1];
		/** @type {Record<string, number>} */
		let sentBvcv = {};
		if (typeof init?.body === "string") {
			try {
				const sent = JSON.parse(init.body);
				sentBvcv = sent.branch_viewed_child_variant ?? {};
			} catch {
				sentBvcv = {};
			}
		}
		const missing = missingBvcvEntries(convId, sentBvcv);
		if (missing.length > 0) {
			const message = `branch_viewed_child_variant is missing entries for branching-point node(s) in conversation ${convId}: ${missing.join(", ")}`;
			return Promise.resolve(
				new Response(
					JSON.stringify({
						error: message,
						details: `Validation error: ${message}`,
					}),
					{ status: 400, headers: { "Content-Type": "application/json" } },
				),
			);
		}
		mintedRowCounter++;
		const aId = `m${mintedRowCounter}`;
		const convRows = table.filter((r) => r.convId === convId);
		const leafRow = convRows[convRows.length - 1];
		insertRow({
			id: aId,
			role: "assistant",
			content: [{ type: "text", text: "the continuation" }],
			parent: leafRow ? leafRow.id : null,
			variant: 1,
			run_id: `r_${aId}`,
			stop_reason: continueStreamMode === "complete" ? "end_turn" : null,
			convId,
		});
		const aRow = toWireRow(table[table.length - 1]);
		const lines = [JSON.stringify({ type: "message", message: aRow, seq: 1 })];
		if (continueStreamMode === "error") {
			lines.push(
				JSON.stringify({
					type: "error",
					error: "emulated provider failure",
					conversation_id: convId,
					seq: 2,
				}),
			);
		} else {
			lines.push(
				JSON.stringify({
					conversation_id: convId,
					run_id: `r_${aId}`,
					final_leaf: aRow,
					completed: true,
					reply: "the continuation",
					new_messages: [aRow],
					selected_path_variants: table
						.filter((r) => r.convId === convId)
						.map((r) => [r.id, r.variant]),
					branch_viewed_child_variant: bvcvMap(convId),
					seq: 2,
				}),
			);
		}
		const encoder = new TextEncoder();
		const stream = new ReadableStream({
			/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
			start(controller) {
				for (const line of lines) {
					controller.enqueue(encoder.encode(`${line}\n`));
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

	if (path === "/" && method === "POST") {
		// The chat endpoint: validate the request's map against the
		// PRE-generation tree, then commit the run's units (a U row, then
		// the A row parented on it) and stream the terminal lines.
		/**
		 * @type {{ conversation_id?: string | null, parent_id?: string | null, message?: string, branch_viewed_child_variant?: Record<string, number> }}
		 */
		let sent = {};
		if (typeof init?.body === "string") {
			try {
				sent = JSON.parse(init.body);
			} catch {
				sent = {};
			}
		}
		const sentBvcv = sent.branch_viewed_child_variant ?? {};
		let convId =
			typeof sent.conversation_id === "string" && sent.conversation_id !== ""
				? sent.conversation_id
				: null;
		if (convId === null) {
			// A new chat: the backend mints the conversation id.
			newConvCounter++;
			convId = `c-new-${newConvCounter}`;
			conversationRegistry.push({
				id: convId,
				title: "New conversation",
				kind: "chat",
			});
		}
		const missing = missingBvcvEntries(convId, sentBvcv);
		if (missing.length > 0) {
			const message = `branch_viewed_child_variant is missing entries for branching-point node(s) in conversation ${convId}: ${missing.join(", ")}`;
			return Promise.resolve(
				new Response(
					JSON.stringify({
						error: message,
						details: `Validation error: ${message}`,
					}),
					{ status: 400, headers: { "Content-Type": "application/json" } },
				),
			);
		}
		const parentId =
			typeof sent.parent_id === "string" && sent.parent_id !== ""
				? sent.parent_id
				: null;
		mintedRowCounter++;
		const uId = `m${mintedRowCounter}`;
		mintedRowCounter++;
		const aId = `m${mintedRowCounter}`;
		insertRow({
			id: uId,
			role: "user",
			content: [{ type: "text", text: sent.message ?? "" }],
			parent: parentId,
			variant: 0,
			run_id: null,
			stop_reason: null,
			convId,
		});
		insertRow({
			id: aId,
			role: "assistant",
			content: [{ type: "text", text: "the reply" }],
			parent: uId,
			variant: 1,
			run_id: `r_${aId}`,
			stop_reason: chatStreamMode === "complete" ? "end_turn" : null,
			convId,
		});
		const uRow = toWireRow(table[table.length - 2]);
		const aRow = toWireRow(table[table.length - 1]);
		const lines = [
			JSON.stringify({ type: "message", message: uRow, seq: 1 }),
			JSON.stringify({ type: "message", message: aRow, seq: 2 }),
		];
		if (chatStreamMode === "error") {
			lines.push(
				JSON.stringify({
					type: "error",
					error: "emulated provider failure",
					conversation_id: convId,
					seq: 3,
				}),
			);
		} else {
			lines.push(
				JSON.stringify({
					reply: "the reply",
					conversation_id: convId,
					model_id: "m1",
					user_message_id: uRow.id,
					assistant_message_id: aRow.id,
					variant: aRow.variant,
					selected_path_variants: table
						.filter((r) => r.convId === convId)
						.map((r) => [r.id, r.variant]),
					branch_viewed_child_variant: bvcvMap(convId),
					new_messages: [uRow, aRow],
				}),
			);
		}
		const encoder = new TextEncoder();
		const stream = new ReadableStream({
			/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
			start(controller) {
				for (const line of lines) {
					controller.enqueue(encoder.encode(`${line}\n`));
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

	const viewMatch = path.match(/^\/conversations\/([^/]+)\/view$/);
	if (viewMatch && method === "PUT") {
		const convId = viewMatch[1];
		/** @type {{ branch_viewed_child_variant?: Record<string, number> }} */
		let sent = {};
		if (typeof init?.body === "string") {
			try {
				sent = JSON.parse(init.body);
			} catch {
				sent = {};
			}
		}
		const payload = sent.branch_viewed_child_variant ?? {};
		viewPutPayloads.push(payload);
		const missing = missingBvcvEntries(convId, payload);
		if (missing.length > 0) {
			const message = `branch_viewed_child_variant is missing entries for branching-point node(s) in conversation ${convId}: ${missing.join(", ")}`;
			return Promise.resolve(
				new Response(
					JSON.stringify({
						error: message,
						details: `Validation error: ${message}`,
					}),
					{ status: 400, headers: { "Content-Type": "application/json" } },
				),
			);
		}
		// PUT /view accepted: mark every row of the conversation seen;
		// just_seen = the newly-marked ids.
		const convRows = table.filter((r) => r.convId === convId);
		const newlySeen = convRows
			.filter((r) => r.revision > r.lastSeen)
			.map((r) => r.id);
		for (const r of convRows) r.lastSeen = r.revision;
		convWatermark = revisionCounter;
		return Promise.resolve(
			new Response(
				JSON.stringify({
					status: "ok",
					branch_viewed_child_variant: sent.branch_viewed_child_variant ?? {},
					just_seen: newlySeen,
					unseen: false,
				}),
				{ status: 200, headers: { "Content-Type": "application/json" } },
			),
		);
	}

	/** @type {unknown} */
	let body;
	const detailMatch = path.match(/^\/conversations\/([^/]+)$/);
	const applicationsMatch = path.match(
		/^\/conversations\/([^/]+)\/applications$/,
	);
	if (detailMatch) {
		// GET detail: compute just_seen BEFORE marking (the backend's
		// order), then mark all path rows seen and force unseen=false.
		const convId = detailMatch[1];
		const convRows = table.filter((r) => r.convId === convId);
		const justSeen = convRows
			.filter((r) => r.revision > r.lastSeen)
			.map((r) => r.id);
		for (const r of convRows) r.lastSeen = r.revision;
		convWatermark = Math.max(convWatermark, revisionCounter);
		body = {
			id: convId,
			model_id: "m1",
			selected_path_variants: convRows.map((r) => [r.id, r.variant]),
			messages: convRows.map(toWireRow),
			branch_viewed_child_variant: bvcvMap(convId),
			last_seen_revision: convWatermark,
			updated_at: "2026-12-12T00:00:00Z",
			active_generation_seq: null,
			just_seen: justSeen,
		};
	} else if (path === "/") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = conversationRegistry.map((c) => ({
			id: c.id,
			title: c.title,
			kind: c.kind,
			model_id: "m1",
			unseen: false,
			revision: convWatermark,
			last_seen_revision: convWatermark,
			updated_at: "2026-12-12T00:00:00Z",
		}));
	} else if (applicationsMatch) {
		body = [];
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
	} else if (path === "/user-background") {
		body = {};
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

// --- Load the app -----------------------------------------------------------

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
// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: a recurring 2s setTimeout that would hang the Deno test runner.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

// --- The repro -------------------------------------------------------------------

Deno.test("T1 failed chat on the viewed conversation heals the local bvcv map in-session", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	// Open the existing conversation: the gap's precondition is a viewed
	// conversation whose failed generation commits units the local map
	// never learns about.
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = "c1";
	const opened = await window.syncConversation("c1");
	if (opened === false) throw new Error("T1: opening c1 failed");
	if (stableStringify(JD.state.bvcv) !== stableStringify({}))
		throw new Error(
			`T1: the pre-op map should be dense and empty, got ${stableStringify(JD.state.bvcv)}`,
		);

	chatStreamMode = "error";
	try {
		const ok = await window.sendMessage("q-fail");
		if (ok !== false)
			throw new Error("T1: the failed chat unexpectedly succeeded");
		// The failed generation committed U m1 and A m2 under it: m1 is now
		// a branching point WITH children, so the dense local map requires
		// an m1 entry. The catch path must heal the map in-session.
		const missing = missingBvcvEntries("c1", JD.state.bvcv);
		if (missing.length > 0)
			throw new Error(
				`T1: the local map is missing entries after the failed chat: ${missing.join(", ")}`,
			);
	} finally {
		chatStreamMode = "complete";
	}

	// End-to-end proof: the healed map satisfies the next edit op. Unfixed,
	// the retry's POST / sends the stale empty map and 400s.
	const retry = await window.sendMessage("q-retry");
	if (retry !== true)
		throw new Error("T1: the retry send after the failed chat failed");
});

Deno.test("T2 failed continue on the viewed conversation heals the local bvcv map in-session", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	// T2's scenario: a childless U leaf in a second conversation, the same
	// shape the chat flow hits - the failed continue commits an A child
	// under it, making it a branching point.
	insertRow({
		id: "u_seed",
		role: "user",
		content: [{ type: "text", text: "q-seed" }],
		parent: null,
		variant: 0,
		run_id: null,
		stop_reason: null,
		convId: "c2",
	});
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = "c2";
	const opened = await window.syncConversation("c2");
	if (opened === false) throw new Error("T2: opening c2 failed");
	if (stableStringify(JD.state.bvcv) !== stableStringify({}))
		throw new Error(
			`T2: the pre-op map should be dense and empty, got ${stableStringify(JD.state.bvcv)}`,
		);

	continueStreamMode = "error";
	try {
		const ok = await window.continueRun("u_seed");
		if (ok !== false)
			throw new Error("T2: the failed continue unexpectedly succeeded");
		// The failed continue committed an A child under u_seed, making it
		// a branching point WITH children. The generic catch must heal the
		// map in-session.
		const missing = missingBvcvEntries("c2", JD.state.bvcv);
		if (missing.length > 0)
			throw new Error(
				`T2: the local map is missing entries after the failed continue: ${missing.join(", ")}`,
			);
	} finally {
		continueStreamMode = "complete";
	}

	// End-to-end proof: the healed map satisfies the next edit op. Unfixed,
	// the retry's POST / sends the stale empty map and 400s.
	chatStreamMode = "complete";
	const retry = await window.sendMessage("q-retry");
	if (retry !== true)
		throw new Error("T2: the retry send after the failed continue failed");
});
