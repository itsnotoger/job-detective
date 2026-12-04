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
 * Post-review (transient-UI liveness, the convention in sidebar.js):
 *  - a scroll of the CHAT scroll container keeps an open menu open; a
 *    scroll of the sidebar list (the menu's clip ancestor) still closes it;
 *  - full polling re-renders (renderConversationList + fetchConversations)
 *    keep the open menu open, at the same position, re-anchored at the row's
 *    surviving ⋮ button (keyed rows - the re-point is a no-op re-assignment
 *    in the ordinary case, and closes the menu if its row was deleted);
 *  - the menu opens BELOW the ⋮ (top = button bottom + 4px gap),
 *    right-aligned; it still anchors upward when the clip ancestor's
 *    bottom would clip it;
 *  - a focused rename edit survives a re-render: the keyed render skips the
 *    mid-rename row, so the same input keeps its typed draft, focus, and
 *    selection across a re-render (no re-creation, no capture/restore); the
 *    real blur then eager-saves exactly one PATCH for a changed title;
 *  - blur with an unchanged-after-trim value closes WITHOUT a request;
 *  - blur with a blank value reverts WITHOUT a request;
 *  - the open menu AND the focused rename edit survive a re-render
 *    together;
 *  - clicking the open menu's ⋮ again toggles it closed (no new menu, no
 *    side effects); a different row's ⋮ still closes the old menu and opens
 *    its own (one at a time);
 *  - the rename input's selection survives a re-render: the row is skipped,
 *    so the select-all from entry and a caret-only (collapsed) range both
 *    persist untouched - a re-render never re-selects an unselected value;
 *  - a re-render does NOT snap the sidebar scroll (the keyed render skips
 *    the mid-rename row, so there is no re-focus at all - the native
 *    focus-scroll that snapped the sidebar every poll is the bug the
 *    harness stub models);
 *  - a sidebar scroll that hides the rename row closes the edit with the
 *    SAME eager-save-on-close semantics as a blur (changed → one PATCH;
 *    unchanged → close, no request);
 *  - a chat scroll does NOT close the rename edit (only the sidebar's own
 *    scroll counts — the menu's clip-ancestor scoping, mirrored);
 *  - a cross-conversation rename race: an in-flight PATCH for A must not
 *    destroy an unrelated in-progress edit for B (the close paths are
 *    guarded by conversation ownership; the keyed render hands A's row back
 *    to its title span without touching B's input);
 *  - a refetch whose list lacks the edited row clears the dangling rename
 *    edit (no lingering input; a clean subsequent edit).
 *
 * Run: `deno task --cwd frontend test-one test/sidebar_menu_dom_test.js`
 */

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);
// The app code calls the bare `getComputedStyle` global (a browser standard
// the eval context does not inherit) — wire it to happy-dom's, modeling the
// real app's CSS (no stylesheets load in the harness): #sidebar is the
// scrolling list container (shell.css: overflow-y auto — the menu's clip
// ancestor) and the list rows carry the text-ellipsis overflow hidden
// (shared.css — NOT a scroll container; the clip walk must skip it).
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

// --- Post-review: transient-UI liveness (menu + rename edit across re-renders)
// S1-S12 consumed the seeded list (c1/c2 deleted); these scenarios reseed the
// stub and refetch through the app's public path (window.fetchConversations
// re-parses fresh JSON into JD.state and re-renders). The harness models the
// real app's geometry and scroll behavior:
//  - the getComputedStyle wiring above gives #sidebar overflow-y auto and the
//    rows overflow hidden (the clip walk's two overflows, distinguished);
//  - stubRect gives elements layout geometry (happy-dom has none);
//  - scrollOn models a scroll of `el` the way the app's window-capture scroll
//    listener sees it in a browser: the event fires at the global (the
//    harness's `window` is the Deno global — a separate event system from
//    happy-dom's tree) with e.target the scrolling element (scroll does not
//    bubble; a root capture listener sees every element's scroll).

/**
 * @param {Element} el
 * @param {{ top: number, left: number, right: number, bottom: number }} r
 */
const stubRect = (el, r) => {
	el.getBoundingClientRect = () =>
		/** @type {DOMRect} */ ({
			x: r.left,
			y: r.top,
			width: r.right - r.left,
			height: r.bottom - r.top,
			top: r.top,
			left: r.left,
			right: r.right,
			bottom: r.bottom,
			toJSON: () => ({}),
		});
};

/**
 * @param {Element} el
 */
const scrollOn = (el) => {
	const e = new Event("scroll");
	Object.defineProperty(e, "target", { value: el, configurable: true });
	globalThis.dispatchEvent(e);
};
// Model NATIVE focus-scroll (happy-dom omits it): a focus() WITHOUT
// preventScroll scrolls the focused element's scrollable ancestors into view
// — in the app, #sidebar (the user's "it scrolls to wherever the input is
// visible"). The app's contract is to pass preventScroll so a re-render's
// re-focus never snaps the sidebar; the sentinel below lets a test observe a
// violation via scrollTop. (The stub emulates the BROWSER's behavior; it is
// not an app-behavior hook.)
const nativeInputFocus = win.HTMLInputElement.prototype.focus;
/**
 * @param {FocusOptions} [options]
 * @this {HTMLInputElement}
 */
win.HTMLInputElement.prototype.focus = function (options) {
	Reflect.apply(nativeInputFocus, this, [options]);
	if (!options?.preventScroll) {
		const sb = /** @type {HTMLElement | null} */ (
			document.getElementById("sidebar")
		);
		if (sb?.contains(this)) sb.scrollTop = 4242;
	}
};

/**
 * Model typing into `el`: a bubbling input event (the oninput handler syncs
 * the draft).
 * @param {HTMLInputElement} el
 */
const typeInto = (el) => {
	el.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("input", { bubbles: true }))
		),
	);
};

