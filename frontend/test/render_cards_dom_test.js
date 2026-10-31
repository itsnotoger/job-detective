/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * render_cards_dom_test.js — plan 0115 Inc 1: the happy-dom harness + the
 * first real DOM test (the 0113 DOM-test beta).
 *
 * The test is RED BY DESIGN (red-before-fix): it encodes the DESIRED
 * behavior of plan 0115 Inc 2 — a multi input bar rendered into the
 * `#composer` slot for a multi-call `ask_calibration` pause — which does
 * NOT exist in current code. All five assertions MUST FAIL against the
 * current render path; Inc 2 lands the bar and they all go GREEN. A
 * harness error (a load-order crash, a ReferenceError from a missing
 * stub) is NOT a valid RED — the harness must load and run cleanly,
 * failing only on the five behavioral assertions.
 *
 * Harness fidelity (the fixed constraints, plan 0115 Design decision 9):
 * the frontend files are classic scripts (index.html :391-415, no
 * `type="module"`), so cross-file bare references (`messagesDiv`,
 * `attachMessageChrome`, `pendingAskCalibration`, …) resolve via the
 * browser's ONE global scope: top-level `function`/`var` become global-
 * object properties (writable) and top-level `const`/`let` become global
 * lexical bindings visible to every later script. The harness reproduces
 * that with a SINGLE indirect eval (`globalThis.eval(text)`) of the four
 * REAL file texts concatenated in index.html order: one eval has one
 * lexical environment, so the cross-file `const` references (state.js's
 * `state`, render_core.js's `messagesDiv`) resolve exactly as in the
 * browser, and — no file carries a `"use strict"` directive — the
 * `function`/`var` declarations land on the global object, writable (the
 * spy below reassigns `attachMessageChrome`) and reachable from this
 * module. (Per-file evals CANNOT emulate this: in Deno/V8 an eval's
 * `const`/`let` do not leak to later eval calls — only `var`/`function`
 * reach the global object.) No file is modified for testability:
 * `appendRunCard` stays private (NOT a window export —
 * types/render_cards.d.ts documents that by design) yet is globally
 * reachable after the eval, and type-checks against the existing
 * `declare function appendRunCard`.
 *
 * Pre-created document slots (both BEFORE the render files load):
 *   - `#messages` — render_core.js:44-46 reads it at load time (missing →
 *     rendering disabled at :49-51).
 *   - `#composer` — VERBATIM from index.html:126-132 (the reserved empty
 *     `#composer-attachments` + the `.composer-row` holding
 *     `#message-input` + `#send-btn`). The multi input bar mounts INTO
 *     this slot (Inc 2); the RED assertions target it (the form's home is
 *     the composer, not the run card).
 *
 * `attachMessageChrome` is replaced with a CAPTURE-SPY before the render:
 * the real one (render_core.js:366+) throws a contract violation for the
 * synthetic fixture (the C's `run_id` has no resolvable head in
 * `messageById`). appendRunCard's try/catch tolerates that throw (the card
 * renders without the badge), but the SECONDARY assertion needs the chrome
 * options the real code COMPUTED (`hideContinue` is derived in
 * appendRunCard's C/R terminal branch and passed in) — the spy records
 * `(messageEl, role, messageId, options)` and returns without throwing,
 * keeping the assertion deterministic without run-chain archaeology.
 *
 * Part of the gate: `deno task --cwd frontend validate` (chained into
 * `validate`). Run directly: `deno task --cwd frontend test` (or `deno
 * test --config test/deno.json test/render_cards_dom_test.js` from
 * `frontend/` — the test config `test/deno.json` resolves the `happy-dom`
 * import and type-checks under its own `test/deno.lock`).
 */

// --- The classic-script-faithful harness ----------------------------------------

// The happy-dom window — the real document implementation.
const win = new HappyDomWindow();

// The utils_test.js pattern: `window` === the global object, so `window.JD`
// assignments and bare `JD` references resolve to the same object exactly
// as in the browser.
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// Pre-create BOTH slots (see the header for why each is load-critical).
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = `
<div id="messages"></div>
<!-- The composer slot — VERBATIM from index.html:126-132. -->
<div id="composer">
    <div id="composer-attachments" class="composer-attachments"></div>
    <div class="composer-row">
        <input type="text" id="message-input" placeholder="Ask a question or paste a job description...">
        <button type="button" id="send-btn">Send</button>
    </div>
</div>`;

// Load the REAL files as classic scripts, in index.html relative order,
// limited to the render path under test: state.js (load-time self-contained
// — pure data + window.JD) → render_core.js (captures messagesDiv) →
// conversation_continue.js (the pending-accessors) → render_cards.js
// (appendRunCard) → multi_input_bar.js (the multi input bar, plan 0115).
// render_turn.js / render_ladder.js are NOT needed for a direct appendRunCard
// test. The five texts are concatenated and eval'd ONCE
// (see the header for why): one shared lexical environment for the
// cross-file `const`s, and the `function`/`var` declarations land on the
// global object. The `;` separators are inert empty statements — each file
// already parses standalone, the `;` only terminates a final unterminated
// expression if one exists.
/** @type {string[]} */
const loadedTexts = [];
for (const file of [
	"state.js",
	"render_core.js",
	"conversation_continue.js",
	"render_cards.js",
	"multi_input_bar.js",
]) {
	loadedTexts.push(
		await Deno.readTextFile(new URL(`../${file}`, import.meta.url)),
	);
}
// biome-ignore lint/security/noGlobalEval: deliberate — classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// The capture-spy for attachMessageChrome (see the header): records the
// chrome options the render path computed, returns without throwing.
/** @type {Array<{messageEl: HTMLElement, role: JDRole, messageId: string, options: {hideEdit?: boolean, hideFork?: boolean, hideDelete?: boolean, hideContinue?: boolean, showSiblings?: boolean, showBranch?: boolean}}>} */
const chromeCalls = [];
/**
 * @param {HTMLElement} messageEl
 * @param {JDRole} role
 * @param {string} messageId
 * @param {{hideEdit?: boolean, hideFork?: boolean, hideDelete?: boolean, hideContinue?: boolean, showSiblings?: boolean, showBranch?: boolean}} [options]
 */
attachMessageChrome = (messageEl, role, messageId, options = {}) => {
	chromeCalls.push({ messageEl, role, messageId, options });
};

// --- The RED fixture: a C node paused on TWO parallel ask_calibration calls -------

const Q1 = "How much experience do you have with Rust?";
const Q2 = "What kind of role are you targeting?";

/** @type {Message} */
const cNode = {
	id: "c1",
	role: "tool_use",
	content: [
		{
			type: "tool_use",
			id: "tu_1",
			name: "ask_calibration",
			input: {
				preamble: "Let me calibrate one thing.",
				question: Q1,
				choices: ["A1", "B1"],
				tab_name: "Rust experience",
			},
		},
		{
			type: "tool_use",
			id: "tu_2",
			name: "ask_calibration",
			input: { question: Q2, choices: ["A2", "B2"] },
		},
	],
	content_type: "tool_use",
	run_id: "r_x",
	stop_reason: null,
	variant: 0,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};

// Drive the minimal render path (the investigation's seam): one run card for
// the C leaf. The card's data-msg-id is c1; the render path (the C/R terminal
// branch) computes the pending set and the chrome options, and — DESIRED
// (Inc 2) — signals the composer swap and mounts the multi input bar.
appendRunCard([cNode], true);

// --- The FIVE RED assertions (all encode the DESIRED behavior; Inc 2 makes them GREEN) ---

Deno.test("multi input bar: one form per pending ask_calibration in the composer (RED)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	const forms = composer.querySelectorAll(".ask-calibration-form");
	if (forms.length !== 2) {
		throw new Error(
			`the multi input bar mounts one form per pending call into the composer slot — expected 2 .ask-calibration-form in #composer, got ${forms.length}`,
		);
	}
});

