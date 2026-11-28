/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * sidebar_menu_dom_test.js — plan-0054 frontend: the per-row ⋮ menu
 * (the app's first menu, D2) with its Rename entry (inc 1, D4, the inline
 * input) and its Delete entry (inc 2, confirm() + DELETE).
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) is loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs - matching the other
 * DOM tests. init() runs at eval (the app.js IIFE) against the fetch stub
 * below, so the sidebar list is rendered from the seeded conversations
 * before any scenario runs.
 *
 * Covered:
 *  - ⋮ on every row, at the very right of the action bar (D1/D6);
 *  - ⋮ click opens the menu (one Rename entry) WITHOUT selecting the row;
 *  - at most one menu open at a time;
 *  - outside mousedown and Escape close the menu; a press inside does not;
 *  - Rename: input pre-filled with the current title; Enter saves the
 *    trimmed title via PATCH, patches the list entry in place, re-renders
 *    WITHOUT a re-sort (D3/D4);
 *  - blank-after-trim Enter reverts without a request (D4);
 *  - Esc cancels without a request (D4);
 *  - a failed PATCH surfaces the raw details under the row and keeps the
 *    edit open (project error policy);
 *  - the menu has the Delete entry too (danger class);
 *  - Delete → confirm() → confirmed → DELETE issued for the right id →
 *    200 → row gone (list refetched);
 *  - confirm() cancelled → no request issued;
 *  - a 409 DELETE surfaces the raw details under the row and the row
 *    remains (no list mutation, no re-fetch);
 *  - deleting the OPEN conversation → no-conversation state (input
 *    cleared, conversation view active, header reset, in-flight gate
 *    cleared) then list refetch.
 *
 * Run: `deno task --cwd frontend test-one test/sidebar_menu_dom_test.js`
 */

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);
// The app code calls the bare `getComputedStyle` global (a browser standard
// the eval context does not inherit) — wire it to happy-dom's.
globalThis.getComputedStyle = /** @type {typeof getComputedStyle} */ (
	/** @type {unknown} */ (win.getComputedStyle.bind(win))
);
// The app code calls the bare `confirm` global (same treatment) — wire a
// controllable stub: the scenarios decide the answer and read the prompts.
/** @type {boolean} the next confirm()'s answer */
let confirmAnswer = true;
/** @type {string[]} the confirm() prompts, in order */
const confirmLog = [];
/**
 * @param {string} [message]
 * @returns {boolean}
 */
globalThis.confirm = (message) => {
	confirmLog.push(String(message ?? ""));
	return confirmAnswer;
};

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

// --- The seeded conversation list + the fetch stub ---------------------------

/** @type {Array<Record<string, unknown>>} the seeded list (c1 newest) */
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

/** @type {Array<{ method: string, path: string, body: string | null }>} */
const requests = [];

/**
 * The next PATCH's outcome (the error-path scenario flips this to 400 with
 * the backend's real details shape, `{ "details": ... }`).
 * @type {{ status: number, details?: string }}
 */
let nextPatch = { status: 200 };

/**
 * The next DELETE's outcome (the 409 scenario flips this to the backend's
 * real details shape, `{ "details": ... }`).
 * @type {{ status: number, details?: string }}
 */
let nextDelete = { status: 200 };

const JSON_HEADERS = { "Content-Type": "application/json" };

