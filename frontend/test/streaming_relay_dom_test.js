/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * ROOT-CAUSE REPRO (plan-0087 streaming regression): drives the live
 * streaming render path - `placeRelayedRow` (conversation.js) - with
 * realistic NDJSON wire rows, the same way the live app feeds rows from
 * `readRunResponse`/`attachStream`. The existing DOM tests bypass this path
 * entirely (they seed messageById and call renderNavigation/renderTree
 * directly), so this is the first test that exercises the actual relay.
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) is loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs - matching the other
 * DOM tests.
 *
 * Run: `deno test --config test/deno.json test/streaming_relay_dom_test.js`
 * (from frontend/).
 *
 * Captures [renderTree]/[appendMessage] console logs + DOM state on failure
 * to expose the runtime state where streamed nodes are dropped.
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

/**
 * fetch stub: valid JSON per route (init's bootstrapping hits these).
 * @param {string | Request | URL} input
 * @returns {Promise<Response>}
 */
globalThis.fetch = (input) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	const body =
		path === "/"
			? { status: "ok", provider: "test" }
			: path === "/models"
				? { models: [{ id: "m1", name: "Test Model" }] }
				: path === "/tools"
					? { bags: [] }
					: path === "/conversations"
						? []
						: path === "/applications"
							? []
							: path === "/generations"
								? { generations: [] }
								: {};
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
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

// No-op the recurring generations poll (it would hang the runner).
window.discoverActiveGenerations = async () => {};

// --- console capture -------------------------------------------------------
/** @type {Array<{ level: string, text: string }>} */
const capturedLogs = [];
const origErr = console.error;
console.log = (...args) => {
	capturedLogs.push({ level: "log", text: args.join(" ") });
};
console.error = (...args) => {
	capturedLogs.push({ level: "error", text: args.join(" ") });
};

/** @returns {string} the concatenated text of every #messages child */
const domText = () =>
	/** @type {HTMLElement} */ (document.getElementById("messages"))
		.textContent || "";

/** @returns {number} number of top-level message cards */
const cardCount = () =>
	/** @type {HTMLElement} */ (
		document.getElementById("messages")
	).querySelectorAll(":scope > .message").length;

/** @returns {string[]} the data-msg-id of every top-level card */
const cardIds = () =>
	[
		.../** @type {HTMLElement} */ (
			document.getElementById("messages")
		).querySelectorAll(":scope > .message"),
	].map((el) => el.getAttribute("data-msg-id") || "?");

/**
 * Assert the exact top-level card structure: the card count and the
 * data-msg-id sequence in DOM order. One card per active-path run - the U
 * card keyed on the U node id, the run terminal card keyed on the run's
 * final node id (appendTurn / appendRunCard). A "?" entry is the
 * data-msg-id-less in-progress ellipsis card, which placeRelayedRow appends
 * as its own top-level card when the path leaf is not an assistant card
 * (appendInProgressEllipsis, render_core.js).
 * @param {string} label
 * @param {string[]} expected - the expected data-msg-id sequence (DOM order)
 * @param {string[] | null} [actualIds] - ids captured at a mid-stream
 *   snapshot (each relay re-renders the whole DOM, so a mid-stream
 *   assertion must pass the ids captured at the snapshot point); omit to
 *   assert the live DOM (scenario end)
 */
function assertCards(label, expected, actualIds = null) {
	const ids = actualIds ?? cardIds();
	if (ids.length !== expected.length) {
		dump(
			`${label}: cardCount mismatch - expected ${expected.length} cards ${JSON.stringify(expected)}, got ${ids.length} cards ${JSON.stringify(ids)}`,
		);
		throw new Error(
			`${label}: cardCount mismatch - expected ${expected.length} cards, got ${ids.length}`,
		);
	}
	if (JSON.stringify(ids) !== JSON.stringify(expected)) {
		dump(
			`${label}: card id sequence mismatch - expected ${JSON.stringify(expected)}, got ${JSON.stringify(ids)}`,
		);
		throw new Error(
			`${label}: card id sequence mismatch - expected ${JSON.stringify(expected)}, got ${JSON.stringify(ids)}`,
		);
	}
}

/**
 * Dump captured logs + DOM for failure diagnostics.
 * @param {string} label
 */