Deno.test("multi input bar: one tab per pending ask_calibration (RED)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	// The tab bar shows one tab per pending call (tab labels = truncated
	// question text, plan 0115 OQ1). `.multi-input-tab` is the bar's tab
	// element class — Inc 2's component must reuse it.
	const tabs = composer.querySelectorAll(".multi-input-tab");
	if (tabs.length !== 2) {
		throw new Error(
			`the tab bar shows one tab per pending call — expected 2 tabs in #composer, got ${tabs.length}`,
		);
	}
});

Deno.test("multi input bar: the input bar is replaced (#message-input hidden) (RED)", () => {
	const input = /** @type {HTMLInputElement | null} */ (
		document.querySelector("#message-input")
	);
	const hidden =
		!input?.isConnected || input.hidden || input.style.display === "none";
	if (!hidden) {
		throw new Error(
			"#message-input is still visible — while the multi input bar is showing, the form REPLACES the input bar",
		);
	}
});

Deno.test("multi input bar: the run card suppresses Continue (hideContinue) (RED)", () => {
	if (chromeCalls.length === 0) {
		throw new Error(
			"harness: attachMessageChrome was never called for the C terminal",
		);
	}
	const hideContinue = chromeCalls[0].options.hideContinue;
	if (hideContinue !== true) {
		throw new Error(
			`the card must suppress the generic Continue while the multi input bar is showing — expected hideContinue === true, got ${String(hideContinue)}`,
		);
	}
});

