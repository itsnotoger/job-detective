/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * sidebar_churn_dom_test.js - plan-0156 increment 1 (the poll gate): the
 * generations poll must NOT rebuild the sidebar list when the
 * active-generation set is unchanged.
 *
 * The defect: pollOnce (generations.js) computed the set-level `changed`
 * flag but used it only to gate fetchConversations, calling
 * window.renderConversationList() unconditionally on every tick. With the
 * page idle (or mid-generation), the whole #sidebar-list was destroyed
 * (`listEl.innerHTML = ""`) and rebuilt every 2 seconds: spinner animation
 * phase restarts, hover reveals destroyed mid-hover, and the rows lost node
 * identity (impossible to inspect in devtools).
 *
 * The fix under test: the re-render is gated on `changed`. The poll still
 * detects every start/stop (that is what `changed` means); it just stops
 * re-rendering when there is nothing new.
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) is loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs - matching the other
 * DOM tests (pattern: sidebar_menu_dom_test.js). init() runs at eval (the
 * app.js IIFE) against the fetch stub below, so the sidebar list is
 * rendered from the seeded conversations before any scenario runs.
 * window.discoverActiveGenerations is no-opped (as in the menu test) so the
 * recurring 2s interval never arms and cannot hang the runner; the REAL
 * poll path is then driven per scenario through the public window.pollOnce
 * export, with the /generations stub deciding the active set.
 *
 * Covered:
 *  - an UNCHANGED poll (empty set, still empty) keeps every row node
 *    connected and identical (node identity: no delete-and-replace);
 *  - a CHANGED poll (a generation appears for c1) re-renders: c1's row
 *    gains its generating chrome (the conv-status-spinner class and the
 *    Stop button), and the set is recorded in state. Row identity across a
 *    changed render is increment 2's exposing test (until then a changed
 *    render still does the full wipe); it is deliberately NOT asserted
 *    here.
 *
 * Run: `deno task --cwd frontend test-one test/sidebar_churn_dom_test.js`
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

/**
 * The next /generations response body. The scenarios flip this to change
 * the active set between polls (the stub is the server's truth).
 * @type {{ generations: Array<{conversation_id: string, seq: number, anchor_node: string}> }}
 */
let nextGenerations = { generations: [] };

const JSON_HEADERS = { "Content-Type": "application/json" };

/**
 * The stub is GET-only (no scenario issues a write).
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

// No-op the recurring generations poll (it would hang the runner). The
// scenarios drive the REAL poll path themselves, via the public
// window.pollOnce export (the same function the armed interval would call).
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
/** @param {number} ms */
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// --- S1: an unchanged poll must not rebuild the rows --------------------------
// The exposing test (bug policy: fails pre-fix, passes post-gate).
//
// Pre-fix, pollOnce called window.renderConversationList() unconditionally;
// renderConversationList starts with `listEl.innerHTML = ""` and rebuilds
// every row, so the captured nodes are destroyed and re-created - the
// identity assertions below fail. Post-gate, `changed` is false for an
// unchanged set, no re-render happens, and the same nodes stay connected.
Deno.test("S1 an unchanged poll keeps the row nodes (no DOM churn)", async () => {
	// Precondition: init rendered both rows.
	if (document.querySelectorAll("#sidebar-list li[data-conv-id]").length !== 2)
		throw new Error("S1: precondition - the seeded rows were not rendered");
	nextGenerations = { generations: [] };
	const li1 = row("c1");
	const li2 = row("c2");

	// The real poll path, UNCHANGED active set (empty, still empty).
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
	// The rows are intact, in order, with their titles.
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

// --- S2: a changed poll still re-renders, with chrome on the affected row -----
// The gate must not swallow the update: when a generation APPEARS for c1 the
// poll sees changed=true, re-renders, and c1's row gains its generating
// chrome (spinner + Stop). Row identity across a changed render is
// deliberately NOT asserted: under a changed render the full wipe still
// happens until increment 2 lands (its exposing test is not this one).
Deno.test("S2 a changed poll re-renders: the affected row gains its chrome", async () => {
	// A generation appears for c1 (the set changed from the empty set S1 left).
	nextGenerations = {
		generations: [{ conversation_id: "c1", seq: 1, anchor_node: "run1" }],
	};
	await window.pollOnce();
	// pollOnce fires fetchConversations without awaiting it (the changed
	// path) - drain it so the final render is the one we assert on.
	await sleep(10);

	// The set was recorded (the poll detected the start).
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

	// c1's row shows its generating chrome: the spinner variant and the Stop
	// button.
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

	// c2's row is not generating (no chrome).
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
