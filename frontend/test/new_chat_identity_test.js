/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	HTMLInputElement as HappyDomHTMLInputElement,
	HTMLSelectElement as HappyDomHTMLSelectElement,
	HTMLTextAreaElement as HappyDomHTMLTextAreaElement,
	Window as HappyDomWindow,
} from "happy-dom";

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

globalThis.HTMLInputElement = /** @type {typeof HTMLInputElement} */ (
	/** @type {unknown} */ (HappyDomHTMLInputElement)
);
globalThis.HTMLSelectElement = /** @type {typeof HTMLSelectElement} */ (
	/** @type {unknown} */ (HappyDomHTMLSelectElement)
);
globalThis.HTMLTextAreaElement = /** @type {typeof HTMLTextAreaElement} */ (
	/** @type {unknown} */ (HappyDomHTMLTextAreaElement)
);
globalThis.HTMLButtonElement = /** @type {typeof HTMLButtonElement} */ (
	/** @type {unknown} */ (HappyDomHTMLButtonElement)
);

globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };
globalThis.matchMedia = () =>
	/** @type {MediaQueryList} */ (/** @type {unknown} */ ({ matches: true }));
Object.defineProperty(globalThis, "innerHeight", { value: 768 });

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

/** @typedef {{ id: string, role: string, content: Array<Record<string, unknown>>, parent: string | null, variant: number, run_id: string | null, stop_reason: string | null, revision: number, lastSeen: number, convId: string }} StubRow */

/** @type {StubRow[]} */
const table = [];
let revisionCounter = 0;

/** @param {Omit<StubRow, "revision" | "lastSeen">} row */
function insertRow(row) {
	revisionCounter++;
	table.push({ ...row, revision: revisionCounter, lastSeen: 0 });
}

/** @param {string} id */
function rowById(id) {
	const row = table.find((r) => r.id === id);
	if (!row) throw new Error(`harness: no stub row with id ${id}`);
	return row;
}