/** @returns {HTMLElement} */
const sidebarEl = () =>
	/** @type {HTMLElement} */ (document.getElementById("sidebar"));

/** Reseed the stub list (S1-S12 consumed it); the test refetches. */
const reseed = () => {
	convs.length = 0;
	convs.push(
		{
			id: "r1",
			title: "Alpha",
			model_id: "m1",
			kind: "chat",
			unseen: false,
			revision: 3,
			last_seen_revision: 3,
			updated_at: "2026-11-02T00:00:00Z",
		},
		{
			id: "r2",
			title: "Beta",
			model_id: "m1",
			kind: "chat",
			unseen: false,
			revision: 1,
			last_seen_revision: 1,
			updated_at: "2026-11-01T00:00:00Z",
		},
	);
};

Deno.test("S13 chat scroll keeps the menu open; the sidebar's own scroll closes it", async () => {
	reseed();
	await window.fetchConversations();
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 100, left: 20, right: 40, bottom: 120 });
	menuBtn("r1").click();
	if (!openMenu()) throw new Error("S13: the menu did not open");

	// A scroll of the chat (its container is scrolled constantly while the
	// view is pinned to the bottom) must NOT close the menu — it is not the
	// menu's clipping ancestor.
	const messages = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	scrollOn(messages);
	if (!openMenu()) throw new Error("S13: a chat scroll closed the menu");
	scrollOn(messages);
	if (!openMenu()) throw new Error("S13: another chat scroll closed the menu");

	// A scroll of the sidebar — the menu's OWN clipping ancestor — still
	// closes it (a fixed menu would desync from its anchor as the list
	// scrolls; the original rationale stands for its own anchor).
	scrollOn(sidebarEl());
	if (openMenu())
		throw new Error("S13: the sidebar's own scroll did not close the menu");
});

Deno.test("S14 the open menu survives full polling re-renders, positioned and re-anchored", async () => {
	reseed();
	await window.fetchConversations();
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 100, left: 20, right: 40, bottom: 120 });
	menuBtn("r1").click();
	const menu = openMenu();
	if (!menu) throw new Error("S14: the menu did not open");
	const top = menu.style.top;
	if (top !== "124px")
		throw new Error(`S14: the menu opened at the wrong top (${top})`);

	// Two full polling re-renders: pollOnce (generations.js) re-renders on
	// a changed active set (plan-0156 inc 1) and, on change, fetches the
	// list (which re-renders again after the refetch).
	for (let i = 0; i < 2; i++) {
		window.renderConversationList();
		await window.fetchConversations();
	}
	if (openMenu() !== menu)
		throw new Error("S14: the re-render destroyed the open menu");
	if (menu.style.top !== top)
		throw new Error(`S14: the menu moved on re-render (${menu.style.top})`);

	// The anchor was re-pointed at the row's SURVIVING ⋮ (keyed rows): a
	// press on it must not close the menu (the outside-click rule sees it as
	// the anchor, not as an outside press).
	mousedown(menuBtn("r1"));
	if (openMenu() !== menu)
		throw new Error(
			"S14: a press on the surviving ⋮ closed the menu (anchor not re-pointed)",
		);
	window.closeJdMenu();
	if (openMenu()) throw new Error("S14: cleanup — the menu is still open");
});