function dump(label) {
	const lines = [
		`==== FAILURE: ${label} ====`,
		`[DOM] cards=${cardCount()} ids=${JSON.stringify(cardIds())}`,
		`[DOM] text=${JSON.stringify(domText())}`,
		`[activePath] ${JSON.stringify(JD.state.activePath)}`,
		`[messageById keys] ${JSON.stringify(Object.keys(JD.state.messageById))}`,
		`[bvcv] ${JSON.stringify(JD.state.bvcv)}`,
		`---- captured console (${capturedLogs.length}) ----`,
		...capturedLogs.map((l) => `[${l.level}] ${l.text}`),
		"==== end ====",
	];
	capturedLogs.length = 0;
	origErr(lines.join("\n"));
}

/** Reset the state + DOM between scenarios. */
function resetState() {
	JD.state.messageById = {};
	JD.state.activePath = [];
	JD.state.bvcv = {};
	JD.state.childrenByParent = new Map();
	JD.state.justSeenNodeIds = [];
	JD.state.activeGenerationRun = {};
	JD.state.activeGenerations = {};
	JD.state.inflightGenerations = {};
	/** @type {HTMLElement} */ (document.getElementById("messages")).innerHTML =
		"";
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = "c1";
	capturedLogs.length = 0;
}

/** Build a faithful JDWireMessage row (ApiConversationMessage shape). */
/**
 * @param {{ id: string, role: string, content: Array<Record<string, unknown>>, parent_id?: string|null, variant?: number, run_id?: string|null, stop_reason?: string|null, provisional?: boolean, unseen?: boolean }} spec
 * @returns {JDWireMessage}
 */
function wire(spec) {
	/** @type {JDWireMessage} */
	const row = {
		id: spec.id,
		conversation_id: "c1",
		role: spec.role,
		content: /** @type {Array<JDContentBlock>} */ (spec.content),
		created_at: null,
		parent_message_id: spec.parent_id ?? null,
		variant: spec.variant ?? 0,
		branch_viewed_child_variant: 0,
		run_id: spec.run_id ?? null,
		stop_reason: spec.stop_reason ?? null,
		provisional: spec.provisional ?? false,
		unseen: spec.unseen ?? false,
	};
	return row;
}

/** @param {string} text */
const textBlock = (text) =>
	/** @type {Record<string, unknown>} */ ({ type: "text", text });

/** Relay a list of rows in order via the live streaming path. */
/** @param {Array<JDWireMessage>} rows */
function relay(rows) {
	for (const row of rows) placeRelayedRow(row);
}

// --- Scenario 1: fresh chat, U -> A (simplest) -----------------------------
Deno.test("S1 fresh chat U->A streams into the DOM", () => {
	resetState();
	const u = wire({ id: "u1", role: "user", content: [textBlock("q")] });
	const a = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("the answer")],
		parent_id: "u1",
		variant: 1,
		run_id: "r_a1",
		stop_reason: "end_turn",
	});

	placeRelayedRow(u);
	const afterU = domText();
	placeRelayedRow(a);
	const afterA = domText();

	origErr(`[S1] after U: cards=${cardCount()} text=${JSON.stringify(afterU)}`);
	origErr(`[S1] after A: cards=${cardCount()} text=${JSON.stringify(afterA)}`);

	if (!afterU.includes("q")) {
		dump("S1: the U node text did not stream in after relaying the U row");
		throw new Error("S1: U node missing from DOM after relay");
	}
	if (!afterA.includes("the answer")) {
		dump("S1: the A node text did not stream in after relaying the A row");
		throw new Error("S1: A node missing from DOM after relay");
	}
	// One card per run: the U card (keyed u1) + the A terminal card (keyed
	// a1). After the A relay the in-progress ellipsis nests INSIDE the
	// assistant card, so it adds no top-level card.
	assertCards("S1 (U -> A)", ["u1", "a1"]);
});

// --- Scenario 2: existing conv, new chat (U1,A1) + (U2->A2) -----------------
Deno.test("S2 existing conv, follow-up chat streams the new run", () => {
	resetState();
	const u1 = wire({ id: "u1", role: "user", content: [textBlock("q1")] });
	const a1 = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("ans1")],
		parent_id: "u1",
		variant: 1,
		run_id: "r_a1",
		stop_reason: "end_turn",
	});
	placeRelayedRow(u1);
	placeRelayedRow(a1);
	const base = domText();
	origErr(`[S2] base: cards=${cardCount()} text=${JSON.stringify(base)}`);

	const u2 = wire({
		id: "u2",
		role: "user",
		content: [textBlock("q2")],
		parent_id: "a1",
	});
	const a2 = wire({
		id: "a2",
		role: "assistant",
		content: [textBlock("the follow-up answer")],
		parent_id: "u2",
		variant: 1,
		run_id: "r_a2",
		stop_reason: "end_turn",
	});

	placeRelayedRow(u2);
	const afterU2 = domText();
	placeRelayedRow(a2);
	const afterA2 = domText();

	origErr(
		`[S2] after U2: cards=${cardCount()} text=${JSON.stringify(afterU2)}`,
	);
	origErr(
		`[S2] after A2: cards=${cardCount()} text=${JSON.stringify(afterA2)}`,
	);

	if (!afterU2.includes("q2")) {
		dump("S2: the new U node did not stream in");
		throw new Error("S2: new U node missing from DOM after relay");
	}
	if (!afterA2.includes("the follow-up answer")) {
		dump("S2: the new A node did not stream in");
		throw new Error("S2: new A node missing from DOM after relay");
	}
	// Two runs in DOM order: [U1, A1] then [U2, A2] - U card + A terminal
	// card per run, in path order.
	assertCards("S2 (U1,A1,U2,A2)", ["u1", "a1", "u2", "a2"]);
});

