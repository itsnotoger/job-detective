/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * sidebar_churn_dom_test.js - DOM harness for sidebar-list reconciliation.
 *
 * Defect (pre-fix): pollOnce (generations.js) computed the set-level
 * `changed` flag but used it only to gate fetchConversations, calling
 * window.renderConversationList() unconditionally on every tick. With the
 * page idle (or mid-generation), the whole #sidebar-list was destroyed
 * (`listEl.innerHTML = ""`) and rebuilt every 2 seconds: spinner animation
 * phase restarts, hover reveals destroyed mid-hover, and the rows lost node
 * identity. The fix under test: the re-render is gated on `changed` (the
 * poll still detects every start/stop) and keyed rows are reconciled in
 * place (moves, not rebuilds), with a mid-rename row skipped.
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) is loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs (pattern:
 * sidebar_menu_dom_test.js). init() runs at eval (the app.js IIFE) against
 * the fetch stub below, so the sidebar list is rendered from the seeded
 * conversations before any scenario runs.
 * window.discoverActiveGenerations is no-opped so the recurring 2s interval
 * never arms and cannot hang the runner; the REAL poll path is then driven
 * per scenario through the public window.pollOnce export, with the
 * /generations stub deciding the active set.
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

/** @type {Array<Record<string, unknown>>} */
const convs = [
	{
		id: "c1",
		title: "Alpha",
		model_id: "m1",
		kind: "chat",
		unseen: false,
		revision: 3,
		last_seen_revision: 3,
		updated_at: "2026-11-02T00:00:00Z",
	},
	{
		id: "c2",
		title: "Beta",
		model_id: "m1",
		kind: "chat",
		unseen: false,
		revision: 1,
		last_seen_revision: 1,
		updated_at: "2026-11-01T00:00:00Z",
	},
];

/** @type {{ generations: Array<{conversation_id: string, seq: number, anchor_node: string}> }} */
let nextGenerations = { generations: [] };

const JSON_HEADERS = { "Content-Type": "application/json" };

/**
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
	/** @type {unknown} */
	const body =
		path === "/"
			? { status: "ok", provider: "test" }
			: path === "/models"
				? { models: [{ id: "m1", name: "Test Model" }] }
				: path === "/tools"
					? { bags: [] }
					: path === "/conversations"
						? convs
						: path === "/applications"
							? []
							: path === "/generations"
								? nextGenerations
								: {};
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status: 200,
			headers: JSON_HEADERS,
		}),
	);
};

// The app code calls the bare `getComputedStyle` global (absent in Deno); wire it to happy-dom's and model the real CSS (#sidebar's overflow-y:auto is the menu's clip ancestor; rows are overflow:hidden, not scroll containers) - same wiring as the menu test, whose S14/S16/S17 assert menu position.
const nativeGetComputedStyle = win.getComputedStyle.bind(win);
/**
 * @param {Element} el
 * @returns {CSSStyleDeclaration}
 */
globalThis.getComputedStyle = (el) => {
	const styles = nativeGetComputedStyle(
		/** @type {Parameters<typeof nativeGetComputedStyle>[0]} */ (
			/** @type {unknown} */ (el)
		),
	);
	const overflowY =
		el.id === "sidebar"
			? "auto"
			: el.tagName === "LI" &&
					/** @type {HTMLElement | null} */ (el.parentElement)?.id ===
						"sidebar-list"
				? "hidden"
				: null;
	if (overflowY === null)
		return /** @type {CSSStyleDeclaration} */ (/** @type {unknown} */ (styles));
	const patched = Object.create(styles);
	Object.defineProperty(patched, "overflowY", {
		value: overflowY,
		configurable: true,
	});
	return /** @type {CSSStyleDeclaration} */ (/** @type {unknown} */ (patched));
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

window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

/**
 * @param {string} convId
 * @returns {HTMLElement}
 */
const row = (convId) => {
	const el = /** @type {HTMLElement | null} */ (
		document.querySelector(`#sidebar-list li[data-conv-id="${convId}"]`)
	);
	if (!el) throw new Error(`harness: no sidebar row for ${convId}`);
	return el;
};
/** @param {number} ms */
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/**
 * @param {string} convId
 * @returns {HTMLButtonElement}
 */
const menuBtn = (convId) => {
	const el = /** @type {HTMLButtonElement | null} */ (
		row(convId).querySelector(".conv-menu-btn")
	);
	if (!el) throw new Error(`harness: ${convId} has no ⋮ button`);
	return el;
};
/**
 * @param {string} convId
 */
function enterRenameViaMenu(convId) {
	menuBtn(convId).click();
	const menu = /** @type {HTMLElement | null} */ (
		document.querySelector(".jd-menu")
	);
	if (!menu) throw new Error(`harness: ${convId}'s menu did not open`);
	const items = /** @type {HTMLButtonElement[]} */ ([
		...menu.querySelectorAll(".jd-menu-item"),
	]);
	const rename = items.find((i) => i.textContent === "Rename");
	if (!rename)
		throw new Error(
			`harness: no "Rename" menu entry, got ${JSON.stringify(items.map((i) => i.textContent))}`,
		);
	rename.click();
}
/**
 * @param {HTMLInputElement} el
 */
const typeInto = (el) => {
	el.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("input", { bubbles: true }))
		),
	);
};
/**
 * @param {Element} el
 * @param {string} key
 */