Deno.test("S15 a focused rename edit survives a re-render; the real blur then eager-saves", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;

	enterRenameViaMenu("r1");
	const first = renameInput("r1");
	if (!first) throw new Error("S15: the rename input did not appear");
	// Auto-focused on entry (the user's report: it should focus), with the
	// pre-filled text selected on that first focus (standard inline edit).
	if (document.activeElement !== first)
		throw new Error("S15: the rename input was not auto-focused");
	if (first.selectionStart !== 0 || first.selectionEnd !== first.value.length)
		throw new Error(
			`S15: the pre-filled text was not selected on entry (${first.selectionStart}-${first.selectionEnd})`,
		);

	// Type a new title (the draft), then an unrelated re-render (a poll).
	first.value = "Gamma";
	typeInto(first);
	window.renderConversationList();

	// The keyed render skips the mid-rename row: the SAME input node keeps
	// its typed draft and its focus (no re-creation, no capture/restore, no
	// re-focus).
	const second = renameInput("r1");
	if (!second || second !== first)
		throw new Error(
			"S15: the re-render replaced the rename input (keyed rows must skip the mid-rename row)",
		);
	if (second.value !== "Gamma")
		throw new Error(`S15: the typed draft was lost (${second.value})`);
	if (document.activeElement !== second)
		throw new Error("S15: the re-render dropped the input's focus");
	// The re-render itself issued no request:
	if (requests.some((r) => r.method === "PATCH"))
		throw new Error(
			`S15: the re-render issued a PATCH: ${JSON.stringify(requests)}`,
		);

	// A REAL blur (the user moves away) → eager save: exactly one PATCH with
	// the trimmed value; the entry is patched in place.
	second.blur();
	await sleep(10);
	const patches = requests.filter((r) => r.method === "PATCH");
	if (patches.length !== 1 || patches[0].path !== "/conversations/r1")
		throw new Error(`S15: expected one PATCH, got ${JSON.stringify(patches)}`);
	if (patches[0].body !== JSON.stringify({ title: "Gamma" }))
		throw new Error(`S15: wrong PATCH body (${patches[0].body})`);
	if (renameInput("r1"))
		throw new Error("S15: the input is still up after the save");
	if (titleText("r1") !== "Gamma")
		throw new Error(
			`S15: the title was not patched in place (${titleText("r1")})`,
		);
});

Deno.test("S16 the menu opens BELOW the ⋮ (top = button bottom + gap), right-aligned", async () => {
	reseed();
	await window.fetchConversations();
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 100, left: 20, right: 40, bottom: 120 });
	menuBtn("r1").click();
	const menu = openMenu();
	if (!menu) throw new Error("S16: the menu did not open");
	// The classic right-click position: below the anchor (120 + 4). The old
	// clip walk stopped at the row's overflow:hidden (a zero rect in the
	// harness, as in the real app the li is far shorter than the menu) and
	// anchored UPWARD — above the ellipsis.
	if (menu.style.top !== "124px")
		throw new Error(
			`S16: the menu top is not button-bottom + gap (${menu.style.top})`,
		);
	// Right-aligned to the anchor's right edge (the harness menu width is 0):
	if (menu.style.left !== "40px")
		throw new Error(`S16: the menu is not right-aligned (${menu.style.left})`);
	window.closeJdMenu();
});

Deno.test("S17 the menu still anchors UPWARD when the clip ancestor's bottom would clip it", async () => {
	reseed();
	await window.fetchConversations();
	// A row near the end of a scrolled list: the sidebar's visible bottom is
	// just past the row, so a downward menu would clip (576 + 4 > 579, even
	// with the harness's 0-height menu).
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 579 });
	stubRect(menuBtn("r1"), { top: 560, left: 20, right: 40, bottom: 576 });
	menuBtn("r1").click();
	const menu = openMenu();
	if (!menu) throw new Error("S17: the menu did not open");
	// Anchored up: top = max(clip.top + 4, anchor.top - gap - height)
	// = 560 - 4.
	if (menu.style.top !== "556px")
		throw new Error(
			`S17: the upward fallback did not anchor up (${menu.style.top})`,
		);
	window.closeJdMenu();
});

