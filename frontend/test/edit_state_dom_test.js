/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * edit_state_dom_test.js — plan 0113 R4: the unified edit-state chrome
 * language (R0), its signed pins, and the R1/R7 ownership contracts, on the
 * 0115 happy-dom harness (full classic-script closure).
 *
 * The six R4 items (.plans/0113_COMPLETED_edit_state_design_language.md, line 86):
 * 1. MID-GENERATION DISABLED CHROME — with the conversation generating AND
 *    separately with ONLY the local-ops bit set (the `busy` disjunct, no
 *    generation): edit / delete / branch / continue / stale-branch-btn are
 *    `disabled` AT CREATION (the REAL attachMessageChrome) AND re-applied by
 *    the central refresh (window.refreshCardActionChrome).
 * 2. FORK + NAV ALWAYS ENABLED — the signed 0123 decisions, regression-
 *    guarded: the Fork button is never disabled in any state, and sibling
 *    navigation is not gated (the arrows keep their handlers and
 *    navigateBranch WORKS while generating).
 * 3. SEND STOP-MORPH VS DISABLED-SPLIT — generating → "Stop" (enabled);
 *    busy-but-not-generating → "Send" (disabled).
 * 4. GUARD-BUBBLE BACKSTOP — dedup on the shared bubble for concurrent ops;
 *    the bubble clears when the ops bit clears.
 * 5. R1 SOLE-DELETER DISCIPLINE — a simulated generation terminal does NOT
 *    delete the session bits (inflightGenerations / inflightOps — only the
 *    owning op's finally does); it DOES delete activeGenerations (the
 *    authoritative terminal delete survives).
 * 6. R7 NO-FLIP ON OPEN — syncConversation seeds activeGenerations[conv] =
 *    true from its OWN response's active_generation_seq != null BEFORE
 *    render, so the cards come out disabled on open (no enabled→disabled
 *    flip); a null-seq sync does NOT clear (the poll owns the clear).
 *
 * RED→GREEN: items 1, 5, 6 are RED on the pre-0113 code (the old edit/
 * delete-only chrome without the ops disjunct; the terminal that still
 * deleted the session bits; the sync without the R7 seed) — verify with the
 * scratch copy at backend/target/tmp/0113_r4_red (HEAD app files + this
 * test). Items 2, 3, 4 are GREEN-ONLY pins (0123 / 0126+0111 / 0111
 * behavior, already in HEAD — they guard against regression, not the 0113
 * delta).
 *
 * Harness: the FULL index.html classic-script closure (the same pattern as
 * s_new_chat_reset_dom_test.js — ONE indirect eval, URL-aware fetch stub,
 * no-op'd discoverActiveGenerations) because items 3, 4, 5, 6 need the REAL
 * setSendEnabled (app.js), showInflightGuard/clearInflightGuard
 * (render_notices.js), onGenerationTerminal (generations.js), and
 * syncConversation (conversation.js) in ONE shared closure. The fetch stub
 * serves a mutable `conversationDetail` for GET /conversations/c1 (the R7
 * seed's source) and echoes the dense bvcv map back on
 * PUT /conversations/c1/view (the terminal's persistViewNow).
 *
 * Part of the gate: `deno task --cwd frontend validate`.
 */

// --- The self-contained classic-script-faithful harness -----------------------

// This test's OWN happy-dom window (independent of the other DOM tests —
// `deno test --parallel` runs each file in its own process).
const win = new HappyDomWindow();
// `window` === the global object (classic-script `window.X` assignments land
// on the global, as in the browser); `document` === this test's happy-dom
// document.
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// The body is the REAL index.html `<body>` (extracted at test time), so every
// load-time `document.getElementById` ref the classic scripts make resolves.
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
 * The authoritative GET /conversations/c1 response the stub serves. Mutable:
 * the R7 test re-points it between syncs (active seq 7 → null).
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
 * URL-aware fetch stub: init's cascade (minimal valid JSON per route) plus
 * the two routes these tests drive — the conversation detail (whose
 * `active_generation_seq` is the R7 seed's source) and the view PUT (which
 * echoes the dense bvcv map back, exactly as the backend does: dense in,
 * dense out).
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

// Derive the classic-script load list from index.html itself (the source of
// truth for which scripts the app loads and in what order), rather than a
// hand-kept copy that could drift. Match every `<script src="...">` in
// document order, keep only LOCAL (scheme-less) srcs, and resolve each
// against index.html's own URL — exactly as a browser does.
const indexUrl = new URL("../index.html", import.meta.url);
const localSrcs = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)]
	.map((m) => m[1])
	.filter((src) => !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(src));
if (localSrcs.length === 0)
	throw new Error("harness: derived no local <script src> from index.html");
// app.js is the entry point (always the last <script> in index.html); guard
// that a restructure did not drop it from the derived local set.
const resolvedSrcs = localSrcs.map((src) => new URL(src, indexUrl));
if (!resolvedSrcs.some((u) => u.pathname.endsWith("/app.js")))
	throw new Error("harness: app.js (the entry point) missing from index.html");
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// ONE indirect eval = one shared lexical environment (classic-script
// fidelity: the browser resolves the cross-file `const`/`function` refs
// across this exact closure).
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll BEFORE init's microtask cascade reaches
// window.discoverActiveGenerations(): the poll is a recurring 2s setTimeout
// that would otherwise hang the Deno test runner.
window.discoverActiveGenerations = async () => {};

// Let init's fetch cascade settle (models.length > 0 for the Send-button
// tests; the sidebar list is empty).
await new Promise((r) => setTimeout(r, 10));

// --- World reset + fixtures ----------------------------------------------------

/**
 * Reset the world to a clean open-`c1` slate (each test starts fresh): the
 * three flag records, the guard, the tree state, the rendered pane, and the
 * stub's detail.
 */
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

// The fixture messages (the in-memory messageById shape).
// u1 → a1: the base two-node path (a1 is the terminal assistant head of
// run r_a1). u2: a CHILDLESS root user (its Continue button is the R0
// continue case — the run never started). a2: a second assistant variant
// under u1 (the sibling-navigation fixture).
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

// The R0 disabled set (plan 0113): everything EXCEPT Fork (a write to a NEW
// conversation) and the nav arrows (read-only).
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
 * Every writer button in scope must be in EXACTLY the expected state (the
 * precondition counts are checked separately, so a zero-match scope fails
 * loud here rather than passing vacuously).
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
 * Fork must be present and ALWAYS enabled (plan 0113 R0: a write to a NEW
 * conversation — never gated by the source conversation's busy state).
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
 * Read the send button's state through typed locals (avoids TS literal
 * narrowing of the dotted `sendBtn.innerText`/`.disabled` refs across the
 * sequential assertions).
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
 * Mount the item-1 fixture: an assistant card (edit/branch/delete/stale-
 * branch/fork — a1 is the terminal A, so no Continue) and a childless-user
 * card (edit/continue/delete/fork). staleChildren[u1] = 1 makes a1 (variant
 * 1 <= 1) STALE → the "Branch here" button.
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
	// Precondition: every R0 writer class exists where it should (a terminal
	// A carries no Continue; a user card carries no Branch — the default
	// showBranch is assistant-only).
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
	// --- Part A: AT CREATION, the conversation is GENERATING (this
	// session's generation bit) → every writer comes out disabled.
	resetWorld();
	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	let { aCard, uCard } = mountItem1Fixture();
	assertWriters(aCard, true);
	assertWriters(uCard, true);
	assertForkAlwaysEnabled(aCard);
	assertForkAlwaysEnabled(uCard);

	// --- Part B: AT CREATION, BUSY but NOT generating — ONLY the local
	// ops bit (the R0 `busy` disjunct: a local write op in flight 409s
	// nothing generation-shaped, but one writer at a time, plan 0126).
	resetWorld();
	JD.state.inflightOps[CONVERSATION_ID] = true;
	({ aCard, uCard } = mountItem1Fixture());
	assertWriters(aCard, true);
	assertWriters(uCard, true);
	assertForkAlwaysEnabled(aCard);
	assertForkAlwaysEnabled(uCard);

	// --- Part C: the CENTRAL REFRESH re-applies (the cards were created
	// IDLE — enabled — and the state changed after).
	resetWorld();
	({ aCard, uCard } = mountItem1Fixture());
	assertWriters(aCard, false); // idle at creation: enabled
	assertWriters(uCard, false);

	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	window.refreshCardActionChrome();
	assertWriters(aCard, true);
	assertWriters(uCard, true);

	// The other disjunct takes over: the generation bit clears, the ops
	// bit sets → still disabled (no gap between the two).
	delete JD.state.inflightGenerations[CONVERSATION_ID];
	JD.state.inflightOps[CONVERSATION_ID] = true;
	window.refreshCardActionChrome();
	assertWriters(aCard, true);
	assertWriters(uCard, true);

	// Both clear → the refresh re-enables (the disable is a live mirror
	// of busy, not a latch).
	delete JD.state.inflightOps[CONVERSATION_ID];
	window.refreshCardActionChrome();
	assertWriters(aCard, false);
	assertWriters(uCard, false);
	assertForkAlwaysEnabled(aCard);
	assertForkAlwaysEnabled(uCard);
});

