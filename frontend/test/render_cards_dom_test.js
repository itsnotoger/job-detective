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
document.body.innerHTML = `
<div id="messages"></div>
<div id="composer">
    <div id="composer-attachments" class="composer-attachments"></div>
    <div class="composer-row">
        <textarea id="message-input" rows="1" placeholder="Ask a question or paste a job description..."></textarea>
        <button type="button" id="send-btn">Send</button>
    </div>
</div>`;

/** @type {string[]} */
const loadedTexts = [];
for (const file of [
	"state.js",
	"render_core.js",
	"render_turn.js",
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

window.JD.state.toolBags.push(
	{
		name: "Calibration",
		description: "calibration tools",
		tools: [
			{
				name: "ask_calibration",
				description: "ask",
				input_schema: {},
				await_user_input: true,
				records_calibration: true,
			},
		],
	},
	{
		name: "Onboarding",
		description: "onboarding tools",
		tools: [
			{
				name: "discuss_import",
				description: "discuss",
				input_schema: {},
				await_user_input: true,
				records_calibration: false,
			},
		],
	},
);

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
	const input = /** @type {HTMLTextAreaElement | null} */ (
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

Deno.test("continuation UI: discuss_import gets the same answer UI, skip enables send (0171)", () => {
	/** @type {Message} */
	const discussNode = {
		id: "c2",
		role: "tool_use",
		content: [
			{
				type: "tool_use",
				id: "tu_d1",
				name: "discuss_import",
				input: {
					question: "Which rows should I import?",
					choices: ["All rows", "Only new rows"],
				},
			},
		],
		run_id: "r_d",
		stop_reason: null,
		variant: 0,
		parent_id: "u2",
		provisional: false,
		unseen: false,
	};
	appendRunCard([discussNode], true);
	const composer = document.querySelector("#composer");
	if (!composer) throw new Error("harness: #composer slot missing");
	const forms = composer.querySelectorAll(".ask-calibration-form");
	if (forms.length !== 1) {
		throw new Error(
			`a discuss_import continuation must mount the answer UI — expected 1 .ask-calibration-form in #composer, got ${forms.length}`,
		);
	}
	const question = forms[0].querySelector(".ask-calibration-question");
	if (!question?.textContent?.includes("Which rows should I import?")) {
		throw new Error(
			`the discuss_import question must render in the form — got ${JSON.stringify(question?.textContent)}`,
		);
	}
	const skipBtn = /** @type {HTMLButtonElement | null} */ (
		forms[0].querySelector(".ask-calibration-skip")
	);
	if (!skipBtn)
		throw new Error(
			"the discuss_import form must offer the same Skip control as ask_calibration",
		);
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (sendBtn && !sendBtn.disabled) {
		throw new Error(
			"#send-btn must stay disabled until every pending continuation is answered",
		);
	}
	skipBtn.click();
	if (sendBtn?.disabled) {
		throw new Error(
			"answering via Skip must enable #send-btn (isMultiInputBarReady path)",
		);
	}
});

const MULTI_TEXT = "line1\nline2";

// happy-dom's innerText setter implements the browser contract (a newline
// becomes a <br>), but its innerText GETTER does not render <br> back to \n;
// so the newline-survival assertion is on the DOM form (innerHTML), which a
// real browser's innerText getter renders back as the verbatim text.
Deno.test("render: the user content div carries message-text and the newline survives as a line break", () => {
	appendMessage("user", [{ type: "text", text: MULTI_TEXT }], "u_mr1", true);
	const el = /** @type {HTMLElement | null} */ (
		document.querySelector(
			`#messages .message.user[data-msg-id="u_mr1"] .message-text`,
		)
	);
	if (!el)
		throw new Error(
			"the user content div must carry the message-text class (the pre-wrap rule) — no .message-text inside the user card",
		);
	if (el.innerHTML !== "line1<br>line2")
		throw new Error(
			`the user content must retain the newline as a line break — expected "line1<br>line2", got ${JSON.stringify(el.innerHTML)}`,
		);
});

Deno.test("render: the assistant content div carries message-text and innerText keeps the newline", () => {
	/** @type {Message} */
	const u = {
		id: "u_ma1",
		role: "user",
		content: [{ type: "text", text: "q" }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	/** @type {Message} */
	const a = {
		id: "a_ma1",
		role: "assistant",
		content: [{ type: "text", text: "r1\nr2" }],
		run_id: "r_u_ma1",
		stop_reason: "end_turn",
		variant: 1,
		parent_id: "u_ma1",
		provisional: false,
		unseen: false,
	};
	appendTurn([u, a], true);
	const el = /** @type {HTMLElement | null} */ (
		document.querySelector(
			`#messages .message.assistant[data-msg-id="a_ma1"] .message-text`,
		)
	);
	if (!el)
		throw new Error(
			"the assistant content div must carry the message-text class (the pre-wrap rule) — no .message-text inside the assistant card",
		);
	if (el.innerHTML !== "r1<br>r2")
		throw new Error(
			`the assistant content must retain the newline as a line break — expected "r1<br>r2", got ${JSON.stringify(el.innerHTML)}`,
		);
});

Deno.test("render: the user-run card (appendUserRun) content div carries message-text and keeps the newline", () => {
	/** @type {Message} */
	const uNode = {
		id: "u_mr2",
		role: "user",
		content: [{ type: "text", text: MULTI_TEXT }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	/** @type {Message} */
	const nNode = {
		id: "n_mr2",
		role: "synthetic",
		content: [{ type: "text", text: "[System notice] the run was continued" }],
		run_id: "r_u_mr2",
		stop_reason: null,
		variant: 1,
		parent_id: "u_mr2",
		provisional: false,
		unseen: false,
	};
	appendUserRun(uNode, nNode, true);
	const el = /** @type {HTMLElement | null} */ (
		document.querySelector(
			`#messages .message.user[data-msg-id="u_mr2"] .message-text`,
		)
	);
	if (!el)
		throw new Error(
			"the user-run content div must carry the message-text class (the pre-wrap rule) — no .message-text inside the user-run card",
		);
	if (el.innerHTML !== "line1<br>line2")
		throw new Error(
			`the user-run content must retain the newline as a line break — expected "line1<br>line2", got ${JSON.stringify(el.innerHTML)}`,
		);
});

Deno.test("CSS: .message-text declares white-space pre-wrap and word-break break-word", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	if (!/\.message-text\s*\{[^}]*white-space:\s*pre-wrap/.test(css))
		throw new Error(
			"messages.css: .message-text must declare white-space: pre-wrap (stored newlines render as line breaks)",
		);
	if (!/\.message-text\s*\{[^}]*word-break:\s*break-word/.test(css))
		throw new Error(
			"messages.css: .message-text must declare word-break: break-word (long unbroken lines wrap)",
		);
});

Deno.test("CSS: the user bubble hugs, is end-justified via justify-self, and keeps the 10% gutter (Inc 11)", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	const m = /\.user\s*\{([^}]*)\}/.exec(css);
	if (!m) throw new Error("messages.css: the .user rule is missing");
	const body = m[1];
	if (!/max-width:\s*fit-content/.test(body))
		throw new Error(
			"messages.css: .user must declare max-width: fit-content (the bubble hugs its content; long messages fill the pane and wrap)",
		);
	if (!/justify-self:\s*end/.test(body))
		throw new Error(
			"messages.css: .user must declare justify-self: end (the user-specified end justification; NOT margin-inline-start: auto)",
		);
	if (!/margin-inline-start:\s*10%/.test(body))
		throw new Error(
			"messages.css: .user must declare margin-inline-start: 10% (the restored left gutter; long messages are 90% wide, flush right)",
		);
	if (/margin-inline-start:\s*auto/.test(body))
		throw new Error(
			"messages.css: .user must not use margin-inline-start: auto (the user-specified mechanism is justify-self: end)",
		);
	if (/max-width:\s*none/.test(body))
		throw new Error(
			"messages.css: .user must not keep the max-width: none override",
		);
});

Deno.test("CSS: the user bubble keeps a chrome-fitting min-width (Inc 9)", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	const m = /\.user\s*\{([^}]*)\}/.exec(css);
	if (!m) throw new Error("messages.css: the .user rule is missing");
	if (!/min-width:\s*18rem/.test(m[1]))
		throw new Error(
			"messages.css: .user must declare min-width: 18rem (a 1-line message stays wide enough for its 4-button action row)",
		);
});

Deno.test("CSS: the assistant bubble keeps its layout (Inc 9 invariant)", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	const m = /\.assistant\s*\{([^}]*)\}/.exec(css);
	if (!m) throw new Error("messages.css: the .assistant rule is missing");
	const body = m[1];
	if (!/margin-inline-end:\s*10%/.test(body))
		throw new Error(
			"messages.css: .assistant must keep margin-inline-end: 10% (the assistant side is untouched)",
		);
	if (!/max-width:\s*none/.test(body))
		throw new Error("messages.css: .assistant must keep max-width: none");
});

