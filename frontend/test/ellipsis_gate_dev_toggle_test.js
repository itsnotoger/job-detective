/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	HTMLInputElement as HappyDomHTMLInputElement,
	HTMLSelectElement as HappyDomHTMLSelectElement,
	HTMLTextAreaElement as HappyDomHTMLTextAreaElement,
	Window as HappyDomWindow,
} from "happy-dom";

// `window` === the global object (classic-script `window.X` assignments land on
// the global, as in the browser); `document` === this test's happy-dom document.
const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// The app code narrows form controls with `instanceof`, so the harness must
// expose happy-dom's own element constructors on globalThis.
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

// config.js reads window.__JD_CONFIG__; without it init() would short-circuit
// into the setup-missing connection gate and never run the fetch flow.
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

let mintCounter = 0;

/** @type {{ convId: string, uId: string, nId: string | null, aId: string, uRunId: string | null } | null} */
let lastMint = null;

/** @type {ReadableStreamDefaultController<Uint8Array> | null} */
let controlledStreamController = null;
const encoder = new TextEncoder();

/** @param {Record<string, unknown>} line */
function enqueueStreamLine(line) {
	if (!controlledStreamController)
		throw new Error("harness: no controlled chat stream is open");
	controlledStreamController.enqueue(
		encoder.encode(`${JSON.stringify(line)}\n`),
	);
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
		lastMint = { convId, uId, nId, aId, uRunId };
		conversationRegistry.push({
			id: convId,
			title: "New chat",
			kind: sentKind || "chat",
		});
		controlledStreamController = null;
		const stream = new ReadableStream({
			/** @param {ReadableStreamDefaultController<Uint8Array>} controller */
			start(controller) {
				controlledStreamController = controller;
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

// No-op the generations poll: its recurring setInterval would hang the runner.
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

/** @param {boolean} enabled */
function setDeveloperMode(enabled) {
	const cb = devModeToggle();
	cb.checked = enabled;
	cb.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("change", { bubbles: true }))
		),
	);
}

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
 * @param {boolean} expected
 */
function assertEllipsis(label, expected) {
	const present = document.querySelector("#messages .in-progress") !== null;
	if (present !== expected) {
		const dump = [
			`==== FAILURE: ${label} ====`,
			`[expected in-progress present] ${String(expected)} actual=${String(present)}`,
			`[activeGenerationRun] ${JSON.stringify(JD.state.activeGenerationRun)}`,
			`[inflightGenerations] ${JSON.stringify(JD.state.inflightGenerations)}`,
			`[activePath] ${JSON.stringify(JD.state.activePath)}`,
			`[openConvId] ${JSON.stringify(window.openConversationId())}`,
			`[cards] ${JSON.stringify(cardIds())}`,
			`==== end ====`,
		].join("\n");
		console.error(dump);
		throw new Error(`${label}: ellipsis assertion failed\n${dump}`);
	}
}

/**
 * @param {string} label
 * @param {JDConversationKind | undefined} pendingKind - the kind to arm before the send
 * @param {"afterAHead" | "afterURow" | "afterKindsNotice"} [toggleMoment] - when to flip developer mode; the default keeps the original post-A-head timing
 */
async function driveSendAndToggle(
	label,
	pendingKind,
	toggleMoment = "afterAHead",
) {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	convIdInput.value = "";
	JD.state.activePath.length = 0;
	JD.state.pendingConversationKind = pendingKind;

	const sendPromise = window.sendMessage(`send ${label}`);
	await waitForState("the controlled chat stream to open", () => {
		return controlledStreamController !== null;
	});
	const mint = lastMint;
	if (!mint) throw new Error(`${label}: no conversation was minted`);
	if (mint.uRunId !== null && pendingKind === undefined)
		throw new Error(
			`${label}: harness invariant violated, a regular-chat U row carries a run_id`,
		);
	if (mint.uRunId === null && pendingKind !== undefined)
		throw new Error(
			`${label}: harness invariant violated, a gated-kind U row carries no run_id`,
		);

	enqueueStreamLine({
		type: "message",
		message: toWireRow(rowById(mint.uId)),
		seq: 1,
	});
	await waitForState("the U row to be placed", () => {
		return mint.uId in JD.state.messageById;
	});
	if (toggleMoment === "afterURow") {
		setDeveloperMode(true);
		assertEllipsis(`${label}: the ellipsis survives the dev-mode toggle`, true);
	}
	const nId = mint.nId;
	if (nId !== null) {
		enqueueStreamLine({
			type: "message",
			message: toWireRow(rowById(nId)),
			seq: 2,
		});
		await waitForState("the kind notice to be placed", () => {
			return nId in JD.state.messageById;
		});
		if (toggleMoment === "afterKindsNotice") {
			setDeveloperMode(true);
			assertEllipsis(
				`${label}: the ellipsis survives the dev-mode toggle`,
				true,
			);
		}
	}
	enqueueStreamLine({
		type: "message",
		message: toWireRow(rowById(mint.aId)),
		seq: 3,
	});
	await waitForState("the assistant head to be placed", () => {
		return mint.aId in JD.state.messageById;
	});

	if (toggleMoment === "afterAHead") {
		setDeveloperMode(true);
		assertEllipsis(`${label}: the ellipsis survives the dev-mode toggle`, true);
	}

	enqueueStreamLine({
		conversation_id: mint.convId,
		user_message_id: mint.uId,
		branch_viewed_child_variant: bvcvMap(mint.convId),
		model_id: "m1",
		seq: 4,
	});
	if (controlledStreamController === null)
		throw new Error(`${label}: the controlled chat stream vanished`);
	controlledStreamController.close();
	controlledStreamController = null;
	const ok = await sendPromise;
	if (ok !== true)
		throw new Error(`${label}: the completed send must report success`);
	assertEllipsis(`${label}: the terminal line clears the ellipsis`, false);
	JD.state.pendingConversationKind = undefined;
}

Deno.test("T1 gated kind (import): toggling developer mode mid-generation keeps the in-progress ellipsis", async () => {
	await driveSendAndToggle("T1", "import");
});

Deno.test("T2 regular chat: toggling developer mode mid-generation keeps the in-progress ellipsis", async () => {
	await driveSendAndToggle("T2", undefined);
});

Deno.test("T3 gated kind (insight): toggling developer mode in the pre-assistant-head window keeps the in-progress ellipsis", async () => {
	await driveSendAndToggle("T3", "insight", "afterURow");
});

Deno.test("T4 gated kind (insight): toggling developer mode after the kind notice keeps the in-progress ellipsis", async () => {
	await driveSendAndToggle("T4", "insight", "afterKindsNotice");
});

Deno.test("T5 regular chat: toggling developer mode in the pre-assistant-head window keeps the in-progress ellipsis", async () => {
	await driveSendAndToggle("T5", undefined, "afterURow");
});