Deno.test("R4 item 2: fork + nav always enabled (the signed 0123 decisions — regression pins)", () => {
	resetWorld();
	// u1 with two assistant variants (a1 v1, a2 v2) → the branch badge
	// carries the ◀/▶ v-arrows.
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

	// In EVERY state (idle / generating / busy-not-generating): the
	// arrows keep their handlers (the nav is read-only — never gated)
	// and Fork stays enabled.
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
		// The card was created IDLE: the state change reaches it via the
		// central refresh (item 1's contract — the creation-time chrome
		// is a snapshot, the refresh is the live mirror of busy).
		window.refreshCardActionChrome();
		for (const el of arrows) {
			// The v-arrows are <span class="v-arrow"> with a direct
			// onclick handler (NOT <button>s — no .disabled to gate).
			const arrow = /** @type {HTMLSpanElement} */ (el);
			if (typeof arrow.onclick !== "function") {
				throw new Error(
					`FAIL: a .v-arrow lost its handler while ${label} (nav must never be gated)`,
				);
			}
		}
		assertForkAlwaysEnabled(aCard);
		// The writers ARE disabled while busy (item 1's contract) — the
		// pin is that the nav and fork are the ones that are NOT.
		const busy = label !== "idle";
		assertWriters(aCard, busy);
		delete JD.state.inflightGenerations[CONVERSATION_ID];
		delete JD.state.inflightOps[CONVERSATION_ID];
	}

	// Navigation is not merely ungated — it WORKS while generating
	// (0123 Inc 2 item 3: sibling navigation is READ-ONLY).
	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	navigateBranch("a1", 1); // a1 (variant 1) → next sibling a2 (variant 2)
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
	// A navigation that error-bubbled is the contract violation the
	// read-only guarantee exists to prevent.
	if (document.querySelector('[data-msg-id=""]')) {
		throw new Error("FAIL: navigateBranch error-bubbled while generating");
	}
	// Drop the 500ms view-flush debounce before it fires (the test does
	// not want the PUT side effect).
	window.cancelViewFlush();
});

