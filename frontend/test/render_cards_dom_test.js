/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * render_cards_dom_test.js — DOM tests for the run-card render path
 * (appendRunCard → the multi input bar) under a happy-dom harness.
 *
 * The harness emulates the browser's ONE classic-script global scope:
 * the render-path file texts are eval'd in a SINGLE indirect eval, in
 * index.html order — one shared lexical environment for the cross-file
 * `const`s, and the `function`/`var` declarations land on the writable
 * global object (the spy below reassigns `attachMessageChrome`).
 *
 * Run: `deno test --config test/deno.json test/render_cards_dom_test.js`
 * from `frontend/` (that config resolves the `happy-dom` import under
 * its own `test/deno.lock`); also part of `deno task --cwd frontend
 * validate`.
 */

const win = new HappyDomWindow();

globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = `
<div id="messages"></div>
<div id="composer">
    <div id="composer-attachments" class="composer-attachments"></div>
    <div class="composer-row">
        <input type="text" id="message-input" placeholder="Ask a question or paste a job description...">
        <button type="button" id="send-btn">Send</button>
    </div>
</div>`;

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
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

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

appendRunCard([cNode], true);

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

const PREAMBLE_1 = "Let me calibrate one thing.";
const TAB_NAME_1 = "Rust experience";

Deno.test("ask_calibration form: a preamble renders as the form's first child (D6)", () => {
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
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
	if (label(tabs[0]) !== TAB_NAME_1)
		throw new Error(
			`tab 1 label must be the tab_name ${JSON.stringify(TAB_NAME_1)} — got ${JSON.stringify(label(tabs[0]))}`,
		);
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