Deno.test("multi input bar: both questions are present in the bar (RED)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	const barText = composer.textContent ?? "";
	if (!barText.includes(Q1)) {
		throw new Error(`question 1 is present in the bar — missing: ${Q1}`);
	}
	if (!barText.includes(Q2)) {
		throw new Error(`question 2 is present in the bar — missing: ${Q2}`);
	}
});

// --- Inc 4 (plan 0116 D6/D7): the preamble lead-in + the tab_name label -----

const PREAMBLE_1 = "Let me calibrate one thing.";
const TAB_NAME_1 = "Rust experience";

Deno.test("ask_calibration form: a preamble renders as the form's first child (D6)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	// The forms mount in C order: forms[0] = tu_1 (has a preamble).
	const forms = composer.querySelectorAll(".ask-calibration-form");
	if (forms.length < 1) throw new Error("harness: no .ask-calibration-form");
	const form = forms[0];
	const preamble = /** @type {HTMLElement | null} */ (
		form.querySelector(".ask-calibration-preamble")
	);
	if (!preamble)
		throw new Error(
			"a .ask-calibration-preamble is missing from the form that has a preamble",
		);
	if (preamble.innerText !== PREAMBLE_1)
		throw new Error(
			`the preamble text is wrong — expected ${JSON.stringify(PREAMBLE_1)}, got ${JSON.stringify(preamble.innerText)}`,
		);
	// It must be the form's FIRST child, BEFORE the question.
	const question = /** @type {HTMLElement | null} */ (
		form.querySelector(".ask-calibration-question")
	);
	if (!question)
		throw new Error("harness: the .ask-calibration-question is missing");
	const firstChild = /** @type {Element | null} */ (form.firstElementChild);
	if (firstChild !== preamble)
		throw new Error(
			"the preamble must be the form's first child (before the question)",
		);
});

Deno.test("ask_calibration form: no preamble → no empty space (D6)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	// forms[1] = tu_2 (no preamble/tab_name in its input).
	const forms = composer.querySelectorAll(".ask-calibration-form");
	if (forms.length < 2)
		throw new Error(
			`harness: expected 2 .ask-calibration-form, got ${forms.length}`,
		);
	const count = forms[1].querySelectorAll(".ask-calibration-preamble").length;
	if (count !== 0)
		throw new Error(
			`a form with NO preamble must render zero .ask-calibration-preamble — got ${count}`,
		);
});

Deno.test("ask_calibration tabs: tab_name wins, question is the fallback (D7)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	const tabs = composer.querySelectorAll(".multi-input-tab");
	if (tabs.length !== 2)
		throw new Error(`harness: expected 2 tabs, got ${tabs.length}`);
	/** @param {Element} t */
	const label = (t) =>
		/** @type {HTMLElement | null} */ (
			t.querySelector(".multi-input-tab-label")
		)?.textContent ?? "";
	// Tab 1: tab_name present → label is exactly the tab_name.
	if (label(tabs[0]) !== TAB_NAME_1)
		throw new Error(
			`tab 1 label must be the tab_name ${JSON.stringify(TAB_NAME_1)} — got ${JSON.stringify(label(tabs[0]))}`,
		);
	// Tab 2: no tab_name → falls back to the (truncated) question. Q2 (36
	// chars) exceeds TAB_LABEL_MAX (30), so the label is truncated: 29 leading
	// chars + a single ellipsis. Verify it is a truncation of Q2, not of any
	// other source.
	const l2 = label(tabs[1]);
	if (
		l2.length !== 30 ||
		!l2.endsWith("…") ||
		l2.slice(0, 29) !== Q2.slice(0, 29)
	)
		throw new Error(
			`tab 2 label must be the truncated question — got ${JSON.stringify(l2)}`,
		);
});

Deno.test("ask_calibration CSS: the preamble is not bold (font-weight 400), the question is 600 (D6)", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	if (!/\.ask-calibration-preamble\s*\{[^}]*font-weight:\s*400/.test(css))
		throw new Error(
			"messages.css: .ask-calibration-preamble must declare font-weight: 400 (not bold)",
		);
	if (!/\.ask-calibration-question\s*\{[^}]*font-weight:\s*600/.test(css))
		throw new Error(
			"messages.css: .ask-calibration-question must keep font-weight: 600",
		);
});