Deno.test("R4 item 3: Send — Stop-morph while generating; disabled 'Send' when busy-not-generating", () => {
	resetWorld();
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (!sendBtn) throw new Error("precondition: #send-btn missing");

	// GENERATING (this session's generation bit) → the Stop morph.
	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	window.setSendEnabled(true);
	let s = sendState(sendBtn);
	if (s.label !== "Stop") {
		throw new Error(`FAIL: generating → expected 'Stop', got '${s.label}'`);
	}
	if (s.disabled !== false) {
		throw new Error("FAIL: generating → the Stop morph must be enabled");
	}

	// GENERATING (the SERVER truth — activeGenerations, the reload case)
	// → the Stop morph too.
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

	// BUSY but NOT generating (the ops bit only — a local write op) →
	// the DISABLED-SPLIT: the "Send" label, disabled (no phantom Stop —
	// there is no generation to stop).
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

	// IDLE → enabled "Send".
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

	// A CONCURRENT op for the same conversation → dedup (the bubble is
	// shared; no second bubble, no text duplication).
	window.showInflightGuard(CONVERSATION_ID);
	if (document.querySelectorAll(".inflight-guard-bubble").length !== 1) {
		throw new Error(
			"FAIL: concurrent showInflightGuard must dedup (still exactly one bubble)",
		);
	}

	// Clearing ANOTHER conversation's guard → no-op (the bubble is
	// scoped to its conversation).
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

	// The op's finally (plan 0113 R1): the ops bit is deleted and
	// clearInflightGuard is co-located with the delete — the bubble's
	// lifetime is the ops bit's.
	delete JD.state.inflightOps[CONVERSATION_ID];
	window.clearInflightGuard(CONVERSATION_ID);
	if (document.querySelectorAll(".inflight-guard-bubble").length !== 0) {
		throw new Error("FAIL: the bubble must clear when the ops bit clears");
	}
	if (JD.state.guardBubbleFor !== null) {
		throw new Error("FAIL: guardBubbleFor must reset to null");
	}
});

