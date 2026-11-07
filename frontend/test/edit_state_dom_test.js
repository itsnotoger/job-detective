/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * edit_state_dom_test.js — the edit-state chrome language and its
 * ownership contracts (full classic-script closure harness).
 */

// --- The self-contained classic-script-faithful harness -----------------------

const win = new HappyDomWindow();
// `window` === the global object (classic-script `window.X` assignments land
// on the global, as in the browser); `document` === this test's happy-dom
// document.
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

// --- The stub's conversation detail (the R7 seed's source of truth) -----------

/**
 * @param {number | null} activeGenerationSeq
 * @returns {object}
 */
function makeDetail(activeGenerationSeq) {
	return {
		id: CONVERSATION_ID,
		model_id: "m1",
		selected_path_variants: [
			["u1", 0],
			["a1", 1],
		],
		messages: [
			{
				id: "u1",
				conversation_id: CONVERSATION_ID,
				role: "user",
				content: [{ type: "text", text: "q" }],
				content_type: "text",
				created_at: "2026-11-01T00:00:00Z",
				parent_message_id: null,
				variant: 0,
				branch_viewed_child_variant: 1,
				run_id: null,
				stop_reason: null,
				provisional: false,
				unseen: false,
			},
			{
				id: "a1",
				conversation_id: CONVERSATION_ID,
				role: "assistant",
				content: [{ type: "text", text: "ans" }],
				content_type: "text",
				created_at: "2026-11-01T00:00:00Z",
				parent_message_id: "u1",
				variant: 1,
				branch_viewed_child_variant: 1,
				run_id: "r_a1",
				stop_reason: "end_turn",
				provisional: false,
				unseen: false,
			},
		],
		branch_viewed_child_variant: { u1: 1 },
		last_seen_revision: 1,
		updated_at: "2026-11-01T00:00:00Z",
		active_generation_seq: activeGenerationSeq,
		just_seen: [],
	};
}

