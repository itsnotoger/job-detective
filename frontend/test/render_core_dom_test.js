/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * Probes the provisional window end-to-end: the provisional node's chrome and
 * click resolve through the regular run-resolution path (no provisional
 * shortcut), in both shapes (quiet head, stale notice).
 *
 * Run: `deno test --config test/deno.json test/render_core_dom_test.js` (from frontend/).
 */

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = `<div id="messages"></div><input id="current-conversation-id" value="c1">`;

window.openConversationId = () => null;
window.isConversationGenerating = () => false;

/** @type {string[]} */
const loadedTexts = [];
// render_notices.js is a dependency of branching.js (the U11
// clearRunFailure call in navigateBranch) — the harness must load the
// real set, not a shortcut around it.
for (const file of [
	"state.js",
	"tree.js",
	"render_core.js",
	"render_notices.js",
	"branching.js",
]) {
	loadedTexts.push(
		await Deno.readTextFile(new URL(`../${file}`, import.meta.url)),
	);
}
// biome-ignore lint/security/noGlobalEval: classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

/** @type {Array<[string, number]> | null} */
let renderedPath = null;
window.renderNavigation = (_oldPath, newPath) => {
	renderedPath = newPath;
};
window.showError = () => {
	throw new Error(
		"harness: showError called — navigateBranch threw (the provisional shortcut must not)",
	);
};