// --- Scenario 3: tool-use chat, U -> C -> R -> A ----------------------------
Deno.test("S3 tool-use chat U->C->R->A streams the final answer", () => {
	resetState();
	const u = wire({ id: "u1", role: "user", content: [textBlock("q")] });
	const c = wire({
		id: "c1",
		role: "tool_use",
		content: [
			/** @type {Record<string, unknown>} */ ({
				type: "tool_use",
				id: "tu1",
				name: "query_sql",
				input: { query: "select 1" },
			}),
		],
		parent_id: "u1",
		variant: 1,
		run_id: "r_c1",
	});
	const r = wire({
		id: "r1",
		role: "tool_result",
		content: [
			/** @type {Record<string, unknown>} */ ({
				type: "tool_result",
				tool_use_id: "tu1",
				content: "1",
				is_error: false,
			}),
		],
		parent_id: "c1",
		variant: 0,
		run_id: "r_c1",
	});
	const a = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("tool-use final answer")],
		parent_id: "r1",
		variant: 0,
		run_id: "r_c1",
		stop_reason: "end_turn",
	});

	placeRelayedRow(u);
	const afterU = domText();
	placeRelayedRow(c);
	const afterC = domText();
	const afterCCards = cardIds();
	placeRelayedRow(r);
	const afterR = domText();
	const afterRCards = cardIds();
	placeRelayedRow(a);
	const afterA = domText();

	origErr(`[S3] after U: cards=${cardCount()} text=${JSON.stringify(afterU)}`);
	origErr(`[S3] after C: cards=${cardCount()} text=${JSON.stringify(afterC)}`);
	origErr(`[S3] after R: cards=${cardCount()} text=${JSON.stringify(afterR)}`);
	origErr(`[S3] after A: cards=${cardCount()} text=${JSON.stringify(afterA)}`);

	// C node: the tool_use block renders as a "tool call: <name>" activity
	// entry (buildActivityEntry) inside the run terminal card. The R node's
	// result must NOT be present yet - the R row has not been relayed.
	if (!afterC.includes("tool call: query_sql")) {
		dump(
			"S3: the C node's tool-call activity did not stream in after relaying the C row (run [U, C])",
		);
		throw new Error("S3: C node tool-call rendering missing from DOM");
	}
	if (afterC.includes("tool result")) {
		dump("S3: the tool result rendered before the R row was relayed");
		throw new Error(
			"S3: tool result present in DOM before the R row was relayed",
		);
	}
	// R node: the tool_result block renders as a "tool result" activity entry
	// (buildActivityEntry), and the terminal card KEEPS the C node's
	// tool-call entry (the card's body is the run's full C/R member span).
	if (!afterR.includes("tool result")) {
		dump(
			"S3: the R node's tool-result activity did not stream in after relaying the R row (run [U, C, R])",
		);
		throw new Error("S3: R node tool-result rendering missing from DOM");
	}
	if (!afterR.includes("tool call: query_sql")) {
		dump("S3: the R terminal card dropped the C node's tool-call activity");
		throw new Error("S3: tool-call activity missing from the R terminal card");
	}
	if (!afterA.includes("tool-use final answer")) {
		dump(
			"S3: the tool-use run's final A node did not stream in (the run is [U, C, R, A])",
		);
		throw new Error("S3: tool-use final A node missing from DOM after relay");
	}
	// An in-progress run terminal is keyed on its CURRENT terminal node
	// (appendRunCard): the C card after the C row, the R card after the R
	// row - so a stale/mis-keyed C card is caught at the R snapshot.
	assertCards("S3 after C", ["u1", "c1"], afterCCards);
	assertCards("S3 after R", ["u1", "r1"], afterRCards);
	// Completed run: the U card + the A terminal card (keyed a1); the C/R
	// nodes render as activity entries INSIDE the A card, not as cards.
	assertCards("S3 (U -> C -> R -> A)", ["u1", "a1"]);
});