/** @type {object} */
let conversationDetail = makeDetail(null);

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
	/** @type {unknown} */
	let body;
	if (path === "/") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = [];
	} else if (path === `/conversations/${CONVERSATION_ID}`) {
		body = conversationDetail;
	} else if (path === `/conversations/${CONVERSATION_ID}/applications`) {
		body = [];
	} else if (path === `/conversations/${CONVERSATION_ID}/view`) {
		/** @type {{ branch_viewed_child_variant: Record<string, number> }} */
		let sent = { branch_viewed_child_variant: {} };
		if (init && typeof init.body === "string") {
			sent = JSON.parse(init.body);
		}
		body = {
			status: "ok",
			branch_viewed_child_variant: sent.branch_viewed_child_variant,
			just_seen: [],
			unseen: false,
		};
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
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
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: a recurring 2s setTimeout that would hang the Deno test runner.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

// --- World reset + fixtures ----------------------------------------------------

function resetWorld() {
	window.cancelViewFlush();
	const s = JD.state;
	s.inflightGenerations = {};
	s.inflightOps = {};
	s.activeGenerations = {};
	s.guardBubbleFor = null;
	s.bvcv = {};
	s.staleChildren = {};
	s.justSeenNodeIds = [];
	s.messageById = {};
	s.activePath = [];
	s.activeStream = null;
	s.conversations = [];
	s.currentConversationApplicationIds = [];
	s.isFetchingConversation.value = false;
	conversationDetail = makeDetail(null);
	const messagesDiv = document.getElementById("messages");
	if (messagesDiv) messagesDiv.innerHTML = "";
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (input) input.value = CONVERSATION_ID;
}

/** @returns {JDMessage} */
function u1Msg() {
	return {
		id: "u1",
		role: "user",
		content: [{ type: "text", text: "q" }],
		content_type: "text",
		run_id: null,
		stop_reason: null,
		variant: 0,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
}
/** @returns {JDMessage} */
function a1Msg() {
	return {
		id: "a1",
		role: "assistant",
		content: [{ type: "text", text: "ans" }],
		content_type: "text",
		run_id: "r_a1",
		stop_reason: "end_turn",
		variant: 1,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
}
/** @returns {JDMessage} */
function u2Msg() {
	return {
		id: "u2",
		role: "user",
		content: [{ type: "text", text: "q2" }],
		content_type: "text",
		run_id: null,
		stop_reason: null,
		variant: 0,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
}
/** @returns {JDMessage} */
function a2Msg() {
	return {
		id: "a2",
		role: "assistant",
		content: [{ type: "text", text: "ans2" }],
		content_type: "text",
		run_id: "r_a2",
		stop_reason: "end_turn",
		variant: 2,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
}

const WRITER_SELECTOR =
	".edit-action, .delete-action, .branch-action, .continue-action, .stale-branch-btn";

/**
 * @param {Element} scope
 * @param {string} selector
 */
function requireAtLeast(scope, selector) {
	if (scope.querySelectorAll(selector).length === 0) {
		throw new Error(`precondition: expected at least one ${selector} in scope`);
	}
}

/**
 * @param {Element} scope
 * @param {boolean} expectedDisabled
 */
function assertWriters(scope, expectedDisabled) {
	const els = scope.querySelectorAll(WRITER_SELECTOR);
	if (els.length === 0) {
		throw new Error("precondition: no writer buttons found in scope");
	}
	for (const el of els) {
		const btn = /** @type {HTMLButtonElement} */ (el);
		if (btn.disabled !== expectedDisabled) {
			throw new Error(
				`FAIL: ${btn.className} expected disabled=${expectedDisabled}, got ${btn.disabled}`,
			);
		}
	}
}

/**
 * @param {Element} scope
 */
function assertForkAlwaysEnabled(scope) {
	const forks = scope.querySelectorAll(".fork-action");
	if (forks.length === 0) {
		throw new Error("precondition: no .fork-action in scope");
	}
	for (const el of forks) {
		const btn = /** @type {HTMLButtonElement} */ (el);
		if (btn.disabled !== false) {
			throw new Error(
				"FAIL: .fork-action is disabled (fork must always be enabled)",
			);
		}
	}
}

/**
 * Send-button state through typed locals: sequential comparisons on the
 * dotted refs would inherit TS literal narrowing and not type-check.
 * @param {HTMLButtonElement} btn
 * @returns {{ label: string, disabled: boolean }}
 */
function sendState(btn) {
	return {
		label: /** @type {string} */ (btn.innerText),
		disabled: btn.disabled,
	};
}

/**
 * @returns {{ aCard: HTMLDivElement, uCard: HTMLDivElement }}
 */
function mountItem1Fixture() {
	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg(), u2: u2Msg() };
	JD.state.staleChildren = { u1: 1 };
	buildTree();
	const aCard = document.createElement("div");
	attachMessageChrome(aCard, "assistant", "a1");
	messagesDiv.appendChild(aCard);
	const uCard = document.createElement("div");
	attachMessageChrome(uCard, "user", "u2");
	messagesDiv.appendChild(uCard);
	for (const cls of [
		".edit-action",
		".branch-action",
		".delete-action",
		".stale-branch-btn",
		".fork-action",
	]) {
		requireAtLeast(aCard, cls);
	}
	if (aCard.querySelector(".continue-action")) {
		throw new Error(
			"precondition: a terminal A must not carry a Continue button",
		);
	}
	for (const cls of [
		".edit-action",
		".continue-action",
		".delete-action",
		".fork-action",
	]) {
		requireAtLeast(uCard, cls);
	}
	if (uCard.querySelector(".branch-action")) {
		throw new Error(
			"precondition: a user card must not carry a Branch button by default",
		);
	}
	return { aCard, uCard };
}

// --- The six R4 items -----------------------------------------------------------

Deno.test("R4 item 1: mid-generation disabled chrome — at creation AND by the central refresh (busy = generating || inflightOps)", () => {
	resetWorld();
	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	let { aCard, uCard } = mountItem1Fixture();
	assertWriters(aCard, true);
	assertWriters(uCard, true);
	assertForkAlwaysEnabled(aCard);
	assertForkAlwaysEnabled(uCard);

	resetWorld();
	JD.state.inflightOps[CONVERSATION_ID] = true;
	({ aCard, uCard } = mountItem1Fixture());
	assertWriters(aCard, true);
	assertWriters(uCard, true);
	assertForkAlwaysEnabled(aCard);
	assertForkAlwaysEnabled(uCard);

	resetWorld();
	({ aCard, uCard } = mountItem1Fixture());
	assertWriters(aCard, false);
	assertWriters(uCard, false);

	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	window.refreshCardActionChrome();
	assertWriters(aCard, true);
	assertWriters(uCard, true);

	delete JD.state.inflightGenerations[CONVERSATION_ID];
	JD.state.inflightOps[CONVERSATION_ID] = true;
	window.refreshCardActionChrome();
	assertWriters(aCard, true);
	assertWriters(uCard, true);

	delete JD.state.inflightOps[CONVERSATION_ID];
	window.refreshCardActionChrome();
	assertWriters(aCard, false);
	assertWriters(uCard, false);
	assertForkAlwaysEnabled(aCard);
	assertForkAlwaysEnabled(uCard);
});

Deno.test("R4 item 2: fork + nav always enabled (the signed 0123 decisions — regression pins)", () => {
	resetWorld();
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg(), a2: a2Msg() };
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	buildTree();

	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	const aCard = document.createElement("div");
	attachMessageChrome(aCard, "assistant", "a1");
	messagesDiv.appendChild(aCard);
	const arrows = aCard.querySelectorAll(".v-arrow");
	if (arrows.length !== 2) {
		throw new Error(`precondition: expected 2 .v-arrow, got ${arrows.length}`);
	}

	/** @type {Array<[string, () => void]>} */
	const states = [
		["idle", () => {}],
		[
			"generating (inflightGenerations)",
			() => {
				JD.state.inflightGenerations[CONVERSATION_ID] = true;
			},
		],
		[
			"busy-not-generating (inflightOps only)",
			() => {
				JD.state.inflightOps[CONVERSATION_ID] = true;
			},
		],
	];
	for (const [label, set] of states) {
		set();
		window.refreshCardActionChrome();
		for (const el of arrows) {
			const arrow = /** @type {HTMLSpanElement} */ (el);
			if (typeof arrow.onclick !== "function") {
				throw new Error(
					`FAIL: a .v-arrow lost its handler while ${label} (nav must never be gated)`,
				);
			}
		}
		assertForkAlwaysEnabled(aCard);
		const busy = label !== "idle";
		assertWriters(aCard, busy);
		delete JD.state.inflightGenerations[CONVERSATION_ID];
		delete JD.state.inflightOps[CONVERSATION_ID];
	}

	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	navigateBranch("a1", 1);
	// biome-ignore lint/complexity/useLiteralKeys: record lookup by node id
	if (JD.state.bvcv["u1"] !== 2) {
		throw new Error(
			// biome-ignore lint/complexity/useLiteralKeys: record lookup by node id
			`FAIL: bvcv[u1] expected 2 after navigateBranch, got ${String(JD.state.bvcv["u1"])}`,
		);
	}
	const last = JD.state.activePath.length
		? JD.state.activePath[JD.state.activePath.length - 1]
		: null;
	if (last?.[0] !== "a2") {
		throw new Error(
			`FAIL: activePath leaf expected a2, got ${JSON.stringify(last)}`,
		);
	}
	if (document.querySelector('[data-msg-id=""]')) {
		throw new Error("FAIL: navigateBranch error-bubbled while generating");
	}
	window.cancelViewFlush();
});

Deno.test("R4 item 3: Send — Stop-morph while generating; disabled 'Send' when busy-not-generating", () => {
	resetWorld();
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (!sendBtn) throw new Error("precondition: #send-btn missing");

	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	window.setSendEnabled(true);
	let s = sendState(sendBtn);
	if (s.label !== "Stop") {
		throw new Error(`FAIL: generating → expected 'Stop', got '${s.label}'`);
	}
	if (s.disabled !== false) {
		throw new Error("FAIL: generating → the Stop morph must be enabled");
	}

	delete JD.state.inflightGenerations[CONVERSATION_ID];
	JD.state.activeGenerations[CONVERSATION_ID] = true;
	window.setSendEnabled(true);
	s = sendState(sendBtn);
	if (s.label !== "Stop") {
		throw new Error(
			`FAIL: server-active generation → expected 'Stop', got '${s.label}'`,
		);
	}
	if (s.disabled !== false) {
		throw new Error(
			"FAIL: server-active generation → the Stop morph must be enabled",
		);
	}

	delete JD.state.activeGenerations[CONVERSATION_ID];
	JD.state.inflightOps[CONVERSATION_ID] = true;
	window.setSendEnabled(true);
	s = sendState(sendBtn);
	if (s.label !== "Send") {
		throw new Error(
			`FAIL: busy-not-generating → expected the 'Send' label, got '${s.label}'`,
		);
	}
	if (s.disabled !== true) {
		throw new Error(
			"FAIL: busy-not-generating → Send must be disabled (one writer at a time)",
		);
	}

	delete JD.state.inflightOps[CONVERSATION_ID];
	window.setSendEnabled(true);
	s = sendState(sendBtn);
	if (s.label !== "Send" || s.disabled !== false) {
		throw new Error(
			`FAIL: idle → expected enabled 'Send', got '${s.label}' disabled=${s.disabled}`,
		);
	}
});

Deno.test("R4 item 4: guard-bubble backstop — dedup on concurrent ops; clears when the ops bit clears", () => {
	resetWorld();
	JD.state.inflightOps[CONVERSATION_ID] = true;

	window.showInflightGuard(CONVERSATION_ID);
	if (document.querySelectorAll(".inflight-guard-bubble").length !== 1) {
		throw new Error(
			"FAIL: expected exactly one .inflight-guard-bubble after the first show",
		);
	}
	if (JD.state.guardBubbleFor !== CONVERSATION_ID) {
		throw new Error(
			"FAIL: guardBubbleFor must track the conversation the bubble refers to",
		);
	}

	window.showInflightGuard(CONVERSATION_ID);
	if (document.querySelectorAll(".inflight-guard-bubble").length !== 1) {
		throw new Error(
			"FAIL: concurrent showInflightGuard must dedup (still exactly one bubble)",
		);
	}

	window.clearInflightGuard("c2");
	if (document.querySelectorAll(".inflight-guard-bubble").length !== 1) {
		throw new Error(
			"FAIL: clearInflightGuard(other) must not remove this conversation's bubble",
		);
	}
	if (JD.state.guardBubbleFor !== CONVERSATION_ID) {
		throw new Error(
			"FAIL: guardBubbleFor must be untouched by another conversation's clear",
		);
	}

	delete JD.state.inflightOps[CONVERSATION_ID];
	window.clearInflightGuard(CONVERSATION_ID);
	if (document.querySelectorAll(".inflight-guard-bubble").length !== 0) {
		throw new Error("FAIL: the bubble must clear when the ops bit clears");
	}
	if (JD.state.guardBubbleFor !== null) {
		throw new Error("FAIL: guardBubbleFor must reset to null");
	}
});

const onGenerationTerminal = /** @type {
	(conversationId: string, entry: {
		conversationId: string;
		controller: AbortController;
	}) => Promise<void>
} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["onGenerationTerminal"]
);

Deno.test("R4 item 5: R1 sole-deleter — the generation terminal deletes activeGenerations ONLY, never the session bits", async () => {
	resetWorld();
	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	JD.state.inflightOps[CONVERSATION_ID] = true;
	JD.state.activeGenerations[CONVERSATION_ID] = true;
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg() };
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	buildTree();

	await onGenerationTerminal(CONVERSATION_ID, {
		conversationId: CONVERSATION_ID,
		controller: new AbortController(),
	});

	if (JD.state.activeGenerations[CONVERSATION_ID] !== undefined) {
		throw new Error(
			"FAIL: the terminal must delete activeGenerations (the authoritative end signal survives — R1)",
		);
	}
	if (JD.state.inflightGenerations[CONVERSATION_ID] !== true) {
		throw new Error(
			"FAIL: R1 — the terminal must NOT delete inflightGenerations (the owning op's finally is the sole deleter)",
		);
	}
	if (JD.state.inflightOps[CONVERSATION_ID] !== true) {
		throw new Error("FAIL: R1 — the terminal must NOT delete inflightOps");
	}
});

Deno.test("R4 item 6: R7 no-flip on open — sync seeds activeGenerations from its OWN response, before render", async () => {
	resetWorld();
	conversationDetail = makeDetail(7);
	const result = await window.syncConversation(CONVERSATION_ID);
	if (result === false) {
		throw new Error(
			"FAIL: syncConversation returned false (stub misconfigured?)",
		);
	}

	if (JD.state.activeGenerations[CONVERSATION_ID] !== true) {
		throw new Error(
			"FAIL: R7 — sync must seed activeGenerations[conv] from its own active_generation_seq",
		);
	}

	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	const writers = messagesDiv.querySelectorAll(WRITER_SELECTOR);
	if (writers.length === 0) {
		throw new Error(
			"precondition: the sync rendered no writer buttons in #messages",
		);
	}
	for (const el of writers) {
		const btn = /** @type {HTMLButtonElement} */ (el);
		if (btn.disabled !== true) {
			throw new Error(
				`FAIL: R7 — '${btn.className}' came out ENABLED on open (the enabled→disabled flip)`,
			);
		}
	}
	assertForkAlwaysEnabled(messagesDiv);

	// A null-seq sync does NOT clear the bit — clearing is owned by the generations poll.
	conversationDetail = makeDetail(null);
	const result2 = await window.syncConversation(CONVERSATION_ID);
	if (result2 === false) {
		throw new Error("FAIL: the second syncConversation returned false");
	}
	if (JD.state.activeGenerations[CONVERSATION_ID] !== true) {
		throw new Error(
			"FAIL: R7 — a null active_generation_seq in the sync must NOT clear activeGenerations (the poll owns the clear)",
		);
	}
});

