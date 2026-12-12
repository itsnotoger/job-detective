/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

const win = new HappyDomWindow();

globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = `<div id="messages"></div><input id="current-conversation-id" />`;

// config.js reads window.__JD_CONFIG__ at load (index.html loads a
// provisioner-generated .jd-config.js first); synthesize the same shape.
globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };

/** @type {string[]} */
const loadedTexts = [];
for (const file of [
	"config.js",
	"state.js",
	"utils.js",
	"tree.js",
	"render_core.js",
	"conversation_continue.js",
	"render_notices.js",
	"render_cards.js",
	"branching.js",
]) {
	loadedTexts.push(
		await Deno.readTextFile(new URL(`../${file}`, import.meta.url)),
	);
}
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

// attachMessageChrome reads the open conversation at attach time
// (render_core.js); the stubs keep busy=false.
window.openConversationId = () => null;
window.isConversationGenerating = () => false;
// forkConversation touches these app-level globals (branching.js); this
// partial harness does not load their files.
window.setSendEnabled = () => {};
window.refetchConversationsIfClosed = () => {};

/**
 * @param {string} id
 * @returns {Message}
 */
function uMsg(id) {
	return {
		id,
		role: "user",
		content: [{ type: "text", text: "hello" }],
		run_id: null,
		stop_reason: null,
		variant: 0,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
}

/**
 * @param {string} id
 * @param {string} parentId - the U head's id (the N hangs on the U)
 * @param {string | null} runId - first-class user-run N: `r_${U.id}`; a
 *   legacy chat-flow N carries NULL
 * @returns {Message}
 */
function nMsg(id, parentId, runId) {
	return {
		id,
		role: "synthetic",
		content: [{ type: "text", text: "[System notice] the run was continued" }],
		run_id: runId,
		stop_reason: null,
		variant: 0,
		parent_id: parentId,
		provisional: false,
		unseen: false,
	};
}

/**
 * @param {string} id
 * @param {string} runId - the run's head-reference token `r_${U.id}`
 * @param {string} parentId - the N's id: a run member's parent is the run's
 *   head-reference token holder, not the U
 * @returns {Message}
 */
function aMsg(id, runId, parentId) {
	return {
		id,
		role: "assistant",
		content: [{ type: "text", text: "reply" }],
		run_id: runId,
		stop_reason: "end_turn",
		variant: 0,
		parent_id: parentId,
		provisional: false,
		unseen: false,
	};
}

/**
 * Reset the surface and seed the tree state for one scenario.
 * @param {Record<string, Message>} byId
 */
function seed(byId) {
	clearMessages();
	JD.state.messageById = byId;
	buildTree();
}

Deno.test("user-run chrome: [U, N] shows Continue on the head U card (DD-1, DD-3)", () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", "r_u1");
	seed({ u1, n1 });
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	// DD-3: the first-class N resolves a continuation point on its own, so
	// the composition shows Continue on the head U.
	if (!uCard.querySelector(".continue-action"))
		throw new Error("[U, N]: the head U chrome must carry Continue");
	// DD-7: Branch stays hidden on U heads; the mocked set is present.
	if (uCard.querySelector(".branch-action"))
		throw new Error("the head U chrome must NOT carry Branch");
	if (!uCard.querySelector(".edit-action"))
		throw new Error("the head U chrome must carry Edit");
	if (!uCard.querySelector(".fork-action"))
		throw new Error("the head U chrome must carry Fork");
	if (!uCard.querySelector(".delete-action"))
		throw new Error("the head U chrome must carry Delete");
	// Normal mode: the notice block stays hidden.
	if (document.querySelector(".message.notice.user-run-notice"))
		throw new Error("normal mode must NOT render the notice block");
});

Deno.test("user-run chrome: [U, N, A] hides Continue on the head U card (DD-3)", () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", "r_u1");
	const a1 = aMsg("a1", "r_u1", "n1");
	seed({ u1, n1, a1 });
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	// Both gates resolve null (the U head has a run-head child; the N is a
	// run member with children), so the composition hides Continue.
	if (uCard.querySelector(".continue-action"))
		throw new Error(
			"[U, N, A]: the head U chrome must NOT carry Continue (the run is under way)",
		);
	// The rest of the chrome is unaffected by the Continue gate.
	if (!uCard.querySelector(".edit-action"))
		throw new Error("the head U chrome must carry Edit");
	if (!uCard.querySelector(".fork-action"))
		throw new Error("the head U chrome must carry Fork");
	if (!uCard.querySelector(".delete-action"))
		throw new Error("the head U chrome must carry Delete");
	if (uCard.querySelector(".branch-action"))
		throw new Error("the head U chrome must NOT carry Branch");
});

Deno.test("user-run chrome: dev mode renders the notice block with a Delete-only bar (DD-5, DD-6)", () => {
	JD.state.developerMode = true;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", "r_u1");
	seed({ u1, n1 });
	appendUserRun(u1, n1, true);
	const nBlock = document.querySelector(
		`#messages .message.notice.user-run-notice[data-msg-id="n1"]`,
	);
	if (!nBlock)
		throw new Error("dev mode must render the user-run notice block");
	const bar = nBlock.querySelector(".msg-actions");
	if (!bar)
		throw new Error("the notice block must carry its manual action bar");
	const buttons = bar.querySelectorAll("button");
	if (buttons.length !== 1)
		throw new Error(
			`the notice bar must be Delete-only, got ${buttons.length} buttons`,
		);
	const first = /** @type {HTMLButtonElement} */ (buttons[0]);
	if (first.className !== "msg-action-btn delete-action")
		throw new Error(
			`the notice bar's only button must be Delete, got "${first.className}"`,
		);
	// DD-6: the head U chrome is present in dev mode too.
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard?.querySelector(".continue-action"))
		throw new Error("dev mode must keep Continue on the head U chrome");
});