/**
 * @param {string | Request | URL} input
 * @param {RequestInit | undefined} [init]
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
	const method = String(init?.method ?? "GET").toUpperCase();
	if (method === "PATCH") {
		const body = typeof init?.body === "string" ? init.body : null;
		requests.push({ method, path, body });
		const id = path.split("/").filter(Boolean).pop() ?? "";
		const conv = convs.find((c) => c.id === id);
		if (!conv) {
			return Promise.resolve(
				new Response(
					JSON.stringify({ details: `unknown conversation: ${id}` }),
					{ status: 404, headers: JSON_HEADERS },
				),
			);
		}
		if (nextPatch.status !== 200) {
			return Promise.resolve(
				new Response(JSON.stringify({ details: nextPatch.details }), {
					status: nextPatch.status,
					headers: JSON_HEADERS,
				}),
			);
		}
		conv.title = JSON.parse(/** @type {string} */ (body)).title;
		return Promise.resolve(
			new Response(
				JSON.stringify({ status: "ok", id: conv.id, title: conv.title }),
				{ status: 200, headers: JSON_HEADERS },
			),
		);
	}
	if (method === "DELETE") {
		requests.push({ method, path, body: null });
		const id = path.split("/").filter(Boolean).pop() ?? "";
		const conv = convs.find((c) => c.id === id);
		if (!conv) {
			return Promise.resolve(
				new Response(
					JSON.stringify({
						details: `Conversation not found: ${id}`,
					}),
					{ status: 404, headers: JSON_HEADERS },
				),
			);
		}
		if (nextDelete.status !== 200) {
			return Promise.resolve(
				new Response(JSON.stringify({ details: nextDelete.details }), {
					status: nextDelete.status,
					headers: JSON_HEADERS,
				}),
			);
		}
		convs.splice(convs.indexOf(conv), 1);
		return Promise.resolve(
			new Response(JSON.stringify({ status: "ok", id: conv.id }), {
				status: 200,
				headers: JSON_HEADERS,
			}),
		);
	}
	requests.push({ method, path, body: null });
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
								? { generations: [] }
								: {};
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status: 200,
			headers: JSON_HEADERS,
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

// Let init() (the app.js IIFE, started by the eval above) finish: the whole
// microtask chain of its awaited fetches drains before this macrotask.
await new Promise((r) => setTimeout(r, 10));

// --- Helpers ------------------------------------------------------------------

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
/**
 * The row's ⋮ button.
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
/** @returns {HTMLElement | null} the open JD menu, or null when none */
const openMenu = () =>
	/** @type {HTMLElement | null} */ (document.querySelector(".jd-menu"));
/** @returns {HTMLButtonElement[]} the open menu's items, in order */
const menuItems = () => {
	const menu = openMenu();
	if (!menu) return [];
	return /** @type {HTMLButtonElement[]} */ ([
		...menu.querySelectorAll(".jd-menu-item"),
	]);
};
/**
 * The row's inline rename input, or null.
 * @param {string} convId
 * @returns {HTMLInputElement | null}
 */
const renameInput = (convId) =>
	/** @type {HTMLInputElement | null} */ (
		row(convId).querySelector(".conv-title-input")
	);
/**
 * @param {string} convId
 * @returns {string} the rendered title text ("" while the input is up)
 */
const titleText = (convId) =>
	row(convId).querySelector(".conv-title")?.textContent ?? "";
/**
 * @param {string} convId
 * @returns {string} the row's rename-error line text ("" when none)
 */
const renameErrorText = (convId) =>
	row(convId).querySelector(".conv-rename-error")?.textContent ?? "";
/**
 * @param {string} convId
 * @returns {string} the row's delete-error line text ("" when none)
 */
const deleteErrorText = (convId) =>
	row(convId).querySelector(".conv-delete-error")?.textContent ?? "";
/** @returns {string[]} the sidebar row conv ids, in DOM order */
const rowOrder = () =>
	/** @type {HTMLElement[]} */ ([
		...document.querySelectorAll("#sidebar-list li[data-conv-id]"),
	]).map((li) => li.dataset.convId ?? "");
/**
 * Dispatch a bubbling mousedown on `el` (a synthetic user press). The cast:
 * happy-dom's event classes are structurally distinct from the DOM-lib ones.
 * @param {Element} el
 */
const mousedown = (el) =>
	el.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.MouseEvent("mousedown", { bubbles: true, cancelable: true })
			)
		),
	);
/**
 * Dispatch a bubbling keydown on `el`.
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
/**
 * Click the row's ⋮ then its Rename entry — the full public path.
 * @param {string} convId
 */
function enterRenameViaMenu(convId) {
	menuBtn(convId).click();
	const items = menuItems();
	const rename = items.find((i) => i.textContent === "Rename");
	if (!rename) {
		throw new Error(
			`harness: no "Rename" menu entry, got ${JSON.stringify(items.map((i) => i.textContent))}`,
		);
	}
	rename.click();
}
/**
 * Click the row's ⋮ then its Delete entry — the full public path.
 * @param {string} convId
 */