Deno.test("CSS: the user-run notice is centered and its action row centers", async () => {
	const css = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	const m = /\.message\.notice\.user-run-notice\s*\{([^}]*)\}/.exec(css);
	if (!m)
		throw new Error(
			"messages.css: the .message.notice.user-run-notice rule is missing",
		);
	const body = m[1];
	if (!/max-width:\s*fit-content/.test(body))
		throw new Error(
			"messages.css: the user-run notice must declare max-width: fit-content (the notice hugs its content)",
		);
	if (!/margin-inline:\s*auto/.test(body))
		throw new Error(
			"messages.css: the user-run notice must declare margin-inline: auto (centered in the pane; it is a synthetic notice on neither edge)",
		);
	if (/justify-self:/.test(body))
		throw new Error(
			"messages.css: the user-run notice must not use justify-self (the end-justified bubble mirror is gone; it is centered, not end-justified)",
		);
	if (/margin-inline-start:/.test(body))
		throw new Error(
			"messages.css: the user-run notice must not declare margin-inline-start (no user-edge gutter; centering uses margin-inline: auto)",
		);
	if (/calc\(10%/.test(body))
		throw new Error(
			"messages.css: the user-run notice must not keep the old calc(10% + 2.5rem) indent",
		);
	const a =
		/\.message\.notice\.user-run-notice\s+\.msg-actions\s*\{([^}]*)\}/.exec(
			css,
		);
	if (!a)
		throw new Error(
			"messages.css: the .message.notice.user-run-notice .msg-actions rule is missing (the notice's hover chrome must center)",
		);
	if (!/justify-content:\s*center/.test(a[1]))
		throw new Error(
			"messages.css: the notice's .msg-actions must declare justify-content: center (the 2-button row centers under the notice text)",
		);
});

