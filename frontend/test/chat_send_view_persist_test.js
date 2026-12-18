/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * Pinned regression: sending a message from a viewed conversation and then
 * navigating away surfaced "Failed to persist branch navigation (HTTP 400)"
 * against the sending conversation once the user switched back. The chat-send
 * endpoint commits the new U row (variant 0) at send time, and the first
 * assistant row lands as the generation produces it; the instant the assistant
 * row exists, the U row is a branching point with children, so the backend's
 * dense-bvcv validator requires an entry for it. The frontend's
 * JD.state.bvcv still holds the pre-send map during generation, and
 * showConversation's outgoing persist (which runs while the id input still
 * holds the OLD conversation) PUTs that stale map, which the validator rejects
 * as missing entries; the failure is recorded under the sending conversation
 * and re-emitted when the user switches back. The send endpoint already
 * persists the correct post-send map itself (chat.rs post_op), so the outgoing
 * persist during generation is stale AND redundant: showConversation must skip
 * it while the outgoing conversation is generating.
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

const X_CONV_ID = "conv-x";
const Y_CONV_ID = "conv-y";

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
 * @returns {StubRow[]}
 */
function rowsOf(convId) {
	return table.filter((r) => r.convId === convId);
}

/**
 * @param {StubRow[]} rows
 * @returns {Map<string, Map<number, StubRow>>} parent id -> variant -> row
 */
function childrenIndex(rows) {
	/** @type {Map<string, Map<number, StubRow>>} */
	const children = new Map();
	for (const r of rows) {
		if (r.parent === null) continue;
		let childMap = children.get(r.parent);
		if (childMap === undefined) {
			childMap = new Map();
			children.set(r.parent, childMap);
		}
		childMap.set(r.variant, r);
	}
	return children;
}

/**
 * Mirror of the backend's is_branching_point (handlers/bvcv.rs).
 * @param {StubRow} row
 * @param {Map<string, StubRow>} byId
 */
function isBranchingPointRow(row, byId) {
	if (row.role === "user") return true;
	if (row.role !== "synthetic") return false;
	const parent = row.parent !== null ? byId.get(row.parent) : undefined;
	return (
		parent !== undefined &&
		parent.role === "user" &&
		row.run_id === `r_${parent.id}`
	);
}

/**
 * Mirror of the backend's dense-bvcv validator (handlers/bvcv.rs).
 * @param {string} convId
 * @param {Record<string, number>} payload
 * @returns {string | null}
 */
