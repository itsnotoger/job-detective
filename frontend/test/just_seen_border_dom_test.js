/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * just_seen_border_dom_test.js - the run-border unseen marker (plan 0132).
 *
 * User repro (2026-12-12): "receive a message, then toggle on developer
 * mode. that gives you an unseen border, when it shouldn't."
 *
 * The border is the `.message.just-seen-run` class (messages.css), applied
 * at render time by applyJustSeenBorders (tree.js) from
 * JD.state.justSeenNodeIds, filtered by justSeenCardIds' live-run guard:
 * a just-seen run that is the open conversation's active-path LEAF is
 * suppressed only WHILE the conversation is generating.
 *
 * The chat send flow (sendMessage, conversation.js) ends with its final
 * call being a GET detail sync (conversation.js:466), whose honest
 * just_seen=[the new run's nodes] is stored wholesale (conversation.js:138).
 * The renderTree inside that sync runs while inflightGenerations is still
 * set (the op's finally deletes it only afterwards, conversation.js:499),
 * so the live-run guard masks the border in the DOM. After the finally,
 * generating=false but justSeenNodeIds still holds the new run's nodes with
 * NO re-render: the latent state is exposed by the next renderTree - the
 * developer-mode toggle being the user's trigger (app.js:321).
 *
 * This test reproduces the repro end to end: it must FAIL on the unfixed
 * code (the border appears after the toggle) and PASS once the chat flow
 * is symmetrized with the continue flow (which PUTs the view before its
 * final sync, conversation_continue.js:293, ending with just_seen=[]).
 *
 * B1 covers the completed-run success path. S2 and S3 cover the two error
 * terminal paths (the RunStoppedError catch and the RunFailedError new-chat
 * adoption): they must FAIL on the unfixed code (the border appears after
 * the toggle) and PASS with the sync-first fix (conversation.js's catch
 * paths run syncConversation before persistViewIfViewed, so the PUT carries
 * the healed bvcv map and the backend accepts it, ending just_seen=[]).
 *
 * Scenarios assume intra-file declaration order (Deno runs the tests of a
 * file sequentially): B1's chat mints u2/a2 in c1, S2's mints u3/a3 in
 * c1, and S3's new chat mints c2 with u4/a4.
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
// Mirrors the backend's seen-marking so the test exercises the real
// frontend logic against honest wire behavior, not a hardcoded response:
// - every message row carries {revision, lastSeen}; unseen <=> revision >
//   lastSeen (migration 0028: fresh rows default last_seen_revision=0).
// - GET detail computes just_seen = selected path rows with revision >
//   lastSeen, THEN marks all path rows seen (conversations.rs:129-151),
//   and forces unseen=false on the response's path messages.
// - PUT /view validates the payload's branch_viewed_child_variant the way
//   the backend's dense-bvcv validator does (bvcv.rs): every
//   branching-point node with >=1 child (a user row here) must have an
//   entry, else HTTP 400 writes NOTHING. On acceptance it marks everything
//   seen and returns the newly-marked ids.
// - POST / (chat) mints the U node + A node, streams them as NDJSON
//   {type:"message"} lines, and ends with the typeless completion line.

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

// Seed: a linear conversation whose base run is fully seen (the state a
// user returning to a conversation would be in). insertRow mints fresh
// unseen rows; pin the seed's seen state (lastSeen = revision) explicitly.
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
insertRow({
	id: "a1",
	role: "assistant",
	content: [{ type: "text", text: "ans1" }],
	parent: "u1",
	variant: 1,
	run_id: "r_a1",
	stop_reason: "end_turn",
	convId: CONVERSATION_ID,
});
table[0].lastSeen = table[0].revision;
table[1].lastSeen = table[1].revision;

/** @type {number} the conversations.last_seen_revision watermark */
let convWatermark = 1;

// --- Scenario knobs ---------------------------------------------------------

/**
 * The wire shape the emulated chat endpoint produces for the next send.
 * Tests flip this to emulate the backend's honest terminal outcomes: a
 * completed run (typeless final line), a stopped run (stopped line with
 * numeric seq), and a failed run (error line carrying the conversation
 * id). Production's publish() stamps seq on every line (generation.rs).
 * @type {"complete" | "stopped" | "error"}
 */
let chatStreamMode = "complete";

/** Row ids: the seed owns u1/a1; each chat send mints the next pair. */
let mintedRowPair = 1;

/** Conversation ids: the seed owns c1; each new chat mints the next. */
let mintedConvCounter = 1;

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

	if (path === "/" && method === "POST") {
		// The chat endpoint: mint the U node (parented on the request's
		// parent_id, as production does) and the A run's head node, then
		// stream them plus the terminal line for the scenario's mode.
		let sentConversationId = "";
		let sentParentId = null;
		let sentText = "";
		if (typeof init?.body === "string") {
			try {
				const sent = JSON.parse(init.body);
				sentConversationId = sent.conversation_id ?? "";
				sentParentId = sent.parent_id ?? null;
				sentText = sent.message ?? "";
			} catch {
				sentConversationId = "";
				sentParentId = null;
				sentText = "";
			}
		}
		/** @type {string} */
		let chatConvId;
		if (!sentConversationId) {
			// New chat: the backend mints the conversation id; the U node
			// carries it (the frontend adopts it mid-stream).
			mintedConvCounter++;
			chatConvId = `c${mintedConvCounter}`;
			conversationRegistry.push({
				id: chatConvId,
				title: "New chat",
				kind: "chat",
			});
			sentParentId = null;
		} else {
			chatConvId = sentConversationId;
		}
		mintedRowPair++;
		const uId = `u${mintedRowPair}`;
		const aId = `a${mintedRowPair}`;
		insertRow({
			id: uId,
			role: "user",
			content: [{ type: "text", text: sentText }],
			parent: sentParentId,
			variant: 0,
			run_id: null,
			stop_reason: null,
			convId: chatConvId,
		});
		insertRow({
			id: aId,
			role: "assistant",
			content: [{ type: "text", text: "the follow-up answer" }],
			parent: uId,
			variant: 1,
			run_id: `r_${aId}`,
			stop_reason: chatStreamMode === "complete" ? "end_turn" : null,
			convId: chatConvId,
		});
		const uRow = toWireRow(table[table.length - 2]);
		const aRow = toWireRow(table[table.length - 1]);
		const lines = [
			JSON.stringify({ type: "message", message: uRow, seq: 1 }),
			JSON.stringify({ type: "message", message: aRow, seq: 2 }),
		];
		if (chatStreamMode === "stopped") {
			lines.push(JSON.stringify({ type: "stopped", seq: 3 }));
		} else if (chatStreamMode === "error") {
			lines.push(
				JSON.stringify({
					type: "error",
					error: "emulated provider failure",
					conversation_id: chatConvId,
					seq: 3,
				}),
			);
		} else {
			const finalLine = {
				conversation_id: chatConvId,
				user_message_id: uId,
				branch_viewed_child_variant: bvcvMap(chatConvId),
				model_id: "m1",
				seq: 3,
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
		// The backend's dense-bvcv validator (bvcv.rs) requires an entry for
		// every branching-point node with >=1 child (a user row here); a
		// missing entry is a 400 that writes nothing. A stale map (e.g. the
		// chat flow's JD.state.bvcv before the new run's U node exists in
		// it) is rejected exactly like production.
		const convRows = table.filter((r) => r.convId === convId);
		const payload = sent.branch_viewed_child_variant ?? {};
		const missing = convRows
			.filter((r) => r.role === "user")
			.filter((r) => table.some((child) => child.parent === r.id))
			.filter((r) => payload[r.id] === undefined)
			.map((r) => r.id)
			.sort();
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

/** @returns {HTMLInputElement} the developer-mode checkbox. */
function devModeToggle() {
	const el = /** @type {HTMLInputElement | null} */ (
		document.getElementById("developer-mode")
	);
	if (!el) throw new Error("harness: #developer-mode missing from the DOM");
	return el;
}

/**
 * @param {boolean} enabled
 */
function setDeveloperMode(enabled) {
	const cb = devModeToggle();
	cb.checked = enabled;
	cb.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("change", { bubbles: true }))
		),
	);
}

/** @returns {string[]} the data-msg-id of every top-level #messages card */
function cardIds() {
	const messagesEl = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	// Stray bubbles (data-msg-id="") are surfaces owned by the surface
	// registry (render_notices.js), not message cards: a full re-render
	// wipes them, so they must not leak into the card assertions.
	return [...messagesEl.querySelectorAll(":scope > .message")]
		.filter((el) => el.getAttribute("data-msg-id") !== "")
		.map((el) => el.getAttribute("data-msg-id") || "?");
}

/** @returns {string[]} the data-msg-id of every card bearing the border class */
function borderedIds() {
	const messagesEl = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	return [...messagesEl.querySelectorAll(".message.just-seen-run")].map(
		(el) => el.getAttribute("data-msg-id") || "?",
	);
}

/**
 * @param {string} label
 * @param {string[]} expectedBordered
 * @param {string[]} expectedCards
 */
function assertDom(label, expectedBordered, expectedCards) {
	const actualBordered = borderedIds();
	const actualCards = cardIds();
	if (
		JSON.stringify(actualBordered) !== JSON.stringify(expectedBordered) ||
		JSON.stringify(actualCards) !== JSON.stringify(expectedCards)
	) {
		const dump = [
			`==== FAILURE: ${label} ====`,
			`[bordered] expected=${JSON.stringify(expectedBordered)} actual=${JSON.stringify(actualBordered)}`,
			`[cards] expected=${JSON.stringify(expectedCards)} actual=${JSON.stringify(actualCards)}`,
			`[justSeenNodeIds] ${JSON.stringify(JD.state.justSeenNodeIds)}`,
			`[activePath] ${JSON.stringify(JD.state.activePath)}`,
			`[inflightGenerations] ${JSON.stringify(JD.state.inflightGenerations)}`,
			`[activeGenerations] ${JSON.stringify(JD.state.activeGenerations)}`,
			"==== end ====",
		].join("\n");
		console.error(dump);
		throw new Error(`${label}: DOM assertion failed\n${dump}`);
	}
}

// --- The repro -------------------------------------------------------------------

Deno.test("B1 receive a message via chat, then toggle developer mode: no unseen border", async () => {
	// Open the seeded conversation (the base run is fully seen).
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = CONVERSATION_ID;
	const opened = await window.syncConversation(CONVERSATION_ID);
	if (opened === false)
		throw new Error("B1: opening the seeded conversation failed");
	assertDom("B1 after opening", [], ["u1", "a1"]);

	// Repro step 1: receive a message (the chat send + streamed reply).
	const ok = await window.sendMessage("q2");
	if (ok !== true) throw new Error("B1: the chat send did not succeed");
	// The live-run guard masked the border during the send's final render;
	// the op's finally then cleared the generating bits without a re-render,
	// leaving justSeenNodeIds latent.
	assertDom(
		"B1 after the chat completes (pre-toggle)",
		[],
		["u1", "a1", "u2", "a2"],
	);

	// Repro step 2: toggle developer mode ON. This is the user's trigger:
	// handleDeveloperModeToggle re-renders the tree (app.js:321), and the
	// latent justSeenNodeIds is re-derived against generating=false.
	setDeveloperMode(true);
	assertDom(
		"B1 after toggling developer mode ON (the user repro)",
		[],
		["u1", "a1", "u2", "a2"],
	);
});

Deno.test("S2 stopped terminal path: no unseen border after the developer-mode toggle", async () => {
	// The stopped stream: the U row plus one committed assistant unit,
	// then the stopped line. The backend commits post-unit, so a run
	// stopped after a completed unit honestly has a committed A row.
	chatStreamMode = "stopped";
	try {
		// B1 leaves the seeded conversation open (convIdInput === "c1").
		const ok = await window.sendMessage("q-stop");
		if (ok !== false)
			throw new Error("S2: the stopped send unexpectedly succeeded");
		// Same latent state as B1: the stopped catch's final sync renders
		// while generating is still set (border suppressed as chrome), and
		// the op's finally clears the generating bits without a re-render.
		assertDom(
			"S2 after the stopped send (pre-toggle)",
			[],
			["u1", "a1", "u2", "a2", "u3", "a3"],
		);
		// The latent justSeenNodeIds is exposed by the next renderTree.
		setDeveloperMode(true);
		assertDom(
			"S2 after toggling developer mode ON",
			[],
			["u1", "a1", "u2", "a2", "u3", "a3"],
		);
	} finally {
		chatStreamMode = "complete";
	}
});

Deno.test("S3 failed terminal path (new chat): no unseen border after the developer-mode toggle", async () => {
	// The failed path's bare-GET asymmetry only fires for a NEW chat
	// (errorConvId !== conversationId), so start from a clean new-chat
	// state via the public control.
	window.createNewConversation();
	// The error stream: the U row plus one committed assistant unit,
	// then the error line carrying the minted conversation id (as
	// production's GenRelay.send_error does). The frontend adopts the
	// minted id mid-stream; the catch branch then syncs the error
	// conversation.
	chatStreamMode = "error";
	try {
		const ok = await window.sendMessage("q-fail");
		if (ok !== false)
			throw new Error("S3: the failed send unexpectedly succeeded");
		assertDom("S3 after the failed send (pre-toggle)", [], ["u4", "a4"]);
		// The latent justSeenNodeIds is exposed by the next renderTree.
		setDeveloperMode(true);
		assertDom("S3 after toggling developer mode ON", [], ["u4", "a4"]);
	} finally {
		chatStreamMode = "complete";
	}
});
