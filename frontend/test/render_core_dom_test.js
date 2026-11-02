/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * render_core_dom_test.js — plan 0123 Inc 4 (Option B, re-review fix) +
 * Inc 5 (S7): the PROVISIONAL node's chrome and click, via the REGULAR
 * run-resolution path.
 *
 * The user re-review of Inc 4 found the X1 flow broken: clicking Branch made
 * the provisional node appear, but the sibling navigation (◀/▶) was gone —
 * the X4 contract hid ALL chrome on a provisional node (attachMessageChrome
 * early-returned). The re-review fix: KEEP the variant switcher and the
 * Delete action (the escape hatch — deleting a provisional row is
 * backend-legal, no provisional guard; mid-flight the generation guard 409s
 * it, mirrored by the `generating` disable), HIDE edit/fork/continue/branch
 * (400-guarded on the backend; edit would write into a row no generation
 * will ever promote) and the stale indicator (a provisional node is always
 * the max variant at its branch point — never stale). Inc 5 (S7) retires the
 * provisional resolution shortcut this flow once needed: the backend keeps
 * the uniform invariant that a provisional node's run_id always names an
 * EXISTING row — itself — so the regular leaf → run_id → head chain resolves
 * the provisional node like any other leaf (`head` = the node itself), in
 * BOTH shapes (quiet = the provisional assistant head under the anchor U;
 * stale = the provisional notice under the user-run N). The stale fixture's
 * run_id is SELF-REFERENCING (r_pn, the notice's own id) — under the pre-S7
 * contract it named a pre-generated head (r_preg) with no row yet, which is
 * what the shortcut worked around. The navigation tests at the bottom cover
 * both shapes: ◀/▶ on a provisional notice runs the REAL regular path
 * (resolveRunAnchor / branchPointOf / variantCarrierOf) with no shortcut,
 * and must not error-bubble.
 *
 * Harness: the same classic-script fidelity as render_cards_dom_test.js
 * (ONE indirect eval of the REAL file texts in index.html order), but the
 * file set is the CHROME + NAVIGATION path only — state.js (window.JD) →
 * tree.js (buildTree + the run-resolution helpers + renderNavigation) →
 * render_core.js (attachMessageChrome) → branching.js (navigateBranch) —
 * and the REAL attachMessageChrome and navigateBranch are exercised
 * directly (no capture-spy: THIS test is the chrome AND the click). The
 * real tree.js renderNavigation is swapped for a capture stub (it rebuilds
 * DOM with render-family files that are not loaded), and the showError the
 * catch path would surface through is stubbed as a FAILING sentinel (a
 * navigation that error-bubbles is the bug the provisional shortcut exists
 * to prevent). generations.js is NOT loaded — the generation-state accessors
 * it exports are stubbed (no open conversation → not generating), so the
 * Delete button renders ENABLED: the orphan-row state where delete actually
 * works (the mid-flight disabled state is the Inc 2 contract, re-applied by
 * refreshCardActionChrome).
 *
 * Part of the gate: `deno task --cwd frontend validate`. Run directly:
 * `deno test --config test/deno.json test/render_core_dom_test.js` from
 * `frontend/`.
 */

// --- The classic-script-faithful harness ----------------------------------------

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// The #messages slot — render_core.js reads it at load time (missing →
// rendering disabled). The current-conversation-id input — navigateBranch
// and scheduleViewFlush read it (no value → navigation no-ops).
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = `<div id="messages"></div><input id="current-conversation-id" value="c1">`;

// Stub the generation-state accessors (generations.js is not loaded): no
// open conversation → not generating (the orphan-row state — Delete enabled).
window.openConversationId = () => null;
window.isConversationGenerating = () => false;

/** @type {string[]} */
const loadedTexts = [];
for (const file of ["state.js", "tree.js", "render_core.js", "branching.js"]) {
	loadedTexts.push(
		await Deno.readTextFile(new URL(`../${file}`, import.meta.url)),
	);
}
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// navigateBranch's success path calls window.renderNavigation — swap the
// real tree.js one (it would rebuild DOM with render-family files that are
// not loaded) for a capture of the new activePath.
/** @type {Array<[string, number]> | null} */
let renderedPath = null;
window.renderNavigation = (_oldPath, newPath) => {
	renderedPath = newPath;
};
// navigateBranch's catch path surfaces through showError (render_notices.js
// is not loaded) — a FAILING sentinel: a navigation that error-bubbles is a
// contract violation (the S7 self-referencing run_id is what guarantees the
// regular chain resolves the provisional leaf without throwing).
window.showError = () => {
	throw new Error(
		"harness: showError called — navigateBranch threw (the provisional shortcut must not)",
	);
};

// --- The fixtures: BOTH provisional shapes ---------------------------------------

// The QUIET shape: the provisional node IS the pre-generated head (role
// assistant, run_id self-referencing — r_{own id}), hanging DIRECTLY under
// the anchor U (the branch point), variant = max+1 (Dense: the sibling
// group's next variant — the viewed one, bvcv re-pointed at run start).
/** @type {Message} */
const quietU = {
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
/** @type {Message} */
const quietHead0 = {
	id: "a0",
	role: "assistant",
	content: [{ type: "text", text: "ans0" }],
	content_type: "text",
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
	content_type: "text",
	run_id: "r_a1",
	stop_reason: null,
	variant: 2,
	parent_id: "u1",
	provisional: true,
	unseen: false,
};

// The STALE shape: the provisional node is the BRANCH-FLOW NOTICE (role
// synthetic), hanging under the user-run N (the branch point for a first-
// class user run, plan 0102 DD3) — its run_id is SELF-REFERENCING (r_pn, the
// notice's own id, plan 0123 Inc 5, S7), so the regular leaf → run_id → head
// chain resolves it (head = the node itself).
/** @type {Message} */
const staleUserRunN = {
	id: "n1",
	role: "synthetic",
	content: [{ type: "text", text: "[System notice] n1" }],
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
	run_id: "r_pn",
	stop_reason: null,
	variant: 2,
	parent_id: "n1",
	provisional: true,
	unseen: false,
};

// --- Shape 1 (quiet): set up + chrome -------------------------------------------

JD.state.messageById = { u1: quietU, a0: quietHead0, a1: quietProvisional };
JD.state.bvcv = { u1: 2 };
buildTree();

const quietCard = document.createElement("div");
attachMessageChrome(quietCard, "assistant", "a1");

// --- Shape 2 (stale): set up + chrome --------------------------------------------

JD.state.messageById = {
	u1: quietU,
	n1: staleUserRunN,
	a0: staleHead0,
	pn: staleProvisionalNotice,
};
JD.state.bvcv = { u1: 1, n1: 2 };
buildTree();

// A provisional notice terminal is rendered as a non-assistant terminal with
// showSiblings (the C/R-terminal chrome path) — the same call shape the real
// render path uses.
const staleCard = document.createElement("div");
attachMessageChrome(staleCard, "synthetic", "pn", { showSiblings: true });

// --- The assertions: BOTH shapes --------------------------------------------------

/**
 * The switcher assertions shared by both shapes: the badge is present with
 * BOTH arrows + the "v2/2" label (the provisional node is the viewed max
 * variant of a 2-sibling group), and NO stale indicator.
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
 * The action-set assertions shared by both shapes: Delete PRESENT (and
 * enabled — the orphan-row state), edit/fork/continue/branch ABSENT.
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

// --- Navigation: the provisional click (BOTH shapes) -----------------------------
//
// The module-level setup above leaves the STALE shape in state — the
// provisional notice (pn) is the viewed max variant (v2/2) at the user-run N.
// ◀ from it must re-point bvcv at the old sibling (a0, variant 1) through the
// REAL regular path: the notice's self-referencing run_id (r_pn, plan 0123
// Inc 5, S7) makes `head` the notice itself, so resolveRunAnchor walks
// through the user-run N to the anchor U and the chain resolves. (Pre-S7 the
// notice's run_id named a pre-generated head with no row — r_preg — and this
// click threw "run head r_preg not found in state".)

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
	// Hermetic: cancel the debounced view persist (the harness has no network).
	cancelViewFlush();
});

// The QUIET shape: reset the state first (the provisional node IS the
// pre-generated head, the viewed max variant (v2/2) under the anchor U).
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
	// Hermetic: cancel the debounced view persist (the harness has no network).
	cancelViewFlush();
});

// --- Plan 0123 Inc 6 (X6): the attach-replay ellipsis is location-aware ---------
//
// The X6 bug: branch → navigate back to the SOURCE sibling → reload the page →
// the attach REPLAY re-delivers the `started` status line, and the OLD code
// (unconditional appendInProgressEllipsis) anchored the in-pane ellipsis at the
// CURRENT visible tail — the SOURCE sibling — instead of the generating branch.
// The fix (generations.js:465) routes that signal-time append through
// reapplyInProgressEllipsis — the render-derived, LOCATION-AWARE gate: it
// appends the ellipsis only when the visible tail IS the generating branch (the
// max-variant sibling at the branch point) and is a no-op otherwise. This test
// covers that gate directly: the harness cannot simulate a full page reload +
// SSE attach-replay of a live generation, but the gate's location-awareness is
// the exact mechanism the fix relies on, and it is what the replay now routes
// through — so pinning it here pins the fix.

// Two committed siblings under U: the SOURCE (variant 1 — the non-max child the
// user was viewing before the branch) and the GENERATING branch (variant 2 —
// the max child, the one still running). Each head's run_id is r_<own id> so the
// leaf → run_id → head chain resolves it (the same convention the quiet shape
// above uses).
/** @type {Message} */
const x6U = {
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
/** @type {Message} */
const x6Src = {
	id: "x6s",
	role: "assistant",
	content: [{ type: "text", text: "source sibling" }],
	content_type: "text",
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
	content_type: "text",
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
	// Clean slate (the harness's #messages is empty here, but be defensive).
	messagesDiv.innerHTML = "";

	// Two committed siblings under U (the source v1 + the generating v2); the
	// conversation is generating (the attach-replay's precondition).
	JD.state.messageById = { u1: x6U, x6s: x6Src, x6g: x6Gen };
	JD.state.bvcv = { u1: 1 };
	buildTree();
	window.openConversationId = () => "c1";
	window.isConversationGenerating = () => true;
	// Plan 0131 (DD1): the run identity — the generating run is r_x6g.
	JD.state.activeGenerationRun.c1 = { runId: "r_x6g" };

	// Case 1 — the X6 bug's scenario: the user is on the SOURCE sibling
	// (variant 1) while run r_x6g (variant 2) is generating. The gate must
	// NOT append the ellipsis here (run identity: the tail's run r_x6s is
	// not the generating run r_x6g). Pre-fix, the unconditional append
	// would have wrongly shown the ellipsis on the source.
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

	// Case 2 — the user navigates to the GENERATING branch. The gate must
	// append the ellipsis here (run identity: the tail's run r_x6g IS the
	// generating run) — the ellipsis belongs only on the generating branch.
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

	// Hermetic cleanup: clear the spawned ellipsis shell, the run identity,
	// and restore the stubs.
	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

// --- Plan 0131 (DD1/DD2): the run-identity discriminator ------------------------------
//
// The reported ghost (conversation 37f72434): while a generation is in
// flight, a sibling switch at an ANCESTOR run lands the viewport on an
// UNRELATED branch whose deep leaf is a single-variant run. The pre-0131
// max-variant proxy (the tail run is the max, and only, sibling under ITS
// OWN branch point) evaluated 1 === 1 there and re-derived the ellipsis on
// the unrelated leaf. The pin: the gate appends NO ellipsis at the
// unrelated tail, and DOES append at the generating tail — pre- AND
// post-promotion (DD3: the stored runId is stable across promotion — the
// backend reuses the node id at persist_head; the provisional flag is NOT
// the discriminator).
//
// Tree (the ancestor g7u carries two sibling runs; the viewport was
// ◀-switched to variant 1, whose deep leaf g7a2 is a single-variant run
// under its OWN branch point g7u2):
//
//   g7u (U) ─┬─ g7a (A v1, r_g7a) ─ g7u2 (U) ─ g7a2 (A v1, r_g7a2)  ← viewed tail
//            └─ g7b (A v2, r_g7b, provisional)                     ← generating run

/** @type {Message} */
const g7u = {
	id: "g7u",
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
/** @type {Message} */
const g7a = {
	id: "g7a",
	role: "assistant",
	content: [{ type: "text", text: "v1 answer" }],
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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
	// Clean slate (defensive — the harness's #messages is shared).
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
	// Plan 0131 (DD1): the run identity — run r_g7b is generating.
	JD.state.activeGenerationRun.c1 = { runId: "r_g7b" };

	// Case A (the reported ghost — RED pre-fix): the user ◀-switched the
	// ancestor (g7u) to variant 1; the viewport's tail is g7a2, a
	// single-variant run (the max, and only, sibling under ITS OWN branch
	// point g7u2 — the pre-0131 proxy's 1 === 1). The gate must append
	// NOTHING here: the tail is not the generating run.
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

	// Case B (pre-promotion): the user navigates to the GENERATING branch —
	// the tail is the provisional head (the run id is stable across
	// promotion; the discriminator is the run identity, not the flag).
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

	// Case C (post-promotion): the head is promoted in place (same id — the
	// backend reuses it at persist_head). Streaming content + "…" co-exist
	// (the re-apply after each relayed-row re-render must keep landing).
	g7b.provisional = false;
	g7b.content = [{ type: "text", text: "streaming…" }];
	messagesDiv.innerHTML = "";
	window.reapplyInProgressEllipsis();
	if (!messagesDiv.querySelector(".in-progress")) {
		throw new Error(
			"X7: the generating tail (post-promotion, streaming) MUST still show the in-pane ellipsis",
		);
	}

	// Hermetic cleanup: restore the fixture, clear the record + the stubs.
	g7b.provisional = true;
	g7b.content = [];
	messagesDiv.innerHTML = "";
	delete JD.state.activeGenerationRun.c1;
	window.openConversationId = () => null;
	window.isConversationGenerating = () => false;
});

// --- Plan 0124 Inc 4 (S3 scope): the just-revealed border marks new ASSISTANT content only ---
//
// The user decision (2026-10-31) that SUPERSEDES the plan's "the RUN containing
// a just-revealed node" wording: the border marks NEW ASSISTANT CONTENT only.
// This pins justSeenCardIds's scope — a just-seen U node and a user-RUN member
// yield NO card; an assistant-RUN member yields ONLY the run's terminal card on
// the active path (the anchor U card is deliberately not bordered).
// justSeenCardIds is a pure function of JD.state (messageById + justSeenNodeIds
// + activePath) — no DOM or buildTree() needed.
/** @type {Message} */
const s3U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
	run_id: "r_u1",
	stop_reason: null,
	variant: 1,
	parent_id: "u1",
	provisional: false,
	unseen: true,
};

Deno.test("0124 Inc 4 (S3): the just-revealed border marks new ASSISTANT content only", () => {
	// One assistant run (a1) + the user-run N (n1, head u1 is role user) + the
	// anchor U (u1). All three are in just_seen (justSeenNodeIds); the active
	// path ends at the assistant run's terminal card (a1).
	JD.state.messageById = { u1: s3U, a1: s3A, n1: s3N };
	JD.state.justSeenNodeIds = ["u1", "a1", "n1"];
	JD.state.activePath = [
		["u1", 0],
		["a1", 1],
	];
	const cardIds = justSeenCardIds();

	// Exactly ONE bordered card — the assistant run's terminal (a1). The U node
	// (u1) and the user-run member (n1) yield no card.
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

// --- Plan 0124 Inc 6: the live-run guard — S3 is a just-REVEALED signal ---
//
// A run that is still live (generating) is not revealed-yet, so its just-seen
// nodes get NO border — even though the wire's just_seen reports them (the
// wire stays RAW DB truth; the suppression is CHROME-side, here in
// justSeenCardIds; the backend characterization tests pin the wire premise).
// Pins:
//   (i)   a run with a PROVISIONAL member (the not-yet-promoted head) →
//         EXCLUDED — unconditional, the bit alone marks the run live;
//   (ii)  a fully-committed run whose terminal card IS the LEAF of the active
//         path, the open conversation's generation bits SET → EXCLUDED (the
//         run's tail is the generating tail);
//   (iii) a NON-leaf run (a completed intermediate run on the active path),
//         bits SET → INCLUDED (revealed content is not live — no over-
//         suppression);
//   (iv)  the leaf run, bits CLEARED → INCLUDED.
// justSeenCardIds stays a pure function of JD.state (+ the open-conversation
// id accessor, stubbed like the rest of this harness) — no DOM, no buildTree.
/** @type {Message} */
const s6U = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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
	content_type: "text",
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

		// (i) PROVISIONAL member → EXCLUDED (unconditional — bits cleared).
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

		// (ii) committed run, terminal = LEAF, bits SET → EXCLUDED.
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

		// (iii) NON-leaf run (a completed intermediate run), bits SET →
		// INCLUDED (revealed content is not live — no over-suppression).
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

		// (iv) leaf run, bits CLEARED → INCLUDED.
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
