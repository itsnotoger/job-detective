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

window.openConversationId = () => null;
window.isConversationGenerating = () => false;
window.setSendEnabled = () => {};
window.refetchConversationsIfClosed = () => {};

/**
 * @param {string} id
 * @param {string | null} [runId]
 * @returns {Message}
 */
function uMsg(id, runId = null) {
	return {
		id,
		role: "user",
		content: [{ type: "text", text: "hello" }],
		run_id: runId,
		stop_reason: null,
		variant: 0,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
}

/**
 * @param {string} id
 * @param {string} parentId
 * @param {string | null} runId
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
 * @param {string} runId
 * @param {string} parentId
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
	if (!uCard.querySelector(".continue-action"))
		throw new Error("[U, N]: the head U chrome must carry Continue");
	if (uCard.querySelector(".branch-action"))
		throw new Error("the head U chrome must NOT carry Branch");
	if (!uCard.querySelector(".edit-action"))
		throw new Error("the head U chrome must carry Edit");
	if (!uCard.querySelector(".fork-action"))
		throw new Error("the head U chrome must carry Fork");
	if (!uCard.querySelector(".delete-action"))
		throw new Error("the head U chrome must carry Delete");
	if (document.querySelector(".message.notice.user-run-notice"))
		throw new Error("normal mode must NOT render the notice block");
});

Deno.test("user-run chrome: the stamped U (run_id = 'r_' || U.id, 0105) renders the same chrome as the NULL one", () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1", "r_u1");
	const n1 = nMsg("n1", "u1", "r_u1");
	seed({ u1, n1 });
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	if (!uCard.querySelector(".continue-action"))
		throw new Error("[U, N]: the stamped head U chrome must carry Continue");
	if (uCard.querySelector(".branch-action"))
		throw new Error("the stamped head U chrome must NOT carry Branch");
	if (!uCard.querySelector(".edit-action"))
		throw new Error("the stamped head U chrome must carry Edit");
	if (!uCard.querySelector(".fork-action"))
		throw new Error("the stamped head U chrome must carry Fork");
	if (!uCard.querySelector(".delete-action"))
		throw new Error("the stamped head U chrome must carry Delete");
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
	if (uCard.querySelector(".continue-action"))
		throw new Error(
			"[U, N, A]: the head U chrome must NOT carry Continue (the run is under way)",
		);
	if (!uCard.querySelector(".edit-action"))
		throw new Error("the head U chrome must carry Edit");
	if (!uCard.querySelector(".fork-action"))
		throw new Error("the head U chrome must carry Fork");
	if (!uCard.querySelector(".delete-action"))
		throw new Error("the head U chrome must carry Delete");
	if (uCard.querySelector(".branch-action"))
		throw new Error("the head U chrome must NOT carry Branch");
});

Deno.test("user-run chrome: [U, N(NULL), A] hides Continue on the head U card (0105 reopen: the live staleness notice sits between U and the run head)", () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", null);
	const a1 = aMsg("a1", "r_a1", "n1");
	seed({ u1, n1, a1 });
	const uGate = continueLeafForNode("u1");
	if (uGate !== null) {
		throw new Error(
			`[U, N(NULL), A]: the U-head gate must hide Continue (the run has started), got ${JSON.stringify(uGate)}`,
		);
	}
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	if (uCard.querySelector(".continue-action"))
		throw new Error(
			"[U, N(NULL), A]: the head U chrome must NOT carry Continue (the run is under way; the run head A hangs under the notice, a grandchild of U)",
		);
	if (!uCard.querySelector(".edit-action"))
		throw new Error("the head U chrome must carry Edit");
	if (!uCard.querySelector(".fork-action"))
		throw new Error("the head U chrome must carry Fork");
	if (!uCard.querySelector(".delete-action"))
		throw new Error("the head U chrome must carry Delete");
	if (uCard.querySelector(".branch-action"))
		throw new Error("the head U chrome must NOT carry Branch");
});

Deno.test("user-run chrome: the chained two-run conversation hides Continue on both head U cards (0105 reopen: the scan must reach beyond direct children)", () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1");
	const n1 = nMsg("n1", "u1", null);
	const a1 = aMsg("a1", "r_a1", "n1");
	const u2 = uMsg("u2");
	u2.parent_id = "a1";
	const n2 = nMsg("n2", "u2", null);
	const a2 = aMsg("a2", "r_a2", "n2");
	seed({ u1, n1, a1, u2, n2, a2 });
	const u1Gate = continueLeafForNode("u1");
	if (u1Gate !== null) {
		throw new Error(
			`[U1..]: the U1-head gate must hide Continue (run 1 is under way), got ${JSON.stringify(u1Gate)}`,
		);
	}
	const u2Gate = continueLeafForNode("u2");
	if (u2Gate !== null) {
		throw new Error(
			`[U2..]: the U2-head gate must hide Continue (run 2 is under way), got ${JSON.stringify(u2Gate)}`,
		);
	}
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	if (uCard.querySelector(".continue-action"))
		throw new Error(
			"the head U chrome must NOT carry Continue for the chained conversation",
		);
});

Deno.test("user-run chrome: the startable shapes keep showing Continue ([U], [U, N(NULL)]) (0105 reopen regression guard)", () => {
	JD.state.developerMode = false;
	const u1 = uMsg("u1");
	seed({ u1 });
	const loneGate = continueLeafForNode("u1");
	if (!loneGate || loneGate.runId !== null) {
		throw new Error(
			`childless [U]: the gate must return {runId: null}, got ${JSON.stringify(loneGate)}`,
		);
	}
	const n1 = nMsg("n1", "u1", null);
	seed({ u1, n1 });
	const noticeGate = continueLeafForNode("u1");
	if (!noticeGate || noticeGate.runId !== null) {
		throw new Error(
			`[U, N(NULL)]: the gate must return {runId: null}, got ${JSON.stringify(noticeGate)}`,
		);
	}
	appendUserRun(u1, n1, true);
	const uCard = document.querySelector(
		`#messages .message.user[data-msg-id="u1"]`,
	);
	if (!uCard) throw new Error("the user-run head card must render");
	if (!uCard.querySelector(".continue-action"))
		throw new Error(
			"[U, N(NULL)]: the head U chrome must carry Continue (the run has not started)",
		);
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
