/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

// DOM test harness for the JD sidebar menu: classic-script eval under happy-dom
// stubs, with geometry/scroll modeling (stubRect, scrollOn) so sidebar.js's real
// clip-walk and scroll-close paths run. The transient-UI liveness conventions
// these scenarios pin are documented in sidebar.js's JD-menu header.

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);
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

/** @type {{ status: number, details?: string }} */
let nextPatch = { status: 200 };

/** @type {{ status: number, details?: string }} */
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

window.discoverActiveGenerations = async () => {};

// Await a macrotask so init()'s awaited-fetch microtask chain drains before the scenarios run.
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
 * @returns {string}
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
	if (!items[1].className.includes("danger"))
		throw new Error(
			`S2: the Delete entry has no danger class (got ${JSON.stringify(items[1].className)})`,
		);
	const detailGets = requests.filter(
		(r) => r.path === "/conversations/c1" && r.method === "GET",
	);
	if (detailGets.length !== 0)
		throw new Error("S2: the ⋮ click selected the row (a detail GET fired)");
	closeJdMenu();
	if (openMenu()) throw new Error("S2: closeJdMenu did not close the menu");
});

Deno.test("S3 opening a second menu closes the first", () => {
	menuBtn("c1").click();
	if (!openMenu()) throw new Error("S3: the first menu did not open");
	menuBtn("c2").click();
	const menus = document.querySelectorAll(".jd-menu");
	if (menus.length !== 1)
		throw new Error(`S3: ${menus.length} menus open, expected exactly one`);
	closeJdMenu();
});

Deno.test("S4 outside mousedown and Escape close the menu", () => {
	menuBtn("c1").click();
	if (!openMenu()) throw new Error("S4: the menu did not open");

	const item = menuItems()[0];
	mousedown(item);
	if (!openMenu()) throw new Error("S4: a press inside the menu closed it");

	mousedown(document.body);
	if (openMenu())
		throw new Error("S4: the outside mousedown did not close the menu");

	menuBtn("c1").click();
	if (!openMenu()) throw new Error("S4: the menu did not reopen");
	keydown(document.body, "Escape");
	if (openMenu()) throw new Error("S4: Escape did not close the menu");
});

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
	const reopened = renameInput("c1");
	if (!reopened) throw new Error("S8: the edit closed after the failure");
	if (reopened.value !== "x".repeat(300))
		throw new Error(
			`S8: the re-created input lost the typed text (got ${JSON.stringify(reopened.value.slice(0, 8))}..., ${reopened.value.length} chars)`,
		);
	const c1 = JD.state.conversations.find((c) => c.id === "c1");
	if (c1?.title !== "Gamma")
		throw new Error("S8: the state changed after a failed PATCH");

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
	if (document.querySelector('#sidebar-list li[data-conv-id="c2"]'))
		throw new Error("S9: the deleted row is still rendered");
	if (JSON.stringify(rowOrder()) !== JSON.stringify(["c1"]))
		throw new Error(
			`S9: the list was not refetched without c2 (got ${JSON.stringify(rowOrder())})`,
		);
	const listGets = requests.filter(
		(r) => r.path === "/conversations" && r.method === "GET",
	);
	if (listGets.length !== 1)
		throw new Error(
			`S9: expected one list GET after the delete, got ${listGets.length}`,
		);
});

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

Deno.test("S12 deleting the open conversation returns to the no-conversation state", async () => {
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
	if (JD.state.inflightOps.c1 !== undefined)
		throw new Error("S12: the in-flight op gate was not cleared");
	if (document.querySelector(".conv-delete-error"))
		throw new Error("S12: the stale delete-error line is still rendered");
});

