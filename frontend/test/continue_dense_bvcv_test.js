/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * Pinned regression: a childless U leaf -> continue commits an A child under
 * it -> the tail PUT /view sends the frontend's stale pre-continue map, which
 * now misses the new branching-point entry, so the backend 400s it while the
 * assistant reply still renders. Pre-fix the continue response carried no
 * branch_viewed_child_variant at all, so the continue flow never adopted a
 * post-op map; the fix adopts the response map and syncs before persisting on
 * the stopped path. T1 (complete mode) and T2 (stopped mode) pin both sides.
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

const CONVERSATION_ID = "c1";

/** @typedef {{ id: string, role: string, content: Array<Record<string, unknown>>, parent: string | null, variant: number, run_id: string | null, stop_reason: string | null, revision: number, lastSeen: number, convId: string }} StubRow */

/** @type {StubRow[]} */
const table = [];
let revisionCounter = 0;

/**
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

// Seed the childless U leaf that triggers the regression: with no children it
// needs no bvcv entry, so the continue POST passes validation.
insertRow({
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q1" }],
	parent: null,
	variant: 0,
	run_id: null,
	stop_reason: null,
	convId: CONVERSATION_ID,
});

/**
 * @type {"complete" | "stopped"}
 */
let continueStreamMode = "complete";

let continueACounter = 1;

const viewPutPayloads = /** @type {Array<Record<string, number>>} */ ([]);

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

/** @type {number} the conversations.last_seen_revision watermark */
let convWatermark = 0;

/** @type {{ id: string, title: string, kind: string }[]} */
const conversationRegistry = [
	{ id: CONVERSATION_ID, title: "Test conversation", kind: "chat" },
];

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
		// Mirrors backend form_b (continuation.rs).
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
		continueACounter++;
		const aId = `a${continueACounter + 1}`;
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
		if (continueStreamMode === "stopped") {
			lines.push(JSON.stringify({ type: "stopped", seq: 2 }));
		} else {
			const finalLine = {
				conversation_id: convId,
				run_id: `r_${aId}`,
				final_leaf: aRow,
				completed: true,
				reply: "the continuation",
				new_messages: [aRow],
				selected_path_variants: convRows
					.map((r) => [r.id, r.variant])
					.concat([[aRow.id, aRow.variant]]),
				branch_viewed_child_variant: bvcvMap(convId),
				seq: 2,
			};
			lines.push(JSON.stringify(finalLine));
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
	if (viewMatch) {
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

// No-op the generations poll (2s setInterval) - a recurring timer keeps the Deno runner alive.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

/**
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

/**
 * @param {string} label
 * @param {Record<string, number>} expected
 * @param {Record<string, number>} actual
 */
function assertPutPayload(label, expected, actual) {
	if (stableStringify(actual) !== stableStringify(expected)) {
		throw new Error(
			`${label}: tail PUT /view payload expected ${stableStringify(expected)}, got ${stableStringify(actual)}`,
		);
	}
}

/**
 * @param {string} label
 * @param {string} convId
 */
function assertNoErrorRecord(label, convId) {
	// Error-record deletion is timer-based (render_notices.js expireHeldSurface); assert immediately after the op resolves.
	const rec = JD.state.conversationErrors[convId];
	if (rec !== undefined) {
		throw new Error(
			`${label}: an error record surfaced: ${JSON.stringify(rec)}`,
		);
	}
}

Deno.test("T1 continue from a childless U: the tail PUT /view carries the post-op dense map (no HTTP 400)", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = CONVERSATION_ID;
	const opened = await window.syncConversation(CONVERSATION_ID);
	if (opened === false)
		throw new Error("T1: opening the seeded conversation failed");
	if (stableStringify(JD.state.bvcv) !== stableStringify({}))
		throw new Error(
			`T1: the pre-op map should be dense and empty, got ${stableStringify(JD.state.bvcv)}`,
		);

	const ok = await window.continueRun("u1");
	if (ok !== true) throw new Error("T1: the continue did not succeed");

	const lastPut = viewPutPayloads[viewPutPayloads.length - 1];
	assertPutPayload("T1 after the continue", { u1: 1 }, lastPut ?? {});
	assertNoErrorRecord("T1 after the continue", CONVERSATION_ID);
});

Deno.test("T2 stopped continue: the sync-first ordering heals the map before the tail PUT /view", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	insertRow({
		id: "u3",
		role: "user",
		content: [{ type: "text", text: "q-stop" }],
		parent: "a2",
		variant: 0,
		run_id: null,
		stop_reason: null,
		convId: CONVERSATION_ID,
	});
	const synced = await window.syncConversation(CONVERSATION_ID);
	if (synced === false)
		throw new Error("T2: syncing the conversation with u3 failed");

	continueStreamMode = "stopped";
	try {
		const ok = await window.continueRun("u3");
		if (ok !== false)
			throw new Error("T2: the stopped continue unexpectedly succeeded");
		const lastPut = viewPutPayloads[viewPutPayloads.length - 1];
		assertPutPayload(
			"T2 after the stopped continue",
			{ u1: 1, u3: 1 },
			lastPut ?? {},
		);
		assertNoErrorRecord("T2 after the stopped continue", CONVERSATION_ID);
	} finally {
		continueStreamMode = "complete";
	}
});