// --- Scenario 4: user-run notice, U -> N(user-run) -> A ---------------------
Deno.test("S4 user-run notice U->N->A streams the answer", () => {
	resetState();
	const u = wire({ id: "u1", role: "user", content: [textBlock("q")] });
	const n = wire({
		id: "n1",
		role: "synthetic",
		content: [textBlock("[System notice] insight kind")],
		parent_id: "u1",
		variant: 1,
		run_id: "r_u1",
	});
	const a = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("notice answer")],
		parent_id: "n1",
		variant: 1,
		run_id: "r_a1",
		stop_reason: "end_turn",
	});

	relay([u, n, a]);
	const after = domText();
	origErr(`[S4] after all: cards=${cardCount()} text=${JSON.stringify(after)}`);

	if (!after.includes("notice answer")) {
		dump("S4: the A node behind a user-run notice did not stream in");
		throw new Error("S4: A node missing from DOM after relay");
	}
	// The user-run N renders as part of the chrome-less U card
	// (appendUserRun) - no separate N card outside developer mode - and the
	// A terminal card is keyed a1.
	assertCards("S4 (U -> N(user-run) -> A)", ["u1", "a1"]);
});

// --- Scenario 5: stale branch - provisional notice -> promoted notice + head -
Deno.test("S5 stale branch: promoted notice + new assistant head stream in", () => {
	resetState();
	const u1 = wire({ id: "u1", role: "user", content: [textBlock("q1")] });
	const a1 = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("ans1")],
		parent_id: "u1",
		variant: 1,
		run_id: "r_a1",
		stop_reason: "end_turn",
	});
	placeRelayedRow(u1);
	placeRelayedRow(a1);
	origErr(
		`[S5] base: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)}`,
	);

	// Provisional branch-flow notice (stale run): synthetic, child of u1, v2.
	const pn = wire({
		id: "pn",
		role: "synthetic",
		content: [textBlock("[System notice] branch")],
		parent_id: "u1",
		variant: 2,
		run_id: "r_pn",
		provisional: true,
	});
	adoptBranchNode(messageFromWireRow(pn), "u1", "c1");
	origErr(
		`[S5] after adopt: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)}`,
	);

	// Promoted notice (same id, provisional cleared) + new assistant head (v1
	// under the notice) - the stale-run head is a NEW child of the notice.
	const pnPromoted = wire({
		id: "pn",
		role: "synthetic",
		content: [textBlock("[System notice] branch")],
		parent_id: "u1",
		variant: 2,
		run_id: "r_pn",
		provisional: false,
	});
	const a2 = wire({
		id: "a2",
		role: "assistant",
		content: [textBlock("branch answer")],
		parent_id: "pn",
		variant: 1,
		run_id: "r_pn",
		stop_reason: "end_turn",
	});
	placeRelayedRow(pnPromoted);
	const afterNotice = domText();
	origErr(
		`[S5] after promoted notice: cards=${cardCount()} text=${JSON.stringify(afterNotice)}`,
	);
	placeRelayedRow(a2);
	const after = domText();
	origErr(
		`[S5] after head: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)} text=${JSON.stringify(after)}`,
	);

	if (!after.includes("branch answer")) {
		dump(
			"S5: the stale branch's head (assistant under the promoted notice) did not stream in",
		);
		throw new Error("S5: stale branch head missing from DOM");
	}
	// Completed run [U, N(branch), A]: the U card (u1) + the A terminal card
	// (a2), keyed on the run's final node. Mid-stream the terminal card was
	// keyed on the provisional notice ("pn") via appendRunCard; appending the
	// head re-keys it to a2 (appendTurn).
	assertCards("S5 (stale branch head under promoted notice)", ["u1", "a2"]);
});