// stubRect supplies layout geometry happy-dom lacks; scrollOn fires scroll at the
// global as the app's window-capture listener sees it: scroll does not bubble, so a root capture listener sees every element's scroll.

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

	const messages = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);
	scrollOn(messages);
	if (!openMenu()) throw new Error("S13: a chat scroll closed the menu");
	scrollOn(messages);
	if (!openMenu()) throw new Error("S13: another chat scroll closed the menu");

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

	for (let i = 0; i < 2; i++) {
		window.renderConversationList();
		await window.fetchConversations();
	}
	if (openMenu() !== menu)
		throw new Error("S14: the re-render destroyed the open menu");
	if (menu.style.top !== top)
		throw new Error(`S14: the menu moved on re-render (${menu.style.top})`);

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
	if (document.activeElement !== first)
		throw new Error("S15: the rename input was not auto-focused");
	if (first.selectionStart !== 0 || first.selectionEnd !== first.value.length)
		throw new Error(
			`S15: the pre-filled text was not selected on entry (${first.selectionStart}-${first.selectionEnd})`,
		);

	first.value = "Gamma";
	typeInto(first);
	window.renderConversationList();

	const second = renameInput("r1");
	if (!second || second !== first)
		throw new Error(
			"S15: the re-render replaced the rename input (keyed rows must skip the mid-rename row)",
		);
	if (second.value !== "Gamma")
		throw new Error(`S15: the typed draft was lost (${second.value})`);
	if (document.activeElement !== second)
		throw new Error("S15: the re-render dropped the input's focus");
	if (requests.some((r) => r.method === "PATCH"))
		throw new Error(
			`S15: the re-render issued a PATCH: ${JSON.stringify(requests)}`,
		);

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
	if (menu.style.top !== "124px")
		throw new Error(
			`S16: the menu top is not button-bottom + gap (${menu.style.top})`,
		);
	if (menu.style.left !== "40px")
		throw new Error(`S16: the menu is not right-aligned (${menu.style.left})`);
	window.closeJdMenu();
});

Deno.test("S17 the menu still anchors UPWARD when the clip ancestor's bottom would clip it", async () => {
	reseed();
	await window.fetchConversations();
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 579 });
	stubRect(menuBtn("r1"), { top: 560, left: 20, right: 40, bottom: 576 });
	menuBtn("r1").click();
	const menu = openMenu();
	if (!menu) throw new Error("S17: the menu did not open");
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
	enterRenameViaMenu("r1");
	const input = renameInput("r1");
	if (!input) throw new Error("S18: the rename input did not appear");
	input.value = "  Alpha  ";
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

	window.renderConversationList();
	if (openMenu() !== menu)
		throw new Error("S20: the re-render destroyed the open menu");
	const second = renameInput("r1");
	if (!second || second !== first)
		throw new Error(
			"S20: the re-render replaced the rename input (keyed rows must skip the mid-rename row)",
		);
	if (second.value !== "Gamma")
		throw new Error(`S20: the typed draft was lost (${second.value})`);
	if (document.activeElement !== second)
		throw new Error("S20: the re-render dropped the input's focus");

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

Deno.test("S26 an in-flight PATCH must not destroy another conversation's rename edit", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	stubRect(menuBtn("r2"), { top: 20, left: 20, right: 40, bottom: 40 });

	enterRenameViaMenu("r1");
	const a1 = renameInput("r1");
	if (!a1) throw new Error("S26: the r1 rename input did not appear");
	a1.value = "Gamma";
	typeInto(a1);
	keydown(a1, "Enter"); // in-flight PATCH for r1; renamePending is now true

	a1.blur();
	enterRenameViaMenu("r2");
	const b = renameInput("r2");
	if (!b) throw new Error("S26: the r2 rename input did not appear");
	if (b.value !== "Beta")
		throw new Error(
			`S26: the r2 draft was clobbered by a stale capture (${JSON.stringify(b.value)}, want "Beta")`,
		);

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
	keydown(b2, "Escape");
	if (renameInput("r2"))
		throw new Error("S26: the cleanup Esc did not cancel the r2 edit");
});

// Regression guard: this passes on pre-fix code too (the dangle is inert in the harness), but it locks in the cleared state.
Deno.test("S27 a refetch that drops the edited row clears the dangling rename edit", async () => {
	reseed();
	await window.fetchConversations();
	requests.length = 0;
	stubRect(sidebarEl(), { top: 0, left: 0, right: 250, bottom: 600 });
	stubRect(menuBtn("r1"), { top: 20, left: 20, right: 40, bottom: 40 });
	stubRect(menuBtn("r2"), { top: 20, left: 20, right: 40, bottom: 40 });

	enterRenameViaMenu("r1");
	const a1 = renameInput("r1");
	if (!a1) throw new Error("S27: the r1 rename input did not appear");
	a1.value = "Zeta";
	typeInto(a1);

	convs.splice(
		convs.findIndex((c) => c.id === "r1"),
		1,
	);
	await window.fetchConversations();
	if (document.querySelector("#sidebar-list .conv-title-input"))
		throw new Error(
			"S27: a rename input lingered after its row left the refetched list",
		);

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