function deleteViaMenu(convId) {
	menuBtn(convId).click();
	const items = menuItems();
	const del = items.find((i) => i.textContent === "Delete");
	if (!del) {
		throw new Error(
			`harness: no "Delete" menu entry, got ${JSON.stringify(items.map((i) => i.textContent))}`,
		);
	}
	del.click();
}
/** @param {number} ms */
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// --- S1: ⋮ on every row, at the very right of the action bar ------------------
Deno.test("S1 ⋮ is on every row, last in the action bar", () => {
	for (const id of ["c1", "c2"]) {
		const actions = /** @type {HTMLElement | null} */ (
			row(id).querySelector(".conv-actions")
		);
		if (!actions) throw new Error(`S1: ${id} has no .conv-actions`);
		const btns = actions.querySelectorAll(".conv-menu-btn");
		if (btns.length !== 1)
			throw new Error(`S1: ${id} has ${btns.length} ⋮ buttons, expected 1`);
		const last = actions.lastElementChild;
		if (!last?.classList.contains("conv-menu-btn"))
			throw new Error(
				`S1: ${id}'s ⋮ is not the last child of the action bar (last: ${last?.className ?? "none"})`,
			);
	}
});

// --- S2: ⋮ click opens the menu, does not select the row ----------------------
Deno.test("S2 ⋮ opens the menu without selecting the row", () => {
	requests.length = 0;
	menuBtn("c1").click();
	const menu = openMenu();
	if (!menu) throw new Error("S2: the menu did not open on ⋮ click");
	if (!document.body.contains(menu))
		throw new Error("S2: the menu is not appended to <body>");
	const items = menuItems();
	const labels = items.map((i) => i.textContent);
	if (labels.length !== 2 || labels[0] !== "Rename" || labels[1] !== "Delete")
		throw new Error(
			`S2: expected entries ["Rename","Delete"], got ${JSON.stringify(labels)}`,
		);
	// The Delete entry carries the danger class (the className hook).
	if (!items[1].className.includes("danger"))
		throw new Error(
			`S2: the Delete entry has no danger class (got ${JSON.stringify(items[1].className)})`,
		);
	// The click must not have selected the row: no conversation-detail GET.
	const detailGets = requests.filter(
		(r) => r.path === "/conversations/c1" && r.method === "GET",
	);
	if (detailGets.length !== 0)
		throw new Error("S2: the ⋮ click selected the row (a detail GET fired)");
	closeJdMenu();
	if (openMenu()) throw new Error("S2: closeJdMenu did not close the menu");
});

// --- S3: at most one menu open at a time ---------------------------------------
Deno.test("S3 opening a second menu closes the first", () => {
	menuBtn("c1").click();
	if (!openMenu()) throw new Error("S3: the first menu did not open");
	menuBtn("c2").click();
	const menus = document.querySelectorAll(".jd-menu");
	if (menus.length !== 1)
		throw new Error(`S3: ${menus.length} menus open, expected exactly one`);
	closeJdMenu();
});

// --- S4: outside mousedown and Escape close; a press inside does not -----------
Deno.test("S4 outside mousedown and Escape close the menu", () => {
	menuBtn("c1").click();
	if (!openMenu()) throw new Error("S4: the menu did not open");

	// A press INSIDE the menu does not close it.
	const item = menuItems()[0];
	mousedown(item);
	if (!openMenu()) throw new Error("S4: a press inside the menu closed it");

	// An outside mousedown closes it.
	mousedown(document.body);
	if (openMenu())
		throw new Error("S4: the outside mousedown did not close the menu");

	// Escape closes it.
	menuBtn("c1").click();
	if (!openMenu()) throw new Error("S4: the menu did not reopen");
	keydown(document.body, "Escape");
	if (openMenu()) throw new Error("S4: Escape did not close the menu");
});