Deno.test("S18 blur with an unchanged (after trim) value closes WITHOUT a request", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	enterRenameViaMenu("r1"); // pre-filled "Alpha"
	const input = renameInput("r1");
	if (!input) throw new Error("S18: the rename input did not appear");
	input.value = "  Alpha  "; // trims to the current title
	typeInto(input);
	input.blur();
	await sleep(10);
	if (renameInput("r1"))
		throw new Error("S18: the edit is still open after the blur");
	if (titleText("r1") !== "Alpha")
		throw new Error(`S18: the title changed (${titleText("r1")})`);
	if (requests.some((r) => r.method === "PATCH"))
		throw new Error(
			`S18: an unchanged edit issued a PATCH: ${JSON.stringify(requests)}`,
		);
});

Deno.test("S19 blur with a blank value reverts WITHOUT a request", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	enterRenameViaMenu("r1");
	const input = renameInput("r1");
	if (!input) throw new Error("S19: the rename input did not appear");
	input.value = "   ";
	typeInto(input);
	input.blur();
	await sleep(10);
	if (renameInput("r1"))
		throw new Error("S19: the edit is still open after the blur");
	if (titleText("r1") !== "Alpha")
		throw new Error(`S19: the title changed (${titleText("r1")})`);
	if (requests.some((r) => r.method === "PATCH"))
		throw new Error(
			`S19: a blank edit issued a PATCH: ${JSON.stringify(requests)}`,
		);
});

Deno.test("S20 the open menu AND the focused rename edit survive a re-render together", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });

	// Both transient UIs active at once: the rename edit on r1 (focused,
	// mid-draft) and the menu open on r2.
	enterRenameViaMenu("r1");
	const first = renameInput("r1");
	if (!first || document.activeElement !== first)
		throw new Error("S20: the rename edit did not start focused");
	first.value = "Gamma";
	typeInto(first);
	stubRect(menuBtn("r2"), { top: 200, left: 20, right: 40, bottom: 220 });
	menuBtn("r2").click();
	const menu = openMenu();
	if (!menu) throw new Error("S20: the menu did not open");

	// An unrelated re-render (a poll): both must survive.
	window.renderConversationList();
	if (openMenu() !== menu)
		throw new Error("S20: the re-render destroyed the open menu");
	// The keyed render skips the mid-rename row: the SAME input node keeps
	// its typed draft and its focus (no re-creation, no re-focus).
	const second = renameInput("r1");
	if (!second || second !== first)
		throw new Error(
			"S20: the re-render replaced the rename input (keyed rows must skip the mid-rename row)",
		);
	if (second.value !== "Gamma")
		throw new Error(`S20: the typed draft was lost (${second.value})`);
	if (document.activeElement !== second)
		throw new Error("S20: the re-render dropped the input's focus");

	// Both are still fully functional afterwards: a press on the menu's
	// re-pointed anchor does not close it; the real blur eager-saves.
	mousedown(menuBtn("r2"));
	if (openMenu() !== menu)
		throw new Error(
			"S20: a press on the surviving ⋮ closed the menu (anchor not re-pointed)",
		);
	window.closeJdMenu();
	second.blur();
	await sleep(10);
	const patches = requests.filter((r) => r.method === "PATCH");
	if (
		patches.length !== 1 ||
		patches[0].body !== JSON.stringify({ title: "Gamma" })
	)
		throw new Error(
			`S20: the eager save after the re-render is wrong (${JSON.stringify(patches)})`,
		);
	if (titleText("r1") !== "Gamma")
		throw new Error(
			`S20: the title was not patched in place (${titleText("r1")})`,
		);
});

