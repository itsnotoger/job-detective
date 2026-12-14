/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * just_seen_border_dom_test.js - run-border unseen marker regression.
 *
 * Mechanism: the chat send's final render runs while generating is still
 * set, so the live-run guard masks the just-seen border; sendMessage's
 * finally then clears inflightGenerations without a re-render, leaving
 * justSeenNodeIds latent until the next renderTree (the developer-mode
 * toggle) exposes it. Contract: these tests must FAIL on unfixed code (the
 * border appears after the toggle) and PASS once the chat flow is symmetrized
 * with the continue flow (PUT the view before the final sync, ending
 * just_seen=[]).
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

/** @param {Omit<StubRow, "revision" | "lastSeen">} row */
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

/** @param {string} convId */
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

/** @type {number} */
let convWatermark = 1;

/** @type {"complete" | "stopped" | "error"} */
let chatStreamMode = "complete";

let mintedRowPair = 1;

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

window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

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

Deno.test("B1 receive a message via chat, then toggle developer mode: no unseen border", async () => {
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = CONVERSATION_ID;
	const opened = await window.syncConversation(CONVERSATION_ID);
	if (opened === false)
		throw new Error("B1: opening the seeded conversation failed");
	assertDom("B1 after opening", [], ["u1", "a1"]);

	const ok = await window.sendMessage("q2");
	if (ok !== true) throw new Error("B1: the chat send did not succeed");
	assertDom(
		"B1 after the chat completes (pre-toggle)",
		[],
		["u1", "a1", "u2", "a2"],
	);

	setDeveloperMode(true);
	assertDom(
		"B1 after toggling developer mode ON (the user repro)",
		[],
		["u1", "a1", "u2", "a2"],
	);
});

Deno.test("S2 stopped terminal path: no unseen border after the developer-mode toggle", async () => {
	chatStreamMode = "stopped";
	try {
		// B1 leaves the seeded conversation open (convIdInput === "c1").
		const ok = await window.sendMessage("q-stop");
		if (ok !== false)
			throw new Error("S2: the stopped send unexpectedly succeeded");
		assertDom(
			"S2 after the stopped send (pre-toggle)",
			[],
			["u1", "a1", "u2", "a2", "u3", "a3"],
		);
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
	window.createNewConversation();
	chatStreamMode = "error";
	try {
		const ok = await window.sendMessage("q-fail");
		if (ok !== false)
			throw new Error("S3: the failed send unexpectedly succeeded");
		assertDom("S3 after the failed send (pre-toggle)", [], ["u4", "a4"]);
		setDeveloperMode(true);
		assertDom("S3 after toggling developer mode ON", [], ["u4", "a4"]);
	} finally {
		chatStreamMode = "complete";
	}
});