Deno.test("user-run chrome: the connector is drawn in dev mode and absent in normal mode (DD-10)", () => {
	JD.state.developerMode = true;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", "r_u1");
	seed({ u1, n1 });
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	const svgs = uCard.querySelectorAll("svg.user-run-connector");
	if (svgs.length !== 1)
		throw new Error(
			`exactly one connector overlay must exist, got ${svgs.length}`,
		);
	const svg = svgs[0];
	if (!svg.querySelector("path"))
		throw new Error("the connector overlay must carry the elbow path");
	if (!svg.querySelector("polygon"))
		throw new Error("the connector overlay must carry the arrowhead");
	// Normal mode draws no connector (the notice block is hidden, so there
	// is nothing to bridge to).
	JD.state.developerMode = false;
	seed({ u1, n1 });
	appendUserRun(u1, n1, true);
	const uCard2 = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard2) throw new Error("the user-run head card must render");
	if (uCard2.querySelector("svg.user-run-connector"))
		throw new Error("normal mode must NOT draw a connector");
});

Deno.test("user-run chrome: the connector visibility rides the head card's reveal lifecycle (DD-10)", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	const base = /\.user-run-connector\s*\{([^}]*)\}/.exec(css);
	if (!base)
		throw new Error("messages.css: the .user-run-connector rule is missing");
	if (!/visibility:\s*hidden\s*;/.test(base[1]))
		throw new Error(
			"messages.css: .user-run-connector must declare visibility: hidden (the connector paints only while the shelf is revealed)",
		);
	const reveal =
		/\.user-run-head:hover\s+\.user-run-connector\s*,\s*\.user-run-head:focus-within\s+\.user-run-connector\s*\{([^}]*)\}/.exec(
			css,
		);
	if (!reveal)
		throw new Error(
			"messages.css: the .user-run-head:hover/:focus-within reveal of .user-run-connector is missing",
		);
	if (!/visibility:\s*visible\s*;/.test(reveal[1]))
		throw new Error(
			"messages.css: the connector reveal must declare visibility: visible",
		);
	// Plan 0105: the connector fades at the shelf's tempo - the same duration
	// token and easing the .msg-actions shelf transitions on. Opacity fades the
	// drawn path in place; a transform on the SVG would shift the measured
	// endpoints off the notice, so the shelf's transform leg is deliberately
	// not mirrored, only its tempo.
	if (!/opacity:\s*0\s*;/.test(base[1]))
		throw new Error(
			"messages.css: .user-run-connector must declare opacity: 0 (the parked fade start)",
		);
	if (
		!/opacity\s+var\(--jd-anim-fast\)\s+cubic-bezier\(0\.2,\s*0\.8,\s*0\.4,\s*1\)/.test(
			base[1],
		)
	)
		throw new Error(
			"messages.css: the connector's rest transition must ride the shelf's tempo (opacity var(--jd-anim-fast) cubic-bezier(0.2, 0.8, 0.4, 1))",
		);
	if (!/opacity:\s*1\s*;/.test(reveal[1]))
		throw new Error(
			"messages.css: the connector reveal must declare opacity: 1",
		);
	if (
		!/opacity\s+var\(--jd-anim-fast\)\s+cubic-bezier\(0\.2,\s*0\.8,\s*0\.4,\s*1\)/.test(
			reveal[1],
		)
	)
		throw new Error(
			"messages.css: the connector reveal transition must ride the shelf's tempo (opacity var(--jd-anim-fast) cubic-bezier(0.2, 0.8, 0.4, 1))",
		);
});

Deno.test("fork targeting: the head-U chrome Fork targets the whole run - the wire forking point is the notice, not the U (0105 DD-1)", async () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", "r_u1");
	seed({ u1, n1 });
	// The bvcv is dense over U nodes: the U head's viewed child is
	// variant 0 (the notice n1).
	JD.state.bvcv = { u1: 0 };

	/** @type {string | null} */
	let forkBody = null;
	globalThis.fetch = (input, init) => {
		const url =
			typeof input === "string"
				? input
				: input instanceof URL
					? input.href
					: input.url;
		const path = new URL(url).pathname;
		if (path.endsWith("/fork") && init?.method === "POST") {
			forkBody = typeof init.body === "string" ? init.body : null;
			// A non-ok response keeps the op on its failure path, so the
			// success-path globals (showConversation, fetchConversations)
			// are not needed in this partial harness.
			return Promise.resolve(
				new Response(JSON.stringify({ error: "fork stub" }), {
					status: 400,
				}),
			);
		}
		return Promise.resolve(new Response("not found", { status: 404 }));
	};

	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	convIdInput.value = "conv1";

	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	const forkBtn = /** @type {HTMLElement} */ (
		uCard.querySelector(".fork-action")
	);
	if (!forkBtn) throw new Error("the head U chrome must carry Fork");
	forkBtn.click();
	// Let the op's promise chain settle (the fetch stub resolves in a
	// microtask; jdFetch disarms its timeout timer once the race lands).
	await new Promise((resolve) => setTimeout(resolve, 0));

	if (forkBody === null) {
		throw new Error("the Fork click must POST the fork endpoint");
	}
	const body = JSON.parse(forkBody);
	if (body.forking_point_id !== "n1") {
		throw new Error(
			`fork must target the whole run: forking_point_id must be the notice n1, got ${JSON.stringify(body.forking_point_id)}`,
		);
	}
});