Deno.test("S21 clicking the ⋮ again toggles the open menu closed", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	stubRect(menuBtn("r2"), { top: 60, left: 20, right: 40, bottom: 80 });

	// Open r1's menu, then click the SAME ⋮ again: standard menu toggle —
	// closed, with no new menu and no side effects.
	menuBtn("r1").click();
	const first = openMenu();
	if (!first) throw new Error("S21: the menu did not open");
	menuBtn("r1").click();
	if (openMenu()) throw new Error("S21: clicking the ⋮ again left a menu open");
	if (renameInput("r1"))
		throw new Error("S21: the toggle left the rename edit open");
	if (titleText("r1") !== "Alpha")
		throw new Error(`S21: the row title changed (${titleText("r1")})`);
	if (requests.some((r) => r.method === "PATCH" || r.method === "DELETE"))
		throw new Error(
			`S21: the toggle issued requests (${JSON.stringify(requests)})`,
		);

	// A DIFFERENT row's ⋮ keeps the one-at-a-time behavior: close the old
	// menu, open the new one.
	menuBtn("r1").click();
	const m1 = openMenu();
	if (!m1) throw new Error("S21: r1's menu did not reopen");
	menuBtn("r2").click();
	const m2 = openMenu();
	if (!m2 || m2 === m1)
		throw new Error("S21: the cross-row open did not swap to r2's menu");
	if (menuItems().length !== 2)
		throw new Error("S21: r2's menu is missing its items");
	window.closeJdMenu();
});

Deno.test("S22 the rename input's selection survives a re-render", async () => {
	reseed();
	await window.fetchConversations();
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	enterRenameViaMenu("r1");
	const first = renameInput("r1");
	if (!first) throw new Error("S22: the rename input did not appear");
	if (first.selectionStart !== 0 || first.selectionEnd !== first.value.length)
		throw new Error("S22: entering the edit did not select the full title");

	// A poll re-render must keep the selection (the keyed render skips the
	// mid-rename row, so the same node keeps it) - not drop it to a bare
	// focus (caret at the end).
	window.renderConversationList();
	const second = renameInput("r1");
	if (!second || second !== first)
		throw new Error(
			"S22: the re-render replaced the input (keyed rows must skip the mid-rename row)",
		);
	if (document.activeElement !== second)
		throw new Error("S22: the re-render dropped the input's focus");
	if (
		second.selectionStart !== 0 ||
		second.selectionEnd !== second.value.length
	)
		throw new Error(
			`S22: the selection was lost by the re-render (got ${second.selectionStart}-${second.selectionEnd})`,
		);

	// Caret-only variant: a collapsed caret mid-text survives too (and a
	// re-render must NOT re-select a previously-unselected value).
	second.selectionStart = 2;
	second.selectionEnd = 2;
	if (second.selectionStart !== 2 || second.selectionEnd !== 2)
		throw new Error("S22: the harness cannot place a caret mid-text");
	window.renderConversationList();
	const third = renameInput("r1");
	if (!third || third !== first)
		throw new Error(
			"S22: the second re-render replaced the input (keyed rows must skip the mid-rename row)",
		);
	if (third.selectionStart !== 2 || third.selectionEnd !== 2)
		throw new Error(
			`S22: the caret was lost by the re-render (got ${third.selectionStart}-${third.selectionEnd})`,
		);
	keydown(third, "Escape");
	if (renameInput("r1"))
		throw new Error("S22: the cleanup Esc did not cancel the edit");
});

Deno.test("S23 a re-render of a skipped rename row does not snap the sidebar scroll", async () => {
	reseed();
	await window.fetchConversations();
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	enterRenameViaMenu("r1");
	const first = renameInput("r1");
	if (!first || document.activeElement !== first)
		throw new Error("S23: the rename edit did not start focused");

	// The user has scrolled the sidebar (the edit's row in view); a poll
	// re-render must NOT snap it. The keyed render skips the mid-rename row
	// entirely - no re-creation, no re-focus - so no native focus-scroll can
	// fire (the focus stub models a bare focus() as a scrollTop change).
	sidebarEl().scrollTop = 400;
	window.renderConversationList();
	if (sidebarEl().scrollTop !== 400)
		throw new Error(
			`S23: the re-render moved the sidebar scroll (scrollTop ${sidebarEl().scrollTop}, want 400)`,
		);
	const second = renameInput("r1");
	if (!second || second !== first)
		throw new Error(
			"S23: the re-render replaced the input (keyed rows must skip the mid-rename row)",
		);
	if (document.activeElement !== second)
		throw new Error("S23: the re-render dropped the input's focus");
	keydown(second, "Escape");
	if (renameInput("r1"))
		throw new Error("S23: the cleanup Esc did not cancel the edit");
});