// generations.js's top-level `onGenerationTerminal` is a bare global (it
// lands on globalThis via the sloppy-mode eval, like every top-level
// function declaration) — but it is NOT a window export and has no ambient
// type declaration, so the test reaches it through the typed global.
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
	// The stub serves an IDLE detail (active_generation_seq null) to the
	// terminal's sync — so it is the terminal's own delete that must
	// clear the server-truth bit, not the sync.
	// ALL THREE bits set (the op's generation bit, the op's ops bit, and
	// the server-truth bit) — the terminal must touch exactly one.
	JD.state.inflightGenerations[CONVERSATION_ID] = true;
	JD.state.inflightOps[CONVERSATION_ID] = true;
	JD.state.activeGenerations[CONVERSATION_ID] = true;
	// A rendered open conversation (the terminal persists the view and
	// syncs the still-open conversation).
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
	// Server truth: the conversation has an ACTIVE generation (the
	// reload case — the generation outlived a client disconnect).
	conversationDetail = makeDetail(7);
	const result = await window.syncConversation(CONVERSATION_ID);
	if (result === false) {
		throw new Error(
			"FAIL: syncConversation returned false (stub misconfigured?)",
		);
	}

	// The seed landed — from the sync's OWN response (the poll is
	// no-op'd in this harness; no other owner could have set it).
	if (JD.state.activeGenerations[CONVERSATION_ID] !== true) {
		throw new Error(
			"FAIL: R7 — sync must seed activeGenerations[conv] from its own active_generation_seq",
		);
	}

	// NO-FLIP: the FIRST paint already has every writer disabled (the
	// seed ran BEFORE the render — a cards-first-then-poll order would
	// paint them enabled and flip them on the next state change).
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

	// A null-seq sync does NOT clear (the poll owns the clear — the
	// terminal's authoritative delete fires on the stream's terminal
	// line; the ≤ 2s stale-disable after a generation ends is the
	// accepted B7 transient).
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
	// A rendered two-variant tree (u1 → a1/a2) so navigateBranch has a real
	// sibling to switch to — the navigation that schedules the 500ms
	// debounced view flush (VIEW_FLUSH_DELAY_MS) the op's start must cancel.
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg(), a2: a2Msg() };
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	buildTree();

	// deleteNode is role-agnostic: the seeded u1 node is the delete target.
	// Deno has no `confirm` global — accept the delete.
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["confirm"] = () => true;

	// Schedule the pending navigation flush BEFORE the op (bvcv u1: 1 → 2).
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

	// The DELETE stub: at the moment of the call, RECORD the ops bit and the
	// send gate, then resolve 200 with the harness's existing dense bvcv (the
	// post-delete syncConversation runs against the harness's GET stub). The
	// wrapper also counts PUT /view — the pending flush's only observable.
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

	// The DELETE fetch happened (the records exist before any assertion on
	// them — a fetch that never fired would fail loud here, not vacuously).
	if (recorded.send === null) {
		throw new Error(
			"FAIL: the DELETE fetch never happened (recorded.send is null)",
		);
	}
	// 1. The ops bit is set BEFORE the network call (recorded at fetch time).
	if (recorded.opsBit !== true) {
		throw new Error(
			`FAIL: inflightOps must be set before the network call (recorded ${String(recorded.opsBit)})`,
		);
	}
	// 2. The send gate shows busy-not-generating (the R4 item 3 split —
	// disabled 'Send', no Stop morph: deleteNode sets NO generation bit).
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
	// 3. The finally cleared the bit (the owning op's finally is the sole
	// deleter — R1).
	if (JD.state.inflightOps[CONVERSATION_ID] !== undefined) {
		throw new Error(
			"FAIL: the op's finally must delete inflightOps (the sole deleter)",
		);
	}
	// 4. The pending navigation flush never landed (the op's start cancelled
	// it) — outlive the 500ms debounce window so an uncancelled flush would
	// have fired and been counted.
	await new Promise((r) => setTimeout(r, 600));
	if (recorded.viewPuts !== 0) {
		throw new Error(
			`FAIL: the pending view flush must have been cancelled (got ${recorded.viewPuts} PUT /view)`,
		);
	}
});