Deno.test("CSS: the accent border width is one shared token (Inc 9)", async () => {
	const base = await Deno.readTextFile(new URL("../base.css", import.meta.url));
	if (!/--jd-accent-border-width:\s*3px\s*;/.test(base))
		throw new Error(
			"base.css: :root must define --jd-accent-border-width: 3px (the unified accent border width)",
		);
	const messages = await Deno.readTextFile(
		new URL("../messages.css", import.meta.url),
	);
	const shared = await Deno.readTextFile(
		new URL("../shared.css", import.meta.url),
	);
	const chat = await Deno.readTextFile(new URL("../chat.css", import.meta.url));
	for (const [label, re] of /** @type {[string, RegExp][]} */ ([
		[
			".assistant.on-path",
			/\.assistant\.on-path\s*\{[^}]*border-inline-start:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-blue\)\s*;/,
		],
		[
			".user.on-path",
			/\.user\.on-path\s*\{[^}]*border-inline-end:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-blue-soft\)\s*;/,
		],
		[
			".user-run-notice",
			/\.message\.notice\.user-run-notice\s*\{[^}]*border-inline:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-amber-border\)\s*;/,
		],
		[
			".ellipsis-placeholder",
			/\.ellipsis-placeholder\s*\{[^}]*border-left:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-gray-400\)\s*;/,
		],
		[
			".turn-activity",
			/\.turn-activity\s*\{[^}]*border-left:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-gray-400\)\s*;/,
		],
		[
			".ask-calibration-form",
			/\.ask-calibration-form\s*\{[^}]*border-left:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-teal\)\s*;/,
		],
	])) {
		if (!re.test(messages))
			throw new Error(
				`messages.css: ${label} must ride the shared --jd-accent-border-width token`,
			);
	}
	if (
		!/border-left:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-amber\)\s*;/.test(
			shared,
		)
	)
		throw new Error(
			"shared.css: the .message.notice accent must ride the shared --jd-accent-border-width token (it was 4px)",
		);
	if (
		!/\.multi-input-bar\s*\{[^}]*border-left:\s*var\(--jd-accent-border-width\)\s+solid\s+var\(--jd-teal\)\s*;/.test(
			chat,
		)
	)
		throw new Error(
			"chat.css: .multi-input-bar must ride the shared --jd-accent-border-width token",
		);
	for (const [sheetName, sheet] of /** @type {[string, string][]} */ ([
		["messages.css", messages],
		["shared.css", shared],
	])) {
		if (/border(-[a-z]+)?:\s*4px\s+solid/.test(sheet))
			throw new Error(
				`${sheetName}: no 4px accent border may remain (unified to the 3px token)`,
			);
	}
});
