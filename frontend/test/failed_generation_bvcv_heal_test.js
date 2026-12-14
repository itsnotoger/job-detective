/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * A failed generation still commits the run's units (the backend commits
 * post-unit): a U node becomes a branching point that requires a bvcv
 * entry, but the failure catch paths never heal JD.state.bvcv, so the next
 * edit op sends the stale map and the backend 400s it. Reopening the
 * conversation self-heals this in production, which masks the gap. T1 and
 * T2 expose it in-session: after a failed generation the local map must
 * gain the committed U node's entry, and the next successful edit op must
 * carry it.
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

// --- The stateful backend emulation ------------------------------------------
//
// Wire contract: POST /, POST /conversations/:id/continue and PUT /view
// validate the dense bvcv the way bvcv.rs does; a rejected map 400s and
// writes NOTHING.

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

/**
 * The real validator lives in backend/src/handlers/bvcv.rs.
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
 * The wire shape the emulated chat endpoint produces for the next send.
 * "complete" ends with the typeless final line; "error" ends with an
 * error line.
 * @type {"complete" | "error"}
 */
let chatStreamMode = "complete";

/** @type {"complete" | "error"} */
let continueStreamMode = "complete";

let mintedRowCounter = 0;

/** @type {number} */
let newConvCounter = 0;

/** @type {number} */
let convWatermark = 0;

/** @type {{ id: string, title: string, kind: string }[]} */
const conversationRegistry = [
	{ id: "c1", title: "T1 conversation", kind: "chat" },
	{ id: "c2", title: "T2 conversation", kind: "chat" },
];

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
		// just_seen ordering invariant: compute just_seen BEFORE marking; the
		// real atomic version lives in backend/src/handlers/conversations.rs.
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

// No-op the generations poll: production polls on a timer; left active it keeps the Deno runner alive.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

Deno.test("T1 failed chat on the viewed conversation heals the local bvcv map in-session", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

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
		const missing = missingBvcvEntries("c1", JD.state.bvcv);
		if (missing.length > 0)
			throw new Error(
				`T1: the local map is missing entries after the failed chat: ${missing.join(", ")}`,
			);
	} finally {
		chatStreamMode = "complete";
	}

	const retry = await window.sendMessage("q-retry");
	if (retry !== true)
		throw new Error("T1: the retry send after the failed chat failed");
});

Deno.test("T2 failed continue on the viewed conversation heals the local bvcv map in-session", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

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
		const missing = missingBvcvEntries("c2", JD.state.bvcv);
		if (missing.length > 0)
			throw new Error(
				`T2: the local map is missing entries after the failed continue: ${missing.join(", ")}`,
			);
	} finally {
		continueStreamMode = "complete";
	}

	chatStreamMode = "complete";
	const retry = await window.sendMessage("q-retry");
	if (retry !== true)
		throw new Error("T2: the retry send after the failed continue failed");
});