Deno.test("op-start shape (branch): branchMessage sets the ops + generation bits, gates send (Stop), and cancels the pending navigation flush before the branch POST; finally clears both bits", async () => {
	resetWorld();
	// A rendered two-variant tree (u1 → a1/a2) so navigateBranch has a real
	// sibling to switch to — the navigation that schedules the 500ms
	// debounced view flush (VIEW_FLUSH_DELAY_MS) the op's start must cancel.
	// a1 is a messageById leaf carrying a run_id (r_a1), so branchMessage
	// resolves its run and branch point (u1) from state alone.
	JD.state.messageById = { u1: u1Msg(), a1: a1Msg(), a2: a2Msg() };
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	buildTree();

	// Schedule the pending navigation flush BEFORE the op (bvcv u1: 1 → 2).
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

	// The BRANCH stub: at the moment of the POST, RECORD both in-flight bits
	// and the send gate, then DELAY the run's completion line past the 500ms
	// view-flush debounce so the pending navigation flush would fire
	// MID-RUN if the op's start had not cancelled it. The completion line is
	// the type-less NDJSON terminal (readRunResponse) — no relayed rows, so
	// no adoption and no ellipsis in this case.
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

	// The BRANCH fetch happened (the records exist before any assertion on
	// them — a fetch that never fired would fail loud here, not vacuously).
	if (recorded.send === null) {
		throw new Error(
			"FAIL: the branch POST never happened (recorded.send is null)",
		);
	}
	// 1. Both bits are set BEFORE the network call (recorded at fetch time):
	// the ops bit AND the generation bit (a branch starts a generation).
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
	// 2. The send gate shows the Stop morph (the generation bit is set —
	// branch starts a generation — and the models are loaded, so enabled).
	if (recorded.send.label !== "Stop") {
		throw new Error(
			`FAIL: generating → expected the 'Stop' label, got '${recorded.send.label}'`,
		);
	}
	if (recorded.send.disabled !== false) {
		throw new Error("FAIL: generating → the Stop morph must be enabled");
	}
	// 3. The finally cleared BOTH bits (the owning op's finally is the sole
	// deleter — R1).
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
	// 4. The pending navigation flush never landed: the run outlived the
	// 500ms debounce window, so an uncancelled flush would have fired
	// mid-run and added a second PUT /view. Exactly ONE PUT /view is
	// expected — the op's own completion persist (persistViewNow).
	if (recorded.viewPuts !== 1) {
		throw new Error(
			`FAIL: the pending view flush must have been cancelled at the op's start (got ${recorded.viewPuts} PUT /view; exactly the completion persist is expected)`,
		);
	}
});