/** @param {StubRow} row */
function toWireRow(row) {
	return {
		id: row.id,
		conversation_id: row.convId,
		role: row.role,
		content: /** @type {Array<JDContentBlock>} */ (row.content),
		created_at: "2026-12-18T00:00:00Z",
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

/** @typedef {{ convId: string, uId: string, nId: string | null, aId: string, uRunId: string | null }} Mint */

/** @type {ReadableStreamDefaultController<Uint8Array>[]} */
const streamControllers = [];

/** @type {Mint[]} */
const mints = [];
let mintCounter = 0;

const encoder = new TextEncoder();

/**
 * @param {ReadableStreamDefaultController<Uint8Array>} controller
 * @param {Record<string, unknown>} line
 */
function enqueueLine(controller, line) {
	controller.enqueue(encoder.encode(`${JSON.stringify(line)}\n`));
}

/** @type {{ id: string, title: string, kind: string }[]} */
const conversationRegistry = [];

/**
 * @param {RequestInfo | URL} input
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
		/** @type {{ conversation_id?: string | null, parent_id?: string | null, message?: string, kind?: string }} */
		let sent = {};
		if (typeof init?.body === "string") {
			try {
				sent = JSON.parse(init.body);
			} catch {
				sent = {};
			}
		}
		const sentConversationId = sent.conversation_id ?? "";
		const sentKind = sent.kind ?? "";
		if (sentConversationId !== "") {
			throw new Error(
				`harness: this test only drives new-chat sends, got conversation_id ${sentConversationId}`,
			);
		}
		const isGatedKind = sentKind !== "" && sentKind !== "chat";
		mintCounter++;
		const convId = `c${mintCounter}`;
		const uId = `u${mintCounter}`;
		const nId = isGatedKind ? `n${mintCounter}` : null;
		const aId = `a${mintCounter}`;
		const uRunId = isGatedKind ? `r_${uId}` : null;
		insertRow({
			id: uId,
			role: "user",
			content: [{ type: "text", text: sent.message ?? "" }],
			parent: sent.parent_id ?? null,
			variant: 0,
			run_id: uRunId,
			stop_reason: null,
			convId,
		});
		if (nId) {
			insertRow({
				id: nId,
				role: "synthetic",
				content: [{ type: "text", text: "[System notice] gated kind" }],
				parent: uId,
				variant: 1,
				run_id: uRunId,
				stop_reason: null,
				convId,
			});
		}
		insertRow({
			id: aId,
			role: "assistant",
			content: [{ type: "text", text: "the initial response" }],
			parent: nId ?? uId,
			variant: 1,
			run_id: `r_${aId}`,
			stop_reason: null,
			convId,
		});
		mints.push({ convId, uId, nId, aId, uRunId });
		conversationRegistry.push({
			id: convId,
			title: "New chat",
			kind: sentKind || "chat",
		});
		const stream = new ReadableStream({
			/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
			start(controller) {
				streamControllers.push(controller);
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
	const applicationsMatch = path.match(
		/^\/conversations\/([^/]+)\/applications$/,
	);
	if (applicationsMatch) {
		body = [];
	} else {
		const detailMatch = path.match(/^\/conversations\/([^/]+)$/);
		if (detailMatch) {
			const convId = detailMatch[1];
			const convRows = table.filter((r) => r.convId === convId);
			const justSeen = convRows
				.filter((r) => r.revision > r.lastSeen)
				.map((r) => r.id);
			for (const r of convRows) r.lastSeen = r.revision;
			body = {
				id: convId,
				model_id: "m1",
				selected_path_variants: convRows.map((r) => [r.id, r.variant]),
				messages: convRows.map(toWireRow),
				branch_viewed_child_variant: bvcvMap(convId),
				last_seen_revision: revisionCounter,
				updated_at: "2026-12-18T00:00:00Z",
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
				revision: revisionCounter,
				last_seen_revision: revisionCounter,
				updated_at: "2026-12-18T00:00:00Z",
			}));
		} else if (path === "/generations") {
			body = { generations: [] };
		} else if (path === "/user-background") {
			body = {};
		} else if (path === "/applications") {
			body = [];
		} else {
			body = {};
		}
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

// No-op the generations poll; its setInterval keeps the runner alive.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

/**
 * @param {string} label
 * @param {() => boolean} condition
 */
async function waitForState(label, condition) {
	for (let attempt = 0; attempt < 200; attempt++) {
		if (condition()) return;
		await new Promise((r) => setTimeout(r, 0));
	}
	throw new Error(`harness: timed out waiting for ${label}`);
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

/**
 * @param {string} label
 * @param {Array<[string, boolean]>} checks - [check name, passed]
 */
function assertNoCrossChatLeak(label, checks) {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	const failed = checks.filter(([, passed]) => !passed).map(([name]) => name);
	if (failed.length === 0) return;
	const dump = [
		`==== FAILURE: ${label} ====`,
		`[failed checks] ${failed.join("; ")}`,
		`[convIdInput.value] ${JSON.stringify(convIdInput.value)}`,
		`[messageById keys] ${JSON.stringify(Object.keys(JD.state.messageById))}`,
		`[cards] ${JSON.stringify(cardIds())}`,
		`==== end ====`,
	].join("\n");
	console.error(dump);
	throw new Error(`${label}: cross-new-chat content leak\n${dump}`);
}

Deno.test("0164 Bug 3: rows from concurrent new chat #1 never render into new chat #2's viewport", async () => {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	convIdInput.value = "";
	JD.state.activePath.length = 0;
	JD.state.pendingConversationKind = undefined;

	// New chat #1.
	const sendA = window.sendMessage("chat A");
	await waitForState("new chat A's stream to open", () => {
		return streamControllers.length === 1;
	});
	const mintA = mints[0];
	if (!mintA) throw new Error("T1: no conversation was minted for chat A");

	enqueueLine(streamControllers[0], {
		type: "message",
		message: toWireRow(rowById(mintA.uId)),
		seq: 1,
	});
	await waitForState("A's U row to be placed", () => {
		return mintA.uId in JD.state.messageById;
	});
	if (convIdInput.value !== mintA.convId) {
		throw new Error(
			`T1: chat A must be adopted into the viewport, got ${JSON.stringify(convIdInput.value)}`,
		);
	}

	window.createNewConversation();
	if (convIdInput.value !== "") {
		throw new Error(
			`T1: reset must clear the conversation id, got ${JSON.stringify(convIdInput.value)}`,
		);
	}

	// New chat #2: the inflight guard must not block it (A's guard bits were
	// remapped from "" to A's id at adoption).
	const sendB = window.sendMessage("chat B");
	await waitForState("new chat B's stream to open", () => {
		return streamControllers.length === 2;
	});
	const mintB = mints[1];
	if (!mintB) throw new Error("T1: no conversation was minted for chat B");

	enqueueLine(streamControllers[0], {
		type: "message",
		message: toWireRow(rowById(mintA.aId)),
		seq: 2,
	});
	enqueueLine(streamControllers[0], {
		conversation_id: mintA.convId,
		user_message_id: mintA.uId,
		branch_viewed_child_variant: bvcvMap(mintA.convId),
		model_id: "m1",
		seq: 3,
	});
	streamControllers[0].close();
	const okA = await sendA;
	if (okA !== true) throw new Error("T1: chat A's send must report success");

	// B's stream must be closed even if an assertion below fails: an open
	// controlled stream leaves jdFetch's idle timer armed, which would hang
	// the runner for the full request timeout.
	/** @type {boolean} */
	let streamBClosed = false;
	try {
		assertNoCrossChatLeak("T1: concurrent new chats", [
			[
				"A's assistant row must not be in messageById",
				!(mintA.aId in JD.state.messageById),
			],
			[
				"A's user row must not be in messageById",
				!(mintA.uId in JD.state.messageById),
			],
			[
				"A's cards must not render in the viewport",
				!cardIds().includes(mintA.aId),
			],
			[
				"the viewport identity must not be hijacked to A",
				convIdInput.value === "",
			],
		]);

		enqueueLine(streamControllers[1], {
			type: "message",
			message: toWireRow(rowById(mintB.uId)),
			seq: 1,
		});
		await waitForState("B's U row to be placed", () => {
			return mintB.uId in JD.state.messageById;
		});
		if (convIdInput.value !== mintB.convId) {
			throw new Error(
				`T1: chat B must be adopted into the viewport, got ${JSON.stringify(convIdInput.value)}`,
			);
		}
		enqueueLine(streamControllers[1], {
			type: "message",
			message: toWireRow(rowById(mintB.aId)),
			seq: 2,
		});
		await waitForState("B's assistant head to be placed", () => {
			return mintB.aId in JD.state.messageById;
		});
		enqueueLine(streamControllers[1], {
			conversation_id: mintB.convId,
			user_message_id: mintB.uId,
			branch_viewed_child_variant: bvcvMap(mintB.convId),
			model_id: "m1",
			seq: 3,
		});
		streamControllers[1].close();
		streamBClosed = true;
		const okB = await sendB;
		if (okB !== true) throw new Error("T1: chat B's send must report success");
	} finally {
		if (!streamBClosed) streamControllers[1].close();
	}
});

Deno.test("0164 Bug 3: a reset new-chat viewport is not hijacked by the previous chat's still-streaming rows", async () => {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	window.createNewConversation();
	convIdInput.value = "";
	JD.state.activePath.length = 0;
	JD.state.pendingConversationKind = undefined;

	const sendA = window.sendMessage("chat A");
	await waitForState("the third controlled stream to open", () => {
		return streamControllers.length === 3;
	});
	const mint = mints[2];
	if (!mint) throw new Error("T2: no conversation was minted");

	enqueueLine(streamControllers[2], {
		type: "message",
		message: toWireRow(rowById(mint.uId)),
		seq: 1,
	});
	await waitForState("the U row to be placed", () => {
		return mint.uId in JD.state.messageById;
	});
	if (convIdInput.value !== mint.convId) {
		throw new Error(
			`T2: the chat must be adopted into the viewport, got ${JSON.stringify(convIdInput.value)}`,
		);
	}

	window.createNewConversation();

	/** @type {boolean} */
	let streamClosed = false;
	try {
		enqueueLine(streamControllers[2], {
			type: "message",
			message: toWireRow(rowById(mint.aId)),
			seq: 2,
		});
		enqueueLine(streamControllers[2], {
			conversation_id: mint.convId,
			user_message_id: mint.uId,
			branch_viewed_child_variant: bvcvMap(mint.convId),
			model_id: "m1",
			seq: 3,
		});
		streamControllers[2].close();
		streamClosed = true;
		const ok = await sendA;
		if (ok !== true) throw new Error("T2: the send must report success");

		assertNoCrossChatLeak("T2: reset mid-generation", [
			[
				"the assistant row must not be in messageById",
				!(mint.aId in JD.state.messageById),
			],
			[
				"the user row must not be in messageById",
				!(mint.uId in JD.state.messageById),
			],
			[
				"the cards must not render in the viewport",
				!cardIds().includes(mint.aId),
			],
			["the viewport identity must not be hijacked", convIdInput.value === ""],
		]);
	} finally {
		if (!streamClosed) streamControllers[2].close();
	}
});