Deno.test("S24 a sidebar scroll that hides the rename row closes the edit (eager-save)", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });

	// (a) CHANGED draft: rename r1 to Gamma, then the sidebar scrolls the row
	// fully out of the visible viewport → the edit closes and eager-saves
	// exactly one PATCH (the SAME close-on-blur semantics — a scroll away is
	// a close, not a cancel).
	enterRenameViaMenu("r1");
	let input = renameInput("r1");
	if (!input) throw new Error("S24: the rename input did not appear");
	input.value = "Gamma";
	typeInto(input);
	stubRect(row("r1"), { top: 650, left: 0, right: 250, bottom: 690 });
	scrollOn(sidebarEl());
	await sleep(10);
	if (renameInput("r1"))
		throw new Error("S24: the edit is still open after the row scrolled away");
	const patches = requests.filter((r) => r.method === "PATCH");
	if (
		patches.length !== 1 ||
		patches[0].body !== JSON.stringify({ title: "Gamma" })
	)
		throw new Error(
			`S24: the scroll-close eager save is wrong (${JSON.stringify(patches)})`,
		);
	if (titleText("r1") !== "Gamma")
		throw new Error(
			`S24: the title was not patched in place (${titleText("r1")})`,
		);

	// (b) UNCHANGED draft: re-enter (pre-filled with the now-stored Gamma),
	// scroll the row away with no edit → close WITHOUT a request.
	requests.length = 0;
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	enterRenameViaMenu("r1");
	input = renameInput("r1");
	if (!input) throw new Error("S24b: the rename input did not appear");
	if (input.value !== "Gamma")
		throw new Error(`S24b: the re-entered draft is wrong (${input.value})`);
	stubRect(row("r1"), { top: 650, left: 0, right: 250, bottom: 690 });
	scrollOn(sidebarEl());
	await sleep(10);
	if (renameInput("r1"))
		throw new Error("S24b: the edit is still open after the row scrolled away");
	if (titleText("r1") !== "Gamma")
		throw new Error(`S24b: the title changed (${titleText("r1")})`);
	if (requests.some((r) => r.method === "PATCH"))
		throw new Error(
			`S24b: an unchanged scroll-close issued a PATCH (${JSON.stringify(requests)})`,
		);
});

Deno.test("S25 a chat scroll does not close the rename edit", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	enterRenameViaMenu("r1");
	const input = renameInput("r1");
	if (!input || document.activeElement !== input)
		throw new Error("S25: the rename edit did not start focused");

	// A scroll of the chat (constantly happening while the view is pinned to
	// the bottom) must NOT close the edit — only the sidebar's own scroll
	// counts (the menu's clip-ancestor scoping, mirrored).
	const messages = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	scrollOn(messages);
	if (!renameInput("r1"))
		throw new Error("S25: a chat scroll closed the rename edit");
	if (document.activeElement !== renameInput("r1"))
		throw new Error("S25: a chat scroll dropped the edit's focus");
	if (requests.some((r) => r.method === "PATCH"))
		throw new Error(
			`S25: a chat scroll issued a PATCH (${JSON.stringify(requests)})`,
		);
	keydown(input, "Escape");
	if (renameInput("r1"))
		throw new Error("S25: the cleanup Esc did not cancel the edit");
});