const keydown = (el, key) =>
	el.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.KeyboardEvent("keydown", {
					key,
					bubbles: true,
					cancelable: true,
				})
			)
		),
	);

Deno.test("S1 an unchanged poll keeps the row nodes (no DOM churn)", async () => {
	if (document.querySelectorAll("#sidebar-list li[data-conv-id]").length !== 2)
		throw new Error("S1: precondition - the seeded rows were not rendered");
	nextGenerations = { generations: [] };
	const li1 = row("c1");
	const li2 = row("c2");

	await window.pollOnce();
	await sleep(10);

	if (row("c1") !== li1)
		throw new Error(
			"S1: c1's row node was replaced on an unchanged poll (DOM churn)",
		);
	if (!li1.isConnected)
		throw new Error("S1: c1's original row node is disconnected");
	if (row("c2") !== li2)
		throw new Error(
			"S1: c2's row node was replaced on an unchanged poll (DOM churn)",
		);
	if (!li2.isConnected)
		throw new Error("S1: c2's original row node is disconnected");
	const lis = [...document.querySelectorAll("#sidebar-list li[data-conv-id]")];
	if (lis.length !== 2)
		throw new Error(`S1: expected 2 rows, got ${lis.length}`);
	if (lis[0] !== li1 || lis[1] !== li2)
		throw new Error("S1: the row order changed on an unchanged poll");
	if (li1.querySelector(".conv-title")?.textContent !== "Alpha")
		throw new Error("S1: c1's title was not preserved");
	if (li2.querySelector(".conv-title")?.textContent !== "Beta")
		throw new Error("S1: c2's title was not preserved");
});

Deno.test("S2 a changed poll re-renders: the affected row gains its chrome", async () => {
	nextGenerations = {
		generations: [{ conversation_id: "c1", seq: 1, anchor_node: "run1" }],
	};
	await window.pollOnce();
	await sleep(10);

	if (JD.state.activeGenerations.c1 !== true)
		throw new Error(
			"S2: the poll did not record c1 in the active set: " +
				JSON.stringify(JD.state.activeGenerations),
		);
	if (JD.state.activeGenerations.c2 !== undefined)
		throw new Error(
			"S2: c2 was recorded active although the poll reported no generation for it: " +
				JSON.stringify(JD.state.activeGenerations),
		);

	const c1 = row("c1");
	const status = /** @type {HTMLElement | null} */ (
		c1.querySelector(".conv-status")
	);
	if (!status) throw new Error("S2: c1's row has no .conv-status");
	if (!status.classList.contains("conv-status-spinner"))
		throw new Error(
			`S2: c1's row is not the spinner variant (got ${JSON.stringify(status.className)})`,
		);
	const stop = /** @type {HTMLElement | null} */ (
		c1.querySelector(".conv-stop")
	);
	if (!stop) throw new Error("S2: c1's row has no Stop button");

	const c2Status = /** @type {HTMLElement | null} */ (
		row("c2").querySelector(".conv-status")
	);
	if (c2Status?.classList.contains("conv-status-spinner"))
		throw new Error(
			"S2: c2's row wrongly shows the generating chrome: " +
				JSON.stringify(c2Status.className),
		);
	if (row("c2").querySelector(".conv-stop"))
		throw new Error("S2: c2's row wrongly has a Stop button");
});