Deno.test("op-start shape: the op sets the inflight bit + gates send + cancels the pending navigation flush before the network call; finally clears the bit", async () => {
	resetWorld();
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg(), a2: a2Msg() };
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	buildTree();

	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["confirm"] = () => true;

	navigateBranch("a1", 1);
	// biome-ignore lint/complexity/useLiteralKeys: record lookup by node id
	if (JD.state.bvcv["u1"] !== 2) {
		throw new Error(
			// biome-ignore lint/complexity/useLiteralKeys: record lookup by node id
			`precondition: bvcv[u1] expected 2 after navigateBranch, got ${String(JD.state.bvcv["u1"])}`,
		);
	}

	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (!sendBtn) throw new Error("precondition: #send-btn missing");

	const detail = /** @type {Record<string, unknown>} */ (conversationDetail);
	/** @type {{ opsBit: boolean | undefined, send: { label: string, disabled: boolean } | null, viewPuts: number }} */
	const recorded = { opsBit: undefined, send: null, viewPuts: 0 };
	const priorFetch = /** @type {typeof fetch} */ (globalThis.fetch);
	globalThis.fetch = (input, init) => {
		const url =
			typeof input === "string"
				? input
				: input instanceof URL
					? input.href
					: input.url;
		const path = new URL(url).pathname;
		if (path === `/conversations/${CONVERSATION_ID}/view`) {
			recorded.viewPuts++;
		}
		if (path === `/conversations/${CONVERSATION_ID}/messages/u1`) {
			recorded.opsBit = JD.state.inflightOps[CONVERSATION_ID];
			recorded.send = sendState(sendBtn);
			return Promise.resolve(
				new Response(
					JSON.stringify({
						status: "ok",
						// biome-ignore lint/complexity/useLiteralKeys: wire-format key
						branch_viewed_child_variant: detail["branch_viewed_child_variant"],
						just_seen: [],
						unseen: false,
					}),
					{
						status: 200,
						headers: { "Content-Type": "application/json" },
					},
				),
			);
		}
		return priorFetch(input, init);
	};
	try {
		await window.deleteNode("u1");
	} finally {
		globalThis.fetch = priorFetch;
	}

	if (recorded.send === null) {
		throw new Error(
			"FAIL: the DELETE fetch never happened (recorded.send is null)",
		);
	}
	if (recorded.opsBit !== true) {
		throw new Error(
			`FAIL: inflightOps must be set before the network call (recorded ${String(recorded.opsBit)})`,
		);
	}
	if (recorded.send.label !== "Send") {
		throw new Error(
			`FAIL: busy-not-generating → expected the 'Send' label, got '${recorded.send.label}'`,
		);
	}
	if (recorded.send.disabled !== true) {
		throw new Error(
			"FAIL: busy-not-generating → Send must be disabled (one writer at a time)",
		);
	}
	if (JD.state.inflightOps[CONVERSATION_ID] !== undefined) {
		throw new Error(
			"FAIL: the op's finally must delete inflightOps (the sole deleter)",
		);
	}
	await new Promise((r) => setTimeout(r, 600));
	if (recorded.viewPuts !== 0) {
		throw new Error(
			`FAIL: the pending view flush must have been cancelled (got ${recorded.viewPuts} PUT /view)`,
		);
	}
});