// --- S26: a cross-conversation rename race must not destroy an unrelated edit
Deno.test("S26 an in-flight PATCH must not destroy another conversation's rename edit", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	stubRect(menuBtn("r2"), { top: 20, left: 20, right: 40, bottom: 40 });

	// Edit r1 (Alpha) → type a new title → Enter. The PATCH goes in flight
	// (renamePending set synchronously); the edit stays open until the
	// response lands.
	enterRenameViaMenu("r1");
	const a1 = renameInput("r1");
	if (!a1) throw new Error("S26: the r1 rename input did not appear");
	a1.value = "Gamma";
	typeInto(a1);
	keydown(a1, "Enter"); // in-flight PATCH for r1; renamePending is now true

	// The user moves to r2: focus leaves r1's input. Model the browser's blur
	// explicitly (happy-dom does not fire it on a click). r1's blur-save hits
	// the renamePending guard and no-ops (no second PATCH); r1's input stays
	// in the DOM because its save never closed it.
	a1.blur();
	// Enter r2's edit. r1's input is STILL in the DOM (its save is in flight):
	// the keyed render hands r1's row back to its title span (no capture
	// exists) and creates r2's fresh input from its own draft.
	enterRenameViaMenu("r2");
	const b = renameInput("r2");
	if (!b) throw new Error("S26: the r2 rename input did not appear");
	if (b.value !== "Beta")
		throw new Error(
			`S26: the r2 draft was clobbered by a stale capture (${JSON.stringify(b.value)}, want "Beta")`,
		);

	// r1's in-flight PATCH resolves. A correct saveRename closes only r1's
	// (already-gone) edit and leaves r2's edit untouched.
	await sleep(10);
	const b2 = renameInput("r2");
	if (!b2)
		throw new Error(
			"S26: the r1 save destroyed the unrelated r2 edit (no r2 input left)",
		);
	if (b2.value !== "Beta")
		throw new Error(
			`S26: the r2 draft was lost to the r1 save (${JSON.stringify(b2.value)}, want "Beta")`,
		);
	// Exactly ONE PATCH total (r1's): the r1 blur-save was a no-op on the
	// pending guard, and r2 was never saved.
	const patches = requests.filter((r) => r.method === "PATCH");
	if (patches.length !== 1)
		throw new Error(
			`S26: expected exactly one PATCH, got ${JSON.stringify(patches)}`,
		);
	if (
		patches[0].path !== "/conversations/r1" ||
		patches[0].body !== JSON.stringify({ title: "Gamma" })
	)
		throw new Error(`S26: the PATCH is wrong (${JSON.stringify(patches[0])})`);
	if (titleText("r1") !== "Gamma")
		throw new Error(
			`S26: r1's title was not patched in place (${titleText("r1")})`,
		);
	// Cleanup: cancel the surviving r2 edit.
	keydown(b2, "Escape");
	if (renameInput("r2"))
		throw new Error("S26: the cleanup Esc did not cancel the r2 edit");
});

// --- S27: a refetch that drops the edited row clears the dangling edit
// Regression guard for the dangling-state nit: in the harness the dangle is
// inert (the refetch render removes the dead row's input, and the scroll-close
// listener is deduped), so this PASSES on pre-fix code too — but it locks in
// the cleared state: no lingering input, a clean subsequent edit, a working
// scroll-close (the listener was re-managed, not left attached to a dead row).
Deno.test("S27 a refetch that drops the edited row clears the dangling rename edit", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	stubRect(menuBtn("r2"), { top: 20, left: 20, right: 40, bottom: 40 });

	// Begin editing r1 (Alpha), typing a changed draft.
	enterRenameViaMenu("r1");
	const a1 = renameInput("r1");
	if (!a1) throw new Error("S27: the r1 rename input did not appear");
	a1.value = "Zeta";
	typeInto(a1);

	// r1 vanishes from the refetched list (deleted elsewhere). Its edit's row is
	// gone: a correct fetchConversations clears the dangling edit (and its
	// scroll-close listener) — no rename input may linger after the refetch.
	convs.splice(
		convs.findIndex((c) => c.id === "r1"),
		1,
	);
	await window.fetchConversations();
	if (document.querySelector("#sidebar-list .conv-title-input"))
		throw new Error(
			"S27: a rename input lingered after its row left the refetched list",
		);

	// A subsequent edit starts clean with its OWN draft (no stale capture) and a
	// working scroll-close (the listener was re-managed, not left on a dead row).
	enterRenameViaMenu("r2");
	const b = renameInput("r2");
	if (!b) throw new Error("S27: the r2 rename input did not appear");
	if (b.value !== "Beta")
		throw new Error(
			`S27: the r2 draft was clobbered (${JSON.stringify(b.value)}, want "Beta")`,
		);
	b.value = "Delta";
	typeInto(b);
	stubRect(row("r2"), { top: 650, left: 0, right: 250, bottom: 690 });
	scrollOn(sidebarEl());
	await sleep(10);
	if (renameInput("r2"))
		throw new Error("S27: the r2 edit did not close on a sidebar scroll");
	const patches = requests.filter((r) => r.method === "PATCH");
	if (
		patches.length !== 1 ||
		patches[0].body !== JSON.stringify({ title: "Delta" })
	)
		throw new Error(
			`S27: the r2 scroll-close eager save is wrong (${JSON.stringify(patches)})`,
		);
});