Deno.test("S3 a changed poll keeps row identity and updates the changed row in place", async () => {
	nextGenerations = { generations: [] };
	await window.pollOnce();
	await sleep(10);

	const li1 = row("c1");
	const li2 = row("c2");

	nextGenerations = {
		generations: [{ conversation_id: "c1", seq: 2, anchor_node: "run2" }],
	};
	await window.pollOnce();
	await sleep(10);

	if (row("c1") !== li1)
		throw new Error(
			"S3: c1's row node was replaced on a changed poll (DOM churn)",
		);
	if (!li1.isConnected)
		throw new Error("S3: c1's original row node is disconnected");
	if (row("c2") !== li2)
		throw new Error(
			"S3: c2's row node was replaced on a changed poll (DOM churn)",
		);
	if (!li2.isConnected)
		throw new Error("S3: c2's original row node is disconnected");

	const status = /** @type {HTMLElement | null} */ (
		li1.querySelector(".conv-status")
	);
	if (!status) throw new Error("S3: c1's row has no .conv-status");
	if (!status.classList.contains("conv-status-spinner"))
		throw new Error(
			`S3: c1's row did not gain the spinner variant in place (got ${JSON.stringify(status.className)})`,
		);
	if (!li1.querySelector(".conv-stop"))
		throw new Error("S3: c1's row did not gain the Stop button in place");
	const c2Status = /** @type {HTMLElement | null} */ (
		li2.querySelector(".conv-status")
	);
	if (c2Status?.classList.contains("conv-status-spinner"))
		throw new Error(
			"S3: c2's row wrongly shows the generating chrome: " +
				JSON.stringify(c2Status.className),
		);
	if (li2.querySelector(".conv-stop"))
		throw new Error("S3: c2's row wrongly has a Stop button");
	if (li1.querySelector(".conv-title")?.textContent !== "Alpha")
		throw new Error("S3: c1's title was not preserved");
	if (li2.querySelector(".conv-title")?.textContent !== "Beta")
		throw new Error("S3: c2's title was not preserved");
});

Deno.test("S4 a focused rename edit keeps its input node, focus, and value across a changed re-render", async () => {
	enterRenameViaMenu("c1");
	const input = /** @type {HTMLInputElement | null} */ (
		row("c1").querySelector(".conv-title-input")
	);
	if (!input) throw new Error("S4: the rename input did not appear");
	if (document.activeElement !== input)
		throw new Error("S4: the rename input was not auto-focused");
	if (input.value !== "Alpha")
		throw new Error(`S4: the draft was not pre-filled (${input.value})`);

	input.value = "Renamed";
	typeInto(input);

	nextGenerations = {
		generations: [
			{ conversation_id: "c1", seq: 3, anchor_node: "run3" },
			{ conversation_id: "c2", seq: 1, anchor_node: "run9" },
		],
	};
	await window.pollOnce();
	await sleep(10);

	const c2Status = /** @type {HTMLElement | null} */ (
		row("c2").querySelector(".conv-status")
	);
	if (!c2Status?.classList.contains("conv-status-spinner"))
		throw new Error(
			"S4: the changed poll did not re-render (c2 has no spinner): " +
				JSON.stringify(c2Status?.className),
		);

	if (input.value !== "Renamed")
		throw new Error(`S4: the typed value was lost (${input.value})`);
	if (document.activeElement !== input)
		throw new Error("S4: the re-render dropped the edit's focus");
	const after = /** @type {HTMLInputElement | null} */ (
		row("c1").querySelector(".conv-title-input")
	);
	if (after !== input)
		throw new Error(
			"S4: the rename input node was replaced on a changed re-render (keyed rows must skip the mid-rename row)",
		);

	keydown(input, "Escape");
	if (row("c1").querySelector(".conv-title-input"))
		throw new Error("S4: the cleanup Esc did not cancel the edit");
	if (row("c1").querySelector(".conv-title")?.textContent !== "Alpha")
		throw new Error("S4: the cancel did not revert the title");
});