// --- S5: rename happy path -------------------------------------------------------
Deno.test("S5 Rename: pre-filled input, Enter saves trimmed, no re-sort", async () => {
	requests.length = 0;
	enterRenameViaMenu("c1");

	const input = renameInput("c1");
	if (!input) throw new Error("S5: the title did not become an input");
	if (titleText("c1") !== "")
		throw new Error("S5: the title span is still present alongside the input");
	if (input.value !== "Alpha")
		throw new Error(
			`S5: the input is not pre-filled with the current title (got ${JSON.stringify(input.value)})`,
		);

	input.value = "  Gamma  ";
	keydown(input, "Enter");
	await sleep(10);

	const patches = requests.filter((r) => r.method === "PATCH");
	if (patches.length !== 1)
		throw new Error(
			`S5: expected exactly one PATCH, got ${patches.length} of ${requests.length} total`,
		);
	if (patches[0].path !== "/conversations/c1")
		throw new Error(`S5: the PATCH hit the wrong path: ${patches[0].path}`);
	const sent = /** @type {{ title: string }} */ (
		JSON.parse(/** @type {string} */ (patches[0].body))
	);
	if (sent.title !== "Gamma")
		throw new Error(
			`S5: the PATCH did not send the trimmed title (sent ${JSON.stringify(sent.title)})`,
		);

	// The entry is patched in place; the list order does not jiggle (D3).
	const c1 = JD.state.conversations.find((c) => c.id === "c1");
	if (c1?.title !== "Gamma")
		throw new Error(
			`S5: the list entry was not patched in place (title: ${c1?.title ?? "missing"})`,
		);
	if (JSON.stringify(rowOrder()) !== JSON.stringify(["c1", "c2"]))
		throw new Error(
			`S5: the list order changed (got ${JSON.stringify(rowOrder())})`,
		);
	if (renameInput("c1"))
		throw new Error("S5: the input is still present after the save");
	if (titleText("c1") !== "Gamma")
		throw new Error(
			`S5: the row does not show the new title (got ${JSON.stringify(titleText("c1"))})`,
		);
	if (row("c1").title !== "Gamma")
		throw new Error("S5: the row's tooltip (title attribute) was not updated");
});

// --- S6: blank-after-trim Enter reverts without a request ------------------------
Deno.test("S6 blank-after-trim Enter reverts without a request", async () => {
	requests.length = 0;
	enterRenameViaMenu("c1");
	const input = renameInput("c1");
	if (!input) throw new Error("S6: the title did not become an input");
	if (input.value !== "Gamma")
		throw new Error(
			`S6: the pre-fill is not the updated title (got ${JSON.stringify(input.value)})`,
		);

	input.value = "   ";
	keydown(input, "Enter");
	await sleep(10);

	if (requests.length !== 0)
		throw new Error(
			`S6: a blank-after-trim Enter issued a request (${requests.length})`,
		);
	if (renameInput("c1"))
		throw new Error("S6: the input is still present after a blank Enter");
	if (titleText("c1") !== "Gamma")
		throw new Error("S6: the title changed on a blank Enter");
});

// --- S7: Esc cancels without a request -------------------------------------------
Deno.test("S7 Esc cancels the rename without a request", async () => {
	requests.length = 0;
	enterRenameViaMenu("c1");
	const input = renameInput("c1");
	if (!input) throw new Error("S7: the title did not become an input");
	input.value = "Delta";
	keydown(input, "Escape");
	await sleep(10);

	if (requests.length !== 0)
		throw new Error(`S7: Esc issued a request (${requests.length})`);
	if (renameInput("c1"))
		throw new Error("S7: the input is still present after Esc");
	if (titleText("c1") !== "Gamma")
		throw new Error(
			`S7: the title changed on Esc (got ${JSON.stringify(titleText("c1"))})`,
		);
});