// --- Scenario 6: quiet branch - provisional assistant promoted in place ------
Deno.test("S6 quiet branch: in-place-promoted assistant streams in", () => {
	resetState();
	const u1 = wire({ id: "u1", role: "user", content: [textBlock("q1")] });
	const a1 = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("ans1")],
		parent_id: "u1",
		variant: 1,
		run_id: "r_a1",
		stop_reason: "end_turn",
	});
	placeRelayedRow(u1);
	placeRelayedRow(a1);

	// Provisional quiet run: assistant, child of u1, v2, empty content.
	const pa = wire({
		id: "pa",
		role: "assistant",
		content: [],
		parent_id: "u1",
		variant: 2,
		run_id: "r_pa",
		stop_reason: "end_turn",
		provisional: true,
	});
	adoptBranchNode(messageFromWireRow(pa), "u1", "c1");
	origErr(
		`[S6] after adopt: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)}`,
	);

	// Promoted in place: same id, content filled, provisional cleared.
	const paPromoted = wire({
		id: "pa",
		role: "assistant",
		content: [textBlock("quiet branch answer")],
		parent_id: "u1",
		variant: 2,
		run_id: "r_pa",
		stop_reason: "end_turn",
		provisional: false,
	});
	placeRelayedRow(paPromoted);
	const after = domText();
	origErr(
		`[S6] after promote: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)} text=${JSON.stringify(after)}`,
	);

	if (!after.includes("quiet branch answer")) {
		dump(
			"S6: the quiet branch's in-place-promoted assistant did not stream in",
		);
		throw new Error("S6: quiet branch promoted assistant missing from DOM");
	}
	// The quiet branch's run is [U, A] with the assistant promoted IN PLACE
	// (same node id "pa") - so the terminal card stays keyed "pa" throughout,
	// and the in-progress ellipsis nests inside it (no "?" card).
	assertCards("S6 (in-place-promoted quiet branch)", ["u1", "pa"]);
});

// --- Scenario 7: production shape (conv 700b9575, last run) ----------------
// U -> N(user-run notice) -> C(tool_use head) -> R -> A. The N node is a
// user-run-notice branching point (run_id=r_U) whose children are the variant
// runs. The last run (v57 in production) is a tool_use-head run. Relay each
// row via placeRelayedRow, exactly as the live app feeds them, and assert the
// streamed assistant text reaches the DOM.
Deno.test("S7 production shape U->N(user-run)->C(tool_use)->R->A streams", () => {
	resetState();
	const u = wire({ id: "u1", role: "user", content: [textBlock("q")] });
	const n = wire({
		id: "n1",
		role: "synthetic",
		content: [textBlock("[System notice] insight kind")],
		parent_id: "u1",
		variant: 1,
		run_id: "r_u1",
	});
	const c = wire({
		id: "c1",
		role: "tool_use",
		content: [
			/** @type {Record<string, unknown>} */ ({
				type: "reasoning",
				text: "thinking...",
			}),
			textBlock("let me check"),
			/** @type {Record<string, unknown>} */ ({
				type: "tool_use",
				id: "tu1",
				name: "query_sql",
				input: { query: "select 1" },
			}),
		],
		parent_id: "n1",
		variant: 57,
		run_id: "r_c1",
	});
	const r = wire({
		id: "r1",
		role: "tool_result",
		content: [
			/** @type {Record<string, unknown>} */ ({
				type: "tool_result",
				tool_use_id: "tu1",
				content: "1",
				is_error: false,
			}),
		],
		parent_id: "c1",
		variant: 0,
		run_id: "r_c1",
	});
	const a = wire({
		id: "a1",
		role: "assistant",
		content: [textBlock("the final answer")],
		parent_id: "r1",
		variant: 0,
		run_id: "r_c1",
		stop_reason: "end_turn",
	});

	placeRelayedRow(u);
	origErr(
		`[S7] after U: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)}`,
	);
	placeRelayedRow(n);
	origErr(
		`[S7] after N: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)}`,
	);
	placeRelayedRow(c);
	const afterC = domText();
	origErr(
		`[S7] after C: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)} text=${JSON.stringify(afterC)}`,
	);
	placeRelayedRow(r);
	const afterR = domText();
	origErr(
		`[S7] after R: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)} text=${JSON.stringify(afterR)}`,
	);
	placeRelayedRow(a);
	const afterA = domText();
	origErr(
		`[S7] after A: cards=${cardCount()} active=${JSON.stringify(JD.state.activePath)} text=${JSON.stringify(afterA)}`,
	);

	if (!afterC.includes("let me check")) {
		dump(
			"S7: the C node's assistant text did not stream in after relaying the C row (run [U, N, C])",
		);
		throw new Error("S7: C node text missing from DOM after relay");
	}
	if (!afterA.includes("the final answer")) {
		dump(
			"S7: the A node did not stream in after relaying the A row (run [U, N, C, R, A])",
		);
		throw new Error("S7: A node missing from DOM after relay");
	}
	// One card per run: the U card (u1) + the A terminal card (a1). The
	// user-run N renders as part of the chrome-less U card (appendUserRun,
	// no separate N card outside developer mode) and the C/R nodes render as
	// activity entries INSIDE the A card.
	assertCards("S7 (production shape U -> N -> C -> R -> A)", ["u1", "a1"]);
});
