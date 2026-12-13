/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * continue_dense_bvcv_test.js - the continue tail PUT /view 400 (plan 0105).
 *
 * User repro: after a continue generation, the tail PUT /conversations/:id/view
 * 400s with "Validation error: branch_viewed_child_variant is missing entries
 * for branching-point node(s)...", surfacing as the red "Failed to persist
 * branch navigation (HTTP 400)" footer - while the continue generation itself
 * succeeds (the assistant reply renders).
 *
 * Mechanism (dense in / dense out, bvcv.rs): the continue POST validates the
 * frontend's bvcv map against the PRE-generation tree. A childless U leaf needs
 * no entry, so the pre-op map is dense and passes (the backend's form_b relies
 * on exactly this). The generation then commits an A child under that U, making
 * it a branching point WITH children - the map the frontend holds is now
 * missing that entry. The tail PUT /view (conversation_continue.js's
 * persistViewNow) sends the stale map and the backend 400s it. The chat flow
 * avoids this by adopting the response map (conversation.js sendMessage); the
 * continue flow never did, because the continue response carried no
 * branch_viewed_child_variant at all.
 *
 * The fix (both sides): the backend's ContinueResponse carries the post-op
 * dense map (stored_dense_bvcv, same as the branch/chat responses); continueRun
 * adopts it wholesale before the tail persistViewNow. The emulated backend
 * below produces the FIXED wire shape (the continue terminal line carries the
 * post-op map), so T1 fails on the unfixed frontend (the tail PUT sends the
 * stale empty map -> 400 -> error record) and passes once continueRun adopts
 * the response map.
 *
 * T2 covers the stopped terminal path: a run stopped after a committed unit
 * leaves a committed A child, so the stale pre-continue map is missing that
 * entry too. The chat flow's stopped catch syncs before persisting (the GET
 * heals the map); the continue flow's stopped catch persisted first. T2 fails
 * on the unfixed code (error record + wrong tail payload) and passes once the
 * continue stopped catch matches the chat flow's sync-first ordering.
 *
 * Scenarios assume intra-file declaration order (Deno runs the tests of a
 * file sequentially): T1's continue mints a2 under u1 in c1, and T2 seeds u3
 * parented on that a2 (the production lineage: the continued U is the child
 * of the previous leaf).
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
// - PUT /view validates the payload's branch_viewed_child_variant the way
//   bvcv.rs does (every branching-point node with >=1 child - a user row here
//   - must have an entry), else HTTP 400 writes NOTHING. On acceptance it
//   marks everything seen and returns the echoed map.
// - POST /conversations/:id/continue validates the request's map the same way
//   (form_b's PathCheck against the PRE-generation tree), then commits the
//   run's head A node under the conversation's current leaf and streams the
//   terminal lines for the scenario's mode. The complete-mode final line
//   carries the post-op dense map (the fixed ContinueResponse shape).

const CONVERSATION_ID = "c1";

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

// Seed: the production bug's pre-generation state - a childless U leaf. The
// frontend's pre-op map is dense and empty, so the continue POST passes
// validation; the generation's A child is what breaks the tail PUT.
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

// --- Scenario knobs ---------------------------------------------------------

/**
 * The wire shape the emulated continue endpoint produces for the next
 * continue. "complete" ends with the typeless final line (the fixed
 * ContinueResponse shape, carrying the post-op dense map); "stopped" ends
 * with the stopped line, after which the committed A row honestly exists
 * (the backend commits post-unit).
 * @type {"complete" | "stopped"}
 */
let continueStreamMode = "complete";

/** The A rows the continue endpoint mints: T1 owns a2, T2 owns a3. */
let continueACounter = 1;

/** Every PUT /view payload the frontend sent, in order. */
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
		// The continue endpoint: validate the request's map against the
		// PRE-generation tree (form_b), then commit the run's head A node
		// under the conversation's current leaf and stream the terminal
		// lines. In this linear table the viewed leaf is the last row, which
		// is what form_b's selected-path walk lands on.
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
				// The fixed ContinueResponse shape: the post-op dense map.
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

// --- Helpers -----------------------------------------------------------------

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
	// Assert immediately after the op resolves: the record's deletion is
	// timer-based, so a macrotask boundary between here and the assertion
	// could race it away.
	const rec = JD.state.conversationErrors[convId];
	if (rec !== undefined) {
		throw new Error(
			`${label}: an error record surfaced: ${JSON.stringify(rec)}`,
		);
	}
}

// --- The repro -------------------------------------------------------------------

Deno.test("T1 continue from a childless U: the tail PUT /view carries the post-op dense map (no HTTP 400)", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	// Open the seeded conversation: the production bug's pre-generation
	// state, a childless U leaf.
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = CONVERSATION_ID;
	const opened = await window.syncConversation(CONVERSATION_ID);
	if (opened === false)
		throw new Error("T1: opening the seeded conversation failed");
	// Mechanism (A) precondition: the pre-op map is dense and EMPTY (the
	// childless U needs no entry), so the continue POST passes validation.
	if (stableStringify(JD.state.bvcv) !== stableStringify({}))
		throw new Error(
			`T1: the pre-op map should be dense and empty, got ${stableStringify(JD.state.bvcv)}`,
		);

	const ok = await window.continueRun("u1");
	if (ok !== true) throw new Error("T1: the continue did not succeed");

	// The production symptom: the tail PUT /view 400s because the frontend's
	// map still lacks the entry for the U node the generation just gave a
	// child. With the fix, continueRun adopted the response's post-op map
	// before persisting, so the tail PUT carries {u1: 1}.
	const lastPut = viewPutPayloads[viewPutPayloads.length - 1];
	assertPutPayload("T1 after the continue", { u1: 1 }, lastPut ?? {});
	assertNoErrorRecord("T1 after the continue", CONVERSATION_ID);
});

Deno.test("T2 stopped continue: the sync-first ordering heals the map before the tail PUT /view", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	// T2's continued U: parented on T1's continued-run A row (a2), the
	// production lineage - the continued U is the child of the previous leaf.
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
	// continueRun resolves the node from JD.state.messageById, which the GET
	// detail populates: sync so the frontend knows u3 exists (as it would
	// after any navigation-triggered sync).
	const synced = await window.syncConversation(CONVERSATION_ID);
	if (synced === false)
		throw new Error("T2: syncing the conversation with u3 failed");

	continueStreamMode = "stopped";
	try {
		const ok = await window.continueRun("u3");
		if (ok !== false)
			throw new Error("T2: the stopped continue unexpectedly succeeded");
		// The stopped generation committed an A child under u3, making u3 a
		// branching point with children. The sync-first ordering adopts the
		// healed map (the GET's bvcvMap) before the tail PUT, so the PUT
		// carries {u1: 1, u3: 1} and the backend accepts it. Persist-first
		// (the unfixed ordering) sends the stale map, missing u3 -> 400.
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