// --- S8: a failed PATCH surfaces the raw details and keeps the edit open ---------
Deno.test("S8 a failed PATCH shows the raw details and keeps the edit open", async () => {
	nextPatch = {
		status: 400,
		details: "title exceeds the 200-character limit (got 300 characters)",
	};
	requests.length = 0;
	enterRenameViaMenu("c1");
	const input = renameInput("c1");
	if (!input) throw new Error("S8: the title did not become an input");
	input.value = "x".repeat(300);
	keydown(input, "Enter");
	await sleep(10);

	const expected =
		"PATCH /conversations/c1 failed (HTTP 400): title exceeds the 200-character limit (got 300 characters)";
	if (renameErrorText("c1") !== expected)
		throw new Error(
			`S8: the error line is wrong (got ${JSON.stringify(renameErrorText("c1"))})`,
		);
	// The edit stays open (correct + Enter retries), and the state is untouched.
	const reopened = renameInput("c1");
	if (!reopened) throw new Error("S8: the edit closed after the failure");
	if (reopened.value !== "x".repeat(300))
		throw new Error(
			`S8: the re-created input lost the typed text (got ${JSON.stringify(reopened.value.slice(0, 8))}..., ${reopened.value.length} chars)`,
		);
	const c1 = JD.state.conversations.find((c) => c.id === "c1");
	if (c1?.title !== "Gamma")
		throw new Error("S8: the state changed after a failed PATCH");

	// A retry with a valid title succeeds and clears the error line.
	nextPatch = { status: 200 };
	reopened.value = "Final";
	keydown(reopened, "Enter");
	await sleep(10);
	if (renameErrorText("c1") !== "")
		throw new Error(
			`S8: the error line persisted after a successful retry (got ${JSON.stringify(renameErrorText("c1"))})`,
		);
	const c1b = JD.state.conversations.find((c) => c.id === "c1");
	if (c1b?.title !== "Final")
		throw new Error("S8: the successful retry did not patch the entry");
});

// --- S9: Delete (non-open): confirm → DELETE → row gone, list refetched --------
Deno.test("S9 Delete (non-open): confirm, DELETE for the right id, row gone", async () => {
	confirmAnswer = true;
	confirmLog.length = 0;
	requests.length = 0;

	deleteViaMenu("c2");
	await sleep(10);
	if (
		confirmLog.length !== 1 ||
		confirmLog[0] !== 'Delete conversation "Beta"?'
	)
		throw new Error(
			`S9: confirm() was not prompted with the row's title (got ${JSON.stringify(confirmLog)})`,
		);
	const dels = requests.filter((r) => r.method === "DELETE");
	if (dels.length !== 1 || dels[0].path !== "/conversations/c2")
		throw new Error(
			`S9: expected one DELETE /conversations/c2, got ${JSON.stringify(dels)}`,
		);
	// The row is gone (the refetched list no longer carries it).
	if (document.querySelector('#sidebar-list li[data-conv-id="c2"]'))
		throw new Error("S9: the deleted row is still rendered");
	if (JSON.stringify(rowOrder()) !== JSON.stringify(["c1"]))
		throw new Error(
			`S9: the list was not refetched without c2 (got ${JSON.stringify(rowOrder())})`,
		);
	// The list was actually re-fetched (not just re-rendered from stale state).
	const listGets = requests.filter(
		(r) => r.path === "/conversations" && r.method === "GET",
	);
	if (listGets.length !== 1)
		throw new Error(
			`S9: expected one list GET after the delete, got ${listGets.length}`,
		);
});

// --- S10: confirm() cancelled → no request issued -------------------------------
Deno.test("S10 a cancelled confirm issues no request", async () => {
	confirmAnswer = false;
	confirmLog.length = 0;
	requests.length = 0;

	deleteViaMenu("c1");
	await sleep(10);

	if (
		confirmLog.length !== 1 ||
		confirmLog[0] !== 'Delete conversation "Final"?'
	)
		throw new Error(
			`S10: confirm() was not prompted (got ${JSON.stringify(confirmLog)})`,
		);
	if (requests.length !== 0)
		throw new Error(
			`S10: a cancelled confirm still issued requests: ${JSON.stringify(requests)}`,
		);
	if (!document.querySelector('#sidebar-list li[data-conv-id="c1"]'))
		throw new Error("S10: the row vanished without a delete");
});