/** @type {Message} */
const quietU = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const quietHead0 = {
	id: "a0",
	role: "assistant",
	content: [{ type: "text", text: "ans0" }],
	run_id: "r_a0",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const quietProvisional = {
	id: "a1",
	role: "assistant",
	content: [],
	run_id: "r_a1",
	stop_reason: null,
	variant: 2,
	parent_id: "u1",
	provisional: true,
	unseen: false,
};

/** @type {Message} */
const staleUserRunN = {
	id: "n1",
	role: "synthetic",
	content: [{ type: "text", text: "[System notice] n1" }],
	run_id: "r_u1",
	stop_reason: null,
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const staleHead0 = {
	id: "a0",
	role: "assistant",
	content: [{ type: "text", text: "ans0" }],
	run_id: "r_a0",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "n1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const staleProvisionalNotice = {
	id: "pn",
	role: "synthetic",
	content: [{ type: "text", text: "[System notice] branching" }],
	run_id: "r_pn",
	stop_reason: null,
	variant: 2,
	parent_id: "n1",
	provisional: true,
	unseen: false,
};

JD.state.messageById = { u1: quietU, a0: quietHead0, a1: quietProvisional };
JD.state.bvcv = { u1: 2 };
buildTree();

const quietCard = document.createElement("div");
attachMessageChrome(quietCard, "assistant", "a1");

JD.state.messageById = {
	u1: quietU,
	n1: staleUserRunN,
	a0: staleHead0,
	pn: staleProvisionalNotice,
};
JD.state.bvcv = { u1: 1, n1: 2 };
buildTree();

const staleCard = document.createElement("div");
attachMessageChrome(staleCard, "synthetic", "pn", { showSiblings: true });

/**
 * @param {HTMLElement} card
 * @param {string} shapeName
 */
const assertSwitcherPresent = (card, shapeName) => {
	const badge = /** @type {HTMLElement | null} */ (
		card.querySelector(".branch-badge")
	);
	if (!badge) {
		throw new Error(
			`[${shapeName}] the variant switcher (.branch-badge) must be PRESENT on a provisional node — sibling navigation must work during the provisional window`,
		);
	}
	const arrows = badge.querySelectorAll(".v-arrow");
	if (arrows.length !== 2) {
		throw new Error(
			`[${shapeName}] expected BOTH ◀ and ▶ (.v-arrow × 2) on a 2-variant provisional node — got ${arrows.length}`,
		);
	}
	if (arrows[0].textContent !== "◀" || arrows[1].textContent !== "▶") {
		throw new Error(
			`[${shapeName}] the arrows are wrong — got ${JSON.stringify(arrows[0].textContent)}/${JSON.stringify(arrows[1].textContent)}`,
		);
	}
	const label = /** @type {HTMLElement | null} */ (
		badge.querySelector(".v-label")
	);
	if (label?.textContent !== "v2/2") {
		throw new Error(
			`[${shapeName}] the v-label must read v2/2 (the viewed max variant of 2) — got ${JSON.stringify(label?.textContent ?? null)}`,
		);
	}
	const stale = card.querySelector(".stale-indicator");
	if (stale) {
		throw new Error(
			`[${shapeName}] a provisional node is always the max variant at its branch point — the stale indicator must be ABSENT`,
		);
	}
};

/**
 * @param {HTMLElement} card
 * @param {string} shapeName
 */
const assertProvisionalActions = (card, shapeName) => {
	const del = /** @type {HTMLButtonElement | null} */ (
		card.querySelector(".delete-action")
	);
	if (!del) {
		throw new Error(
			`[${shapeName}] Delete must be PRESENT on a provisional node (the escape hatch — backend-legal on a provisional row)`,
		);
	}
	if (del.disabled) {
		throw new Error(
			`[${shapeName}] Delete must be ENABLED with no live generation (the orphan-row state — the mid-flight disable is the generating gate's job)`,
		);
	}
	for (const [sel, name] of [
		[".edit-action", "Edit"],
		[".fork-action", "Fork"],
		[".continue-action", "Continue"],
		[".branch-action", "Branch"],
	]) {
		if (card.querySelector(sel)) {
			throw new Error(
				`[${shapeName}] ${name} must be ABSENT on a provisional node (400-guarded / semantically corrupt)`,
			);
		}
	}
};

Deno.test("provisional chrome (quiet head): the variant switcher is present", () => {
	assertSwitcherPresent(quietCard, "quiet");
});

Deno.test("provisional chrome (quiet head): Delete kept, the mutating chrome hidden", () => {
	assertProvisionalActions(quietCard, "quiet");
});

Deno.test("provisional chrome (stale notice): the variant switcher is present", () => {
	assertSwitcherPresent(staleCard, "stale");
});

Deno.test("provisional chrome (stale notice): Delete kept, the mutating chrome hidden", () => {
	assertProvisionalActions(staleCard, "stale");
});

Deno.test("provisional navigation (stale notice): ◀ re-points to the old sibling, no throw", () => {
	navigateBranch("pn", -1);
	if (JD.state.bvcv.n1 !== 1) {
		throw new Error(
			`bvcv at the user-run N must re-point to the viewed old sibling (a0, variant 1) — got ${JSON.stringify(JD.state.bvcv.n1)}`,
		);
	}
	if (!renderedPath) {
		throw new Error(
			"renderNavigation was not called — the navigation did not run",
		);
	}
	const last = renderedPath[renderedPath.length - 1];
	if (last[0] !== "a0" || last[1] !== 1) {
		throw new Error(
			`the new activePath must end at the old sibling (a0, v1) — got ${JSON.stringify(last)}`,
		);
	}
	cancelViewFlush();
});

Deno.test("provisional navigation (quiet head): ◀ re-points to the old sibling, no throw", () => {
	JD.state.messageById = { u1: quietU, a0: quietHead0, a1: quietProvisional };
	JD.state.bvcv = { u1: 2 };
	buildTree();
	navigateBranch("a1", -1);
	if (JD.state.bvcv.u1 !== 1) {
		throw new Error(
			`bvcv at the anchor U must re-point to the viewed old sibling (a0, variant 1) — got ${JSON.stringify(JD.state.bvcv.u1)}`,
		);
	}
	if (!renderedPath) {
		throw new Error(
			"renderNavigation was not called — the navigation did not run",
		);
	}
	const last = renderedPath[renderedPath.length - 1];
	if (last[0] !== "a0" || last[1] !== 1) {
		throw new Error(
			`the new activePath must end at the old sibling (a0, v1) — got ${JSON.stringify(last)}`,
		);
	}
	cancelViewFlush();
});

// --- X6: the attach-replay ellipsis is location-aware ---------------------------
// Gate: reapplyInProgressEllipsis (doc in types/tree.d.ts) — exercised directly, no reload/SSE.

/** @type {Message} */
const x6U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const x6Src = {
	id: "x6s",
	role: "assistant",
	content: [{ type: "text", text: "source sibling" }],
	run_id: "r_x6s",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const x6Gen = {
	id: "x6g",
	role: "assistant",
	content: [],
	run_id: "r_x6g",
	stop_reason: null,
	variant: 2,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};

Deno.test("X6 gate: the ellipsis lands only on the generating branch, not the viewed source sibling", () => {
	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	messagesDiv.innerHTML = "";

	JD.state.messageById = { u1: x6U, x6s: x6Src, x6g: x6Gen };
	JD.state.bvcv = { u1: 1 };
	buildTree();
	window.openConversationId = () => "c1";
	window.isConversationGenerating = () => true;
	JD.state.activeGenerationRun.c1 = { runId: "r_x6g" };

	JD.state.activePath = [
		["u1", 0],
		["x6s", 1],
	];
	window.reapplyInProgressEllipsis();
	if (messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"X6: viewing the source (non-max) sibling must NOT show the in-pane ellipsis — the gate is location-aware (this is the pre-fix misplacement)",
		);
	}

	JD.state.activePath = [
		["u1", 0],
		["x6g", 2],
	];
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"X6: viewing the generating (max) branch MUST show the in-pane ellipsis (the ellipsis belongs only on the generating branch)",
		);
	}

	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

/** @type {Message} */
const g7u = {
	id: "g7u",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const g7a = {
	id: "g7a",
	role: "assistant",
	content: [{ type: "text", text: "v1 answer" }],
	run_id: "r_g7a",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "g7u",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const g7u2 = {
	id: "g7u2",
	role: "user",
	content: [{ type: "text", text: "follow-up" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: "g7a",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const g7a2 = {
	id: "g7a2",
	role: "assistant",
	content: [{ type: "text", text: "deep v1 leaf" }],
	run_id: "r_g7a2",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "g7u2",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const g7b = {
	id: "g7b",
	role: "assistant",
	content: [],
	run_id: "r_g7b",
	stop_reason: null,
	variant: 2,
	parent_id: "g7u",
	provisional: true,
	unseen: false,
};

Deno.test("X7 gate (0131): no ghost at an unrelated single-variant tail; the generating tail re-applies pre- AND post-promotion", () => {
	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	messagesDiv.innerHTML = "";

	JD.state.messageById = {
		g7u: g7u,
		g7a: g7a,
		g7u2: g7u2,
		g7a2: g7a2,
		g7b: g7b,
	};
	JD.state.bvcv = { g7u: 1, g7a: 1, g7u2: 1 };
	buildTree();
	window.openConversationId = () => "c1";
	window.isConversationGenerating = () => true;
	JD.state.activeGenerationRun.c1 = { runId: "r_g7b" };

	JD.state.activePath = [
		["g7u", 0],
		["g7a", 1],
		["g7u2", 0],
		["g7a2", 1],
	];
	window.reapplyInProgressEllipsis();
	if (messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"X7: an unrelated single-variant tail must NOT show the in-pane ellipsis while another run generates (the reported ghost — the pre-0131 max-variant proxy evaluated 1 === 1 at the tail's own branch point)",
		);
	}

	messagesDiv.innerHTML = "";
	JD.state.activePath = [
		["g7u", 0],
		["g7b", 2],
	];
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"X7: the generating tail (pre-promotion, provisional head) MUST show the in-pane ellipsis",
		);
	}

	g7b.provisional = false;
	g7b.content = [{ type: "text", text: "streaming…" }];
	messagesDiv.innerHTML = "";
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"X7: the generating tail (post-promotion, streaming) MUST still show the in-pane ellipsis",
		);
	}

	g7b.provisional = true;
	g7b.content = [];
	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

// --- D4 (0147): the send's provisional ellipsis derives from reload-
// surviving data, not the send-time-only bits -------------------------------
// A send (chat) learns no run identity before the first real message: the
// backend U row's run_id is NULL and the assistant node is persisted only
// with the first assistant message. After a reload the send-time bits are
// gone and the replay never seeds a run identity (there is no node to carry
// one) - so the gate must derive the provisional from what survives: the
// path reconstructed from the DB snapshot (which ends at the send's anchor
// U) and the server's active-generation set.

/** @type {Message} */
const d4U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d4a = {
	id: "d4a",
	role: "assistant",
	content: [{ type: "text", text: "answer (viewed)" }],
	run_id: "r_d4a",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d4b = {
	id: "d4b",
	role: "assistant",
	content: [{ type: "text", text: "answer (sibling)" }],
	run_id: "r_d4b",
	stop_reason: "end_turn",
	variant: 2,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d4Anchor = {
	id: "d4u",
	role: "user",
	content: [{ type: "text", text: "the send" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: "d4a",
	provisional: false,
	unseen: false,
};

Deno.test("D4 (navigate-back): with the send-time bits gone, the ellipsis restores when navigating back to the generating branch", () => {
	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	messagesDiv.innerHTML = "";

	// The post-reload state: the path reconstructed from the DB ends at the
	// send's anchor U (run_id NULL); the server says the conversation is
	// generating; the send-time bits and the run identity are all empty (the
	// chat replay never seeds a run id - no provisional node to carry one).
	JD.state.messageById = { u1: d4U, d4a: d4a, d4b: d4b, d4u: d4Anchor };
	JD.state.bvcv = { u1: 1, d4a: 1 };
	buildTree();
	window.openConversationId = () => "c1";
	window.isConversationGenerating = () => true;
	JD.state.inflightGenerations = {};
	JD.state.activeGenerationRun = {};
	// The poll's anchor_node: the send's anchor U (d4u) is the node id the
	// identity gate compares the visible tail against.
	JD.state.activeGenerationAnchor = { c1: "d4u" };
	JD.state.activePath = [
		["u1", 0],
		["d4a", 1],
		["d4u", 0],
	];

	// Navigate to the completed sibling: the ellipsis must not land there.
	navigateBranch("d4a", 1);
	cancelViewFlush();
	if (!renderedPath) {
		throw new Error(
			"D4 (i): renderNavigation was not called - the navigation did not run",
		);
	}
	const away = renderedPath[renderedPath.length - 1];
	if (away[0] !== "d4b" || away[1] !== 2) {
		throw new Error(
			`D4 (i): navigation must land on the sibling (d4b, v2) - got ${JSON.stringify(away)}`,
		);
	}
	window.reapplyInProgressEllipsis(); // renderNavigation's chokepoint (tree.js)
	if (messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"D4 (i): viewing the completed sibling mid-flight must NOT show the in-pane ellipsis (sibling suppression)",
		);
	}

	// Navigate back to the generating branch: the ellipsis MUST restore.
	navigateBranch("d4b", -1);
	cancelViewFlush();
	if (!renderedPath) {
		throw new Error(
			"D4 (ii): renderNavigation was not called - the navigation did not run",
		);
	}
	const back = renderedPath[renderedPath.length - 1];
	if (back[0] !== "d4u" || back[1] !== 0) {
		throw new Error(
			`D4 (ii): navigation back must land on the send's anchor U (d4u) - got ${JSON.stringify(back)}`,
		);
	}
	window.reapplyInProgressEllipsis(); // renderNavigation's chokepoint (tree.js)
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"D4 (ii): navigating back to the generating branch MUST restore the in-pane ellipsis - it derives from reload-surviving data (the DB path ending at the send's anchor U + the server's active-generation set), not the send-time-only bits",
		);
	}

	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	delete JD.state.activeGenerationAnchor.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

/** @type {Message} */
const x9U = {
	id: "x9u",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const x9A = {
	id: "x9a",
	role: "assistant",
	content: [{ type: "text", text: "answer" }],
	run_id: "r_x9a",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "x9u",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const x9U2 = {
	id: "x9u2",
	role: "user",
	content: [{ type: "text", text: "the send" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: "x9a",
	provisional: false,
	unseen: false,
};

Deno.test("D4 (reconnect): a fresh render on the generating branch shows the ellipsis from reload-surviving data alone", () => {
	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	messagesDiv.innerHTML = "";

	// Fresh page state after a reload mid-send: the path is reconstructed from
	// the DB snapshot (the U row is committed before the run starts, so the
	// path ends at the send's anchor U - run_id NULL); the server's
	// active-generation set is seeded by the sync/poll; the send-time bits and
	// the run identity are empty (the chat replay never seeds a run id).
	JD.state.messageById = { x9u: x9U, x9a: x9A, x9u2: x9U2 };
	JD.state.bvcv = { x9u: 1, x9a: 1 };
	buildTree();
	window.openConversationId = () => "c1";
	window.isConversationGenerating = () => true;
	JD.state.inflightGenerations = {};
	JD.state.activeGenerationRun = {};
	// The poll's anchor_node: the send's anchor U (x9u2) is the node id the
	// identity gate compares the visible tail against.
	JD.state.activeGenerationAnchor = { c1: "x9u2" };
	JD.state.activePath = [
		["x9u", 0],
		["x9a", 1],
		["x9u2", 0],
	];
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"D4 (reconnect): a fresh render on the generating branch MUST show the in-pane ellipsis - it derives from the DB path ending at the send's anchor U (run_id NULL) + the server's active-generation set, not the send-time-only bits (gone on reload)",
		);
	}

	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	delete JD.state.activeGenerationAnchor.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

// --- D5 (0147): the ellipsis is the anchor id, not the shape ----------------
// The D4 shape gate (a user tail with run_id NULL) fires on ANY sibling whose
// tail is a childless U, not just the live send's anchor. The fix carries the
// generation's ANCHOR NODE ID on the wire (the poll's anchor_node) and makes
// the gate pure identity: tail.id === activeGenerationAnchor[convId]. A
// sibling ending in a childless U is NOT the anchor, so it gets no ellipsis.

/** @type {Message} */
const d5U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d5a = {
	id: "d5a",
	role: "assistant",
	content: [{ type: "text", text: "answer (anchor branch)" }],
	run_id: "r_d5a",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d5Anchor = {
	id: "d5anchor",
	role: "user",
	content: [{ type: "text", text: "the send" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: "d5a",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d5b = {
	id: "d5b",
	role: "assistant",
	content: [{ type: "text", text: "answer (sibling branch)" }],
	run_id: "r_d5b",
	stop_reason: "end_turn",
	variant: 2,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const d5Sib = {
	id: "d5sib",
	role: "user",
	content: [{ type: "text", text: "sibling tail" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: "d5b",
	provisional: false,
	unseen: false,
};

Deno.test("D5 (anchor identity): a sibling ending in a childless U (run_id NULL) is NOT the anchor and gets no ellipsis", () => {
	const messagesDiv = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	messagesDiv.innerHTML = "";

	// The anchor branch (u1 -> d5a -> d5anchor) is the send's own branch: its
	// tail d5anchor is the anchor U (run_id NULL). The sibling branch
	// (u1 -> d5b -> d5sib) ends in ANOTHER childless U (d5sib, run_id NULL),
	// the exact shape the D4 heuristic mistook for the anchor.
	JD.state.messageById = {
		u1: d5U,
		d5a: d5a,
		d5b: d5b,
		d5anchor: d5Anchor,
		d5sib: d5Sib,
	};
	JD.state.bvcv = { u1: 1 };
	buildTree();
	window.openConversationId = () => "c1";
	window.isConversationGenerating = () => true;
	JD.state.inflightGenerations = {};
	JD.state.activeGenerationRun = {};
	// The poll's anchor_node: d5anchor is the send's anchor U, the ONLY node
	// the identity gate may put an ellipsis on.
	JD.state.activeGenerationAnchor = { c1: "d5anchor" };
	JD.state.activePath = [
		["u1", 0],
		["d5a", 1],
		["d5anchor", 0],
	];

	// (i) On the anchor branch: the tail IS the anchor, so the ellipsis shows.
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"D5 (i): the anchor branch's tail IS the anchor U (d5anchor) - the ellipsis MUST show",
		);
	}

	// (ii) Navigate to the SIBLING branch (tail d5sib, a childless U with
	// run_id NULL, the shape the D4 heuristic fired on). THE D5 ASSERTION:
	// the gate is the anchor id, not the shape - d5sib is NOT the anchor, so
	// no ellipsis.
	navigateBranch("d5a", 1);
	cancelViewFlush();
	if (!renderedPath) {
		throw new Error(
			"D5 (ii): renderNavigation was not called - the navigation did not run",
		);
	}
	const sib = renderedPath[renderedPath.length - 1];
	if (sib[0] !== "d5sib" || sib[1] !== 0) {
		throw new Error(
			`D5 (ii): navigation must land on the sibling's childless-U tail (d5sib) - got ${JSON.stringify(sib)}`,
		);
	}
	// Simulate the fresh render the real navigateBranch triggers: it rebuilds
	// the DOM (clearing the anchor branch's ellipsis) before the gate
	// re-derives it for the new tail. The stubbed renderNavigation here does
	// not rebuild the DOM, so clear it to mirror that.
	messagesDiv.innerHTML = "";
	window.reapplyInProgressEllipsis();
	if (messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"D5 (ii): viewing a SIBLING branch whose tail is a childless U (run_id NULL) must NOT show the in-pane ellipsis - the gate is the anchor id (d5anchor), not the shape; d5sib is a different node",
		);
	}

	// (iii) Navigate back to the anchor branch: the tail IS the anchor again,
	// so the ellipsis restores.
	navigateBranch("d5b", -1);
	cancelViewFlush();
	if (!renderedPath) {
		throw new Error(
			"D5 (iii): renderNavigation was not called - the navigation did not run",
		);
	}
	const back = renderedPath[renderedPath.length - 1];
	if (back[0] !== "d5anchor" || back[1] !== 0) {
		throw new Error(
			`D5 (iii): navigation back must land on the anchor U (d5anchor) - got ${JSON.stringify(back)}`,
		);
	}
	// Same fresh-render simulation: clear the DOM before the gate re-derives
	// the ellipsis for the anchor tail.
	messagesDiv.innerHTML = "";
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"D5 (iii): navigating back to the anchor branch MUST restore the in-pane ellipsis - the tail IS the anchor",
		);
	}

	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	delete JD.state.activeGenerationAnchor.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

/** @type {Message} */
const s3U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: true,
};
/** @type {Message} */
const s3A = {
	id: "a1",
	role: "assistant",
	content: [{ type: "text", text: "new answer" }],
	run_id: "r_a1",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const s3N = {
	id: "n1",
	role: "synthetic",
	content: [{ type: "text", text: "[System notice] n1" }],
	run_id: "r_u1",
	stop_reason: null,
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: true,
};

Deno.test("0124 Inc 4 (S3): the just-revealed border marks new ASSISTANT content only", () => {
	JD.state.messageById = { u1: s3U, a1: s3A, n1: s3N };
	JD.state.justSeenNodeIds = ["u1", "a1", "n1"];
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	const cardIds = justSeenCardIds();

	if (cardIds.size !== 1) {
		throw new Error(
			`expected EXACTLY one bordered card (the assistant run's terminal) — got ${cardIds.size}: ${JSON.stringify([...cardIds])}`,
		);
	}
	if (!cardIds.has("a1")) {
		throw new Error(
			`the assistant run's terminal card (a1) must be bordered — got ${JSON.stringify([...cardIds])}`,
		);
	}
	if (cardIds.has("u1")) {
		throw new Error(
			"a just-seen U node must NOT be bordered (0124 Inc 4 — new assistant content only)",
		);
	}
	if (cardIds.has("n1")) {
		throw new Error(
			"a just-seen user-RUN member must NOT be bordered (0124 Inc 4 — the user's own content, not new assistant content)",
		);
	}
});

/** @type {Message} */
const s6U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: true,
};
/** @type {Message} */
const s6Provisional = {
	id: "a1",
	role: "assistant",
	content: [],
	run_id: "r_a1",
	stop_reason: null,
	variant: 1,
	parent_id: "u1",
	provisional: true,
	unseen: false,
};
/** @type {Message} */
const s6Mid = {
	id: "a2",
	role: "assistant",
	content: [{ type: "text", text: "round 1" }],
	run_id: "r_a2",
	stop_reason: null,
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const s6Leaf = {
	id: "a2b",
	role: "assistant",
	content: [{ type: "text", text: "round 2" }],
	run_id: "r_a2",
	stop_reason: "end_turn",
	variant: 2,
	parent_id: "a2",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const s6DoneA = {
	id: "a3",
	role: "assistant",
	content: [{ type: "text", text: "done run" }],
	run_id: "r_a3",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const s6U2 = {
	id: "u2",
	role: "user",
	content: [{ type: "text", text: "q2" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: "a3",
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const s6DoneB = {
	id: "a4",
	role: "assistant",
	content: [{ type: "text", text: "leaf run" }],
	run_id: "r_a4",
	stop_reason: "end_turn",
	variant: 1,
	parent_id: "u2",
	provisional: false,
	unseen: false,
};

Deno.test("0124 Inc 6: the live-run guard — a live run is not revealed-yet", () => {
	const restoreStubs = () => {
		window.openConversationId = () => null;
		window.isConversationGenerating = () => false;
	};
	try {
		window.openConversationId = () => "c1";

		JD.state.messageById = { u1: s6U, a1: s6Provisional };
		JD.state.justSeenNodeIds = ["u1", "a1"];
		JD.state.activePath = [
			["u1", 0],
			["a1", 1],
		];
		JD.state.inflightGenerations = {};
		JD.state.activeGenerations = {};
		let cardIds = justSeenCardIds();
		if (cardIds.has("a1")) {
			throw new Error(
				"0124 Inc 6 (i): a run with a provisional member must NOT be bordered (the provisional node is the not-yet-promoted head — the run is live)",
			);
		}
		if (cardIds.size !== 0) {
			throw new Error(
				`0124 Inc 6 (i): expected NO bordered cards — got ${JSON.stringify([...cardIds])}`,
			);
		}

		JD.state.messageById = { u1: s6U, a2: s6Mid, a2b: s6Leaf };
		JD.state.justSeenNodeIds = ["u1", "a2b"];
		JD.state.activePath = [
			["u1", 0],
			["a2", 1],
			["a2b", 2],
		];
		JD.state.inflightGenerations = { c1: true };
		JD.state.activeGenerations = {};
		cardIds = justSeenCardIds();
		if (cardIds.has("a2b")) {
			throw new Error(
				"0124 Inc 6 (ii): the LEAF run while the open conversation is generating must NOT be bordered (the run's tail is the generating tail)",
			);
		}
		if (cardIds.size !== 0) {
			throw new Error(
				`0124 Inc 6 (ii): expected NO bordered cards — got ${JSON.stringify([...cardIds])}`,
			);
		}

		JD.state.messageById = {
			u1: s6U,
			a3: s6DoneA,
			u2: s6U2,
			a4: s6DoneB,
		};
		JD.state.justSeenNodeIds = ["u1", "a3"];
		JD.state.activePath = [
			["u1", 0],
			["a3", 1],
			["u2", 0],
			["a4", 1],
		];
		JD.state.inflightGenerations = { c1: true };
		JD.state.activeGenerations = {};
		cardIds = justSeenCardIds();
		if (!cardIds.has("a3")) {
			throw new Error(
				"0124 Inc 6 (iii): a NON-leaf (completed intermediate) run's terminal card MUST be bordered even while generating (revealed content is not live)",
			);
		}
		if (cardIds.size !== 1) {
			throw new Error(
				`0124 Inc 6 (iii): expected EXACTLY one bordered card (a3) — got ${JSON.stringify([...cardIds])}`,
			);
		}

		JD.state.messageById = { u1: s6U, a2: s6Mid, a2b: s6Leaf };
		JD.state.justSeenNodeIds = ["u1", "a2b"];
		JD.state.activePath = [
			["u1", 0],
			["a2", 1],
			["a2b", 2],
		];
		JD.state.inflightGenerations = {};
		JD.state.activeGenerations = {};
		cardIds = justSeenCardIds();
		if (!cardIds.has("a2b")) {
			throw new Error(
				"0124 Inc 6 (iv): the leaf run with the generation bits CLEARED MUST be bordered (the run is no longer live)",
			);
		}
		if (cardIds.size !== 1) {
			throw new Error(
				`0124 Inc 6 (iv): expected EXACTLY one bordered card (a2b) — got ${JSON.stringify([...cardIds])}`,
			);
		}
	} finally {
		restoreStubs();
	}
});