function validateBvcvPayload(convId, payload) {
	const rows = rowsOf(convId);
	const byId = new Map(rows.map((r) => [r.id, r]));
	const children = childrenIndex(rows);
	const nodeIds = new Set(rows.map((r) => r.id));

	const unknown = Object.keys(payload)
		.filter((k) => !nodeIds.has(k))
		.sort();
	if (unknown.length > 0) {
		return `branch_viewed_child_variant references unknown node(s) in conversation ${convId}: ${unknown.join(", ")}`;
	}

	const bpWithChildren = new Set(
		rows
			.filter((r) => children.has(r.id) && isBranchingPointRow(r, byId))
			.map((r) => r.id),
	);
	const missing = [...bpWithChildren]
		.filter((id) => payload[id] === undefined)
		.sort();
	if (missing.length > 0) {
		return `branch_viewed_child_variant is missing entries for branching-point node(s) in conversation ${convId}: ${missing.join(", ")}`;
	}

	const extra = Object.keys(payload)
		.filter((k) => !bpWithChildren.has(k))
		.sort();
	if (extra.length > 0) {
		return `branch_viewed_child_variant has entries for node(s) that are not branching-point nodes with children in conversation ${convId}: ${extra.join(", ")}`;
	}

	for (const key of Object.keys(payload).sort()) {
		const childMap = children.get(key);
		if (childMap === undefined || !childMap.has(payload[key])) {
			return `branch_viewed_child_variant[${key}] = ${payload[key]} but no child with that variant exists in conversation ${convId}`;
		}
	}
	return null;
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

insertRow({
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q1" }],
	parent: null,
	variant: 0,
	run_id: null,
	stop_reason: null,
	convId: X_CONV_ID,
});
insertRow({
	id: "a1",
	role: "assistant",
	content: [{ type: "text", text: "a1" }],
	parent: "u1",
	variant: 1,
	run_id: "r_a1",
	stop_reason: "end_turn",
	convId: X_CONV_ID,
});

/** @type {Array<{ convId: string, payload: Record<string, number> }>} */
const viewPutRequests = [];

/** @type {string[]} */
const sendPreconditionViolations = [];

/** @type {ReadableStreamDefaultController<Uint8Array> | null} */
let heldSendController = null;

const encoder = new TextEncoder();

/** @type {{ id: string, title: string, kind: string }[]} */
const conversationRegistry = [
	{ id: X_CONV_ID, title: "Sending conversation", kind: "chat" },
	{ id: Y_CONV_ID, title: "Other conversation", kind: "chat" },
];

/**
 * @param {string} message
 * @returns {Response}
 */
function validationResponse(message) {
	return new Response(
		JSON.stringify({
			error: message,
			details: `Validation error: ${message}`,
		}),
		{ status: 400, headers: { "Content-Type": "application/json" } },
	);
}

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

	if (path === "/" && method === "POST") {
		// Mirrors chat.rs persist_chat_unit0: the U row commits with variant 0
		// at send time; the first assistant row (variant 1) lands as the
		// generation produces it. The stub commits both up front so the
		// scenario is deterministic.
		/** @type {Record<string, unknown>} */
		let sent = {};
		if (typeof init?.body === "string") {
			try {
				sent = JSON.parse(init.body);
			} catch {
				sent = {};
			}
		}
		if (sent.conversation_id !== X_CONV_ID) {
			sendPreconditionViolations.push(
				`chat send targeted conversation_id ${String(sent.conversation_id)}, expected ${X_CONV_ID}`,
			);
		}
		if (sent.parent_id !== "a1") {
			sendPreconditionViolations.push(
				`chat send targeted parent_id ${String(sent.parent_id)}, expected a1`,
			);
		}
		const failure = validateBvcvPayload(
			X_CONV_ID,
			/** @type {Record<string, number>} */ (
				sent.branch_viewed_child_variant ?? {}
			),
		);
		if (failure !== null) {
			sendPreconditionViolations.push(failure);
		}
		if (sendPreconditionViolations.length > 0) {
			return Promise.resolve(validationResponse(sendPreconditionViolations[0]));
		}

		const u2 = /** @type {StubRow} */ ({
			id: "u2",
			role: "user",
			content: [{ type: "text", text: "q2" }],
			parent: "a1",
			variant: 0,
			run_id: null,
			stop_reason: null,
			revision: 0,
			lastSeen: 0,
			convId: X_CONV_ID,
		});
		insertRow(u2);
		insertRow({
			id: "a2",
			role: "assistant",
			content: [{ type: "text", text: "a2" }],
			parent: "u2",
			variant: 1,
			run_id: "r_a2",
			stop_reason: null,
			convId: X_CONV_ID,
		});

		const stream = new ReadableStream({
			start(controller) {
				heldSendController = controller;
				controller.enqueue(
					encoder.encode(
						`${JSON.stringify({
							type: "message",
							message: toWireRow(u2),
						})}\n`,
					),
				);
			},
		});
		return Promise.resolve(
			new Response(stream, {
				status: 200,
				headers: { "Content-Type": "application/json" },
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
		viewPutRequests.push({ convId, payload });
		const failure = validateBvcvPayload(convId, payload);
		if (failure !== null) {
			return Promise.resolve(validationResponse(failure));
		}
		return Promise.resolve(
			new Response(
				JSON.stringify({
					status: "ok",
					branch_viewed_child_variant: payload,
					just_seen: [],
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
		const convRows = rowsOf(convId);
		body = {
			id: convId,
			model_id: "m1",
			selected_path_variants: convRows.map((r) => [r.id, r.variant]),
			messages: convRows.map(toWireRow),
			branch_viewed_child_variant: structuralBvcv(convId),
			last_seen_revision: 0,
			updated_at: "2026-12-12T00:00:00Z",
			active_generation_seq: null,
			just_seen: [],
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
			revision: 0,
			last_seen_revision: 0,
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

/**
 * The dense map the backend would store for a conversation: an entry per
 * branching-point node with children, valued at the viewed child's variant.
 * The stub keeps it simple: user rows with exactly one child.
 * @param {string} convId
 * @returns {Record<string, number>}
 */
function structuralBvcv(convId) {
	/** @type {Record<string, number>} */
	const map = {};
	for (const row of rowsOf(convId)) {
		if (row.role !== "user") continue;
		const children = table.filter((r) => r.parent === row.id);
		if (children.length === 1) map[row.id] = children[0].variant;
	}
	return map;
}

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

Deno.test("chat send: navigating away during generation leaves no persist-failure record on the sending conversation", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}
	viewPutRequests.length = 0;
	sendPreconditionViolations.length = 0;

	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = X_CONV_ID;
	const opened = await window.syncConversation(X_CONV_ID);
	if (opened === false)
		throw new Error("opening the seeded conversation failed");
	if (stableStringify(JD.state.bvcv) !== stableStringify({ u1: 1 })) {
		throw new Error(
			`the pre-send map should be the conversation's dense map, got ${stableStringify(JD.state.bvcv)}`,
		);
	}

	// Fire the send and let it reach the backend; do NOT await it yet - the
	// generation is still in flight when the test navigates away.
	const sendPromise = window.sendMessage("q2");
	await new Promise((r) => setTimeout(r, 10));

	if (JD.state.inflightGenerations[X_CONV_ID] !== true) {
		throw new Error(
			`the send should be marked inflight, got ${JSON.stringify(JD.state.inflightGenerations)}`,
		);
	}
	if (!table.some((r) => r.convId === X_CONV_ID && r.id === "u2")) {
		throw new Error("the chat send did not commit the U row");
	}
	if (!table.some((r) => r.convId === X_CONV_ID && r.id === "a2")) {
		throw new Error("the chat send did not commit the first assistant row");
	}
	if (sendPreconditionViolations.length > 0) {
		throw new Error(
			`chat-send preconditions violated: ${sendPreconditionViolations.join("; ")}`,
		);
	}

	await window.showConversation(Y_CONV_ID, "");

	if (heldSendController === null) {
		throw new Error("the chat send never reached the backend");
	}
	heldSendController.enqueue(
		encoder.encode(
			`${JSON.stringify({
				conversation_id: X_CONV_ID,
				user_message_id: "u2",
				branch_viewed_child_variant: { u1: 1, u2: 1 },
				model_id: "m1",
			})}\n`,
		),
	);
	heldSendController.close();

	const ok = await sendPromise;
	if (ok !== true) {
		throw new Error(`the send should succeed, got ${String(ok)}`);
	}

	await window.showConversation(X_CONV_ID, "");

	const rec = JD.state.conversationErrors[X_CONV_ID];
	if (rec !== undefined) {
		throw new Error(
			`an error record surfaced against the sending conversation: ${JSON.stringify(rec)}`,
		);
	}
	for (const k of Object.keys(JD.state.conversationErrors)) {
		throw new Error(
			`an error record surfaced against ${k}: ${JSON.stringify(JD.state.conversationErrors[k])}`,
		);
	}

	const putsToX = viewPutRequests.filter((p) => p.convId === X_CONV_ID);
	if (putsToX.length !== 0) {
		throw new Error(
			`expected zero PUT /view to the sending conversation during generation, got ${putsToX.length}`,
		);
	}

	if (stableStringify(JD.state.bvcv) !== stableStringify({ u1: 1, u2: 1 })) {
		throw new Error(
			`the frontend should end on the post-send dense map, got ${stableStringify(JD.state.bvcv)}`,
		);
	}
});