// --- S11: a 409 DELETE surfaces the raw details and the row remains -------------
Deno.test("S11 a 409 DELETE shows the raw details and the row remains", async () => {
	nextDelete = {
		status: 409,
		details: "conversation c1: a generation is already active",
	};
	confirmAnswer = true;
	confirmLog.length = 0;
	requests.length = 0;

	deleteViaMenu("c1");
	await sleep(10);

	const dels = requests.filter((r) => r.method === "DELETE");
	if (dels.length !== 1 || dels[0].path !== "/conversations/c1")
		throw new Error(
			`S11: expected one DELETE /conversations/c1, got ${JSON.stringify(dels)}`,
		);
	const expected =
		"DELETE /conversations/c1 failed (HTTP 409): conversation c1: a generation is already active";
	if (deleteErrorText("c1") !== expected)
		throw new Error(
			`S11: the error line is wrong (got ${JSON.stringify(deleteErrorText("c1"))})`,
		);
	// The row REMAINS: no list mutation on failure, and no re-fetch.
	if (!document.querySelector('#sidebar-list li[data-conv-id="c1"]'))
		throw new Error("S11: the row vanished after a failed DELETE");
	if (JSON.stringify(rowOrder()) !== JSON.stringify(["c1"]))
		throw new Error(
			`S11: the list changed after a failed DELETE (got ${JSON.stringify(rowOrder())})`,
		);
	const listGets = requests.filter(
		(r) => r.path === "/conversations" && r.method === "GET",
	);
	if (listGets.length !== 0)
		throw new Error(
			`S11: a failed DELETE refetched the list (${listGets.length})`,
		);
});

// --- S12: deleting the OPEN conversation returns to the no-conversation state ---
Deno.test("S12 deleting the open conversation returns to the no-conversation state", async () => {
	// Open c1 (the app's own "open" marker) — the state the app reaches via a
	// row-select; setting the input is a precondition, not a shortcut.
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	convIdInput.value = "c1";
	window.renderConversationList();
	if (
		!(
			/** @type {HTMLElement | null} */ (
				document.querySelector('#sidebar-list li[data-conv-id="c1"]')
			)?.classList.contains("active")
		)
	)
		throw new Error("S12: precondition — c1 is not the open (active) row");

	nextDelete = { status: 200 };
	confirmAnswer = true;
	confirmLog.length = 0;
	requests.length = 0;

	deleteViaMenu("c1");
	await sleep(10);

	// The no-conversation state (the New-Chat button's path): the open marker
	// is cleared, the conversation view is up (the home state lives in it),
	// the header is reset, the multi bar is not active.
	if (convIdInput.value !== "")
		throw new Error(
			`S12: current-conversation-id was not cleared (got ${JSON.stringify(convIdInput.value)})`,
		);
	const activeView = /** @type {HTMLElement | null} */ (
		document.querySelector(".view.active")
	);
	if (activeView?.id !== "conversation-view")
		throw new Error(
			`S12: the conversation view is not active (got ${activeView?.id ?? "none"})`,
		);
	const header = /** @type {HTMLElement | null} */ (
		document.getElementById("header-info")
	);
	if (header?.textContent !== "New Conversation")
		throw new Error(
			`S12: the header was not reset (got ${JSON.stringify(header?.textContent)})`,
		);
	if (window.isMultiInputBarActive() !== false)
		throw new Error("S12: the multi input bar is still active");
	// The delete itself: one DELETE, the row gone, the list re-fetched.
	const dels = requests.filter((r) => r.method === "DELETE");
	if (dels.length !== 1 || dels[0].path !== "/conversations/c1")
		throw new Error(
			`S12: expected one DELETE /conversations/c1, got ${JSON.stringify(dels)}`,
		);
	if (document.querySelector('#sidebar-list li[data-conv-id="c1"]'))
		throw new Error("S12: the deleted row is still rendered");
	const listGets = requests.filter(
		(r) => r.path === "/conversations" && r.method === "GET",
	);
	if (listGets.length !== 1)
		throw new Error(`S12: expected one list GET, got ${listGets.length}`);
	// The in-flight gate is cleaned up (no stuck send-lock).
	if (JD.state.inflightOps.c1 !== undefined)
		throw new Error("S12: the in-flight op gate was not cleared");
	// S11's error line is gone too (the fresh list resets it).
	if (document.querySelector(".conv-delete-error"))
		throw new Error("S12: the stale delete-error line is still rendered");
});