Deno.test("op-start shape (branch): branchMessage sets the ops + generation bits, gates send (Stop), and cancels the pending navigation flush before the branch POST; finally clears both bits", async () => {
	resetWorld();
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg(), a2: a2Msg() };
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	buildTree();

	navigateBranch("a1", 1);
	// biome-ignore lint/complexity/useLiteralKeys: record lookup by node id
	if (JD.state.bvcv["u1"] !== 2) {
		throw new Error(
			// biome-ignore lint/complexity/useLiteralKeys: record lookup by node id
			`precondition: bvcv[u1] expected 2 after navigateBranch, got ${String(JD.state.bvcv["u1"])}`,
		);
	}

	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (!sendBtn) throw new Error("precondition: #send-btn missing");

	// The completion line is the type-less NDJSON terminal (readRunResponse) — no relayed rows, so no adoption and no ellipsis.
	/** @type {{ opsBit: boolean | undefined, genBit: boolean | undefined, send: { label: string, disabled: boolean } | null, viewPuts: number }} */
	const recorded = {
		opsBit: undefined,
		genBit: undefined,
		send: null,
		viewPuts: 0,
	};
	const priorFetch = /** @type {typeof fetch} */ (globalThis.fetch);
	globalThis.fetch = (input, init) => {
		const url =
			typeof input === "string"
				? input
				: input instanceof URL
					? input.href
					: input.url;
		const path = new URL(url).pathname;
		if (path === `/conversations/${CONVERSATION_ID}/view`) {
			recorded.viewPuts++;
		}
		if (path === `/conversations/${CONVERSATION_ID}/branch`) {
			recorded.opsBit = JD.state.inflightOps[CONVERSATION_ID];
			recorded.genBit = JD.state.inflightGenerations[CONVERSATION_ID];
			recorded.send = sendState(sendBtn);
			return new Promise((resolve) => {
				setTimeout(() => {
					resolve(
						new Response(
							JSON.stringify({
								status: "ok",
								branch_viewed_child_variant: {},
							}),
							{
								status: 200,
								headers: { "Content-Type": "application/x-ndjson" },
							},
						),
					);
				}, 700);
			});
		}
		return priorFetch(input, init);
	};
	try {
		await window.branchMessage("a1");
	} finally {
		globalThis.fetch = priorFetch;
	}

	if (recorded.send === null) {
		throw new Error(
			"FAIL: the branch POST never happened (recorded.send is null)",
		);
	}
	if (recorded.opsBit !== true) {
		throw new Error(
			`FAIL: inflightOps must be set before the branch POST (recorded ${String(recorded.opsBit)})`,
		);
	}
	if (recorded.genBit !== true) {
		throw new Error(
			`FAIL: inflightGenerations must be set before the branch POST (recorded ${String(recorded.genBit)})`,
		);
	}
	if (recorded.send.label !== "Stop") {
		throw new Error(
			`FAIL: generating → expected the 'Stop' label, got '${recorded.send.label}'`,
		);
	}
	if (recorded.send.disabled !== false) {
		throw new Error("FAIL: generating → the Stop morph must be enabled");
	}
	if (JD.state.inflightOps[CONVERSATION_ID] !== undefined) {
		throw new Error(
			"FAIL: the op's finally must delete inflightOps (the sole deleter)",
		);
	}
	if (JD.state.inflightGenerations[CONVERSATION_ID] !== undefined) {
		throw new Error(
			"FAIL: the op's finally must delete inflightGenerations (the sole deleter)",
		);
	}
	if (recorded.viewPuts !== 1) {
		throw new Error(
			`FAIL: the pending view flush must have been cancelled at the op's start (got ${recorded.viewPuts} PUT /view; exactly the completion persist is expected)`,
		);
	}
});
