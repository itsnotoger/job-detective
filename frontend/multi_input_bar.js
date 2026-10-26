/// <reference path="./global.d.ts" />

/**
 * The multi input bar (plan 0115 Inc 3): the ONE answer component for a run
 * paused on ask_calibration call(s). While the visible run is paused on ≥1
 * pending `ask_calibration`, the bar takes the input's seat in the
 * `.composer-row` — a flex:1 child between the (hidden) `#message-input` and
 * the one `#send-btn` (the classic [input][Send] swap: the Send keeps its
 * right-end seat on the SAME row, bottom-aligned — it IS the ONE global
 * submit) — and hosts ONE `.ask-calibration-form` panel per pending call
 * (reusing the `.ask-calibration-*` chrome, messages.css; the panels are
 * built by buildAskCalibrationFormDom, render_cards.js).
 *
 * Layout: a connected tab strip (one `.multi-input-tab` per call, C order,
 * label = the truncated question text, a CSS `.tab-status` dot marking
 * answered/pending) — HIDDEN at N=1 (the single call shows its panel
 * directly, the bar carrying an `n1` class) — above the panels (only the
 * active tab's panel is shown; tabs are navigable, including back). The strip
 * is always ONE row — on overflow it scrolls horizontally (the active tab
 * scrolls into view on click).
 *
 * Local per-tab capture (NO per-control submit — the ONE global submit is the
 * composer's `#send-btn`). Selection is an unambiguous VISUAL state, and the
 * free-form value is NEVER wiped when a choice is picked (a choice is a visual
 * state, not a text clear):
 *   - a choice click → that choice is highlighted (`.selected`, blue fill),
 *     the free-form is muted (`.free-muted`), the Skip deselects;
 *   - a free-form focus/input → the free-form is selected (`.free-selected`,
 *     a persistent blue ring; `.free-muted` off) and the choices + Skip
 *     deselect; the tab is answered iff the trimmed text is non-empty (focus
 *     with no text = selected, not answered);
 *   - Skip → the Skip is highlighted (`.selected`, amber fill), the free-form
 *     is muted, the choices deselect; the answer is the literal `[skipped]`.
 * QoL: committing an answer (a choice click, Skip, or Enter in the free-form)
 * AUTO-ADVANCES to the next unanswered tab (cyclically), scrolled into view;
 * when every tab is answered the view stays put and Send is enabled.
 *
 * The ONE global submit is the composer's `#send-btn` (wired in app.js's
 * handleSendOrStop → `submitMultiInputBar`): enabled only when EVERY tab is
 * answered (`isMultiInputBarReady`), firing ONE batched `continueRun` with
 * `answers: [{tool_use_id, content}, …]` in C order (the plan 0115 wire).
 *
 * Signaling: `showMultiInputBar(terminalId, askInfos)` is issued by
 * appendRunCard's C/R terminal branch (render_cards.js) when the visible
 * leaf is paused on ask_calibration call(s); `hideMultiInputBar()` clears it
 * (the swap-out — on a re-render whose visible leaf is not so paused, and on
 * a conversation switch). No load-time side effects: the bar is inert until
 * shown. Loaded after render_cards.js (buildAskCalibrationFormDom) and
 * conversation_continue.js (continueRun), before app.js.
 */

/** Tab label truncation (the tab bar shows truncated question text, plan 0115 OQ1). */
const TAB_LABEL_MAX = 30;

/**
 * The active bar's terminal node id — null when the bar is not active.
 * @type {string | null}
 */
let activeTerminalId = null;

/**
 * The active bar's pending ask_calibration infos (C order — as passed in).
 * @type {Array<{id: string, question: string, choices: string[], preamble: string, tab_name: string}>}
 */
let activeAskInfos = [];

/**
 * The active bar's local per-tab answer capture: one entry per tab (C order)
 * — the captured answer (a choice label / the trimmed free-form text / the
 * literal `[skipped]`) or null when the tab is not yet answered.
 * @type {Array<{kind: "choice" | "free" | "skip", value: string} | null>}
 */
let tabStates = [];

/** @type {HTMLElement | null} */
let barEl = null;

/** @type {Array<HTMLButtonElement>} */
let tabEls = [];

/** @type {Array<HTMLDivElement>} */
let panelEls = [];

/** @type {Array<HTMLElement | null>} the per-tab `.tab-status` dot spans. */
let statusEls = [];

/** Truncate the tab label (the `tab_name`, then the question text, then `info.id` when both are empty). */
/** @param {string} text */
function truncateTabLabel(text) {
	return text.length > TAB_LABEL_MAX
		? `${text.slice(0, TAB_LABEL_MAX - 1)}…`
		: text;
}

/**
 * Whether EVERY active tab is answered (the ONE global submit's enable
 * predicate).
 * @returns {boolean}
 */
function isMultiInputBarReady() {
	if (activeTerminalId === null) return false;
	return tabStates.every((s) => s !== null);
}

/** Refresh one tab's answered/pending dot + the global submit's disabled state. */
/** @param {number} i */
function refreshTab(i) {
	const dot = statusEls[i];
	if (dot) dot.classList.toggle("answered", tabStates[i] !== null);
	updateSendBtn();
}

/** The bar owns `#send-btn`'s disabled state while active (label is app.js's). */
function updateSendBtn() {
	if (activeTerminalId === null) return;
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (sendBtn) sendBtn.disabled = !isMultiInputBarReady();
}

/** Show only the active tab's panel (tabs navigable, including back). The
 *  active tab scrolls into view horizontally (the strip is one row that
 *  scrolls; the panel and Send stay put). */
/** @param {number} i */
function activateTab(i) {
	panelEls.forEach((panel, j) => {
		if (panel) panel.hidden = j !== i;
	});
	tabEls.forEach((tab, j) => {
		if (tab) tab.classList.toggle("active", j === i);
	});
	if (tabEls[i]) {
		tabEls[i].scrollIntoView({ block: "nearest", inline: "nearest" });
	}
}

/**
 * Wire ONE panel's local per-tab capture (plan 0115): an unambiguous VISUAL
 * selection state — a choice click highlights the choice (`.selected`, blue
 * fill) and mutes the free-form; a free-form focus/input selects the
 * free-form (`.free-selected`, a persistent blue ring) and deselects the
 * choices + Skip (answered iff the trimmed text is non-empty); Skip highlights
 * the Skip (`.selected`, amber fill) and mutes the free-form. The free-form
 * value is NEVER wiped (a choice is a visual state, not a text clear).
 * Committing an answer (a choice click, Skip, or Enter in the free-form)
 * AUTO-ADVANCES to the next unanswered tab, scrolled into view.
 * @param {number} i the tab index (C order)
 * @param {HTMLElement} form the panel's `.ask-calibration-form`
 */
function wirePanelCapture(i, form) {
	/** @type {Array<HTMLButtonElement>} */
	const choiceBtns = Array.from(
		/** @type {NodeListOf<HTMLButtonElement>} */ (
			form.querySelectorAll(".ask-calibration-choice")
		),
	);
	/** @type {HTMLTextAreaElement | null} */
	const answerInput = /** @type {HTMLTextAreaElement | null} */ (
		/** @type {unknown} */ (form.querySelector("textarea"))
	);
	/** @type {HTMLButtonElement | null} */
	const skipBtn = /** @type {HTMLButtonElement | null} */ (
		/** @type {unknown} */ (form.querySelector(".ask-calibration-skip"))
	);

	/**
	 * Set this tab's answer mode + paint its selection state (mutually
	 * exclusive) + refresh the dot/Send. `choiceBtn` is the clicked choice (or
	 * null for free/skip); the free-form value is NEVER cleared here.
	 * @param {"choice" | "free" | "skip"} mode
	 * @param {HTMLButtonElement | null} [choiceBtn] the clicked choice (choice mode only; null for free/skip)
	 */
	function setMode(mode, choiceBtn) {
		tabStates[i] =
			mode === "choice" && choiceBtn
				? { kind: "choice", value: choiceBtn.innerText }
				: mode === "skip"
					? { kind: "skip", value: "[skipped]" }
					: mode === "free" && answerInput && answerInput.value.trim()
						? { kind: "free", value: answerInput.value.trim() }
						: null;
		for (const b of choiceBtns) b.classList.toggle("selected", b === choiceBtn);
		if (answerInput) {
			answerInput.classList.toggle("free-selected", mode === "free");
			answerInput.classList.toggle("free-muted", mode !== "free");
		}
		if (skipBtn) skipBtn.classList.toggle("selected", mode === "skip");
		refreshTab(i);
	}

	/**
	 * Auto-advance to the next unanswered tab (cyclically, wrapping from this
	 * tab), scrolled into view. A no-op when N<2 (no tab strip) or every tab
	 * is already answered (the view stays put, Send is enabled).
	 */
	function advance() {
		const n = tabStates.length;
		if (n < 2) return;
		for (let k = 1; k <= n; k++) {
			const j = (i + k) % n;
			if (tabStates[j] === null) {
				activateTab(j);
				return;
			}
		}
	}

	for (const btn of choiceBtns) {
		btn.onclick = () => {
			setMode("choice", btn);
			advance();
		};
	}
	if (answerInput) {
		answerInput.onfocus = () => setMode("free");
		answerInput.oninput = () => setMode("free");
		answerInput.onkeydown = (e) => {
			if (e.key === "Enter" && !e.shiftKey) {
				e.preventDefault();
				if (answerInput.value.trim().length > 0) advance();
			}
		};
	}
	if (skipBtn) {
		skipBtn.onclick = () => {
			setMode("skip");
			advance();
		};
	}
}

/**
 * Show the multi input bar for a run paused on ask_calibration call(s)
 * (issued by appendRunCard's C/R terminal branch, render_cards.js). Rebuilds
 * the bar from scratch (a re-render resets the local capture — mirrors the
 * reload behavior), mounts it INTO the `.composer-row` taking the input's
 * seat (a flex:1 child between the (hidden) `#message-input` and the one
 * `#send-btn`), and hides the input bar (the bar REPLACES it; `#send-btn`
 * stays — the ONE global submit).
 * @param {string} terminalId the paused run's terminal node id (a C/R leaf)
 * @param {Array<{id: string, question: string, choices: string[], preamble: string, tab_name: string}>} askInfos the pending ask_calibration blocks (C order)
 */
function showMultiInputBar(terminalId, askInfos) {
	const composer = /** @type {HTMLElement | null} */ (
		document.getElementById("composer")
	);
	if (!composer) {
		// Contract violation: the bar's home slot is missing — the render
		// path (appendRunCard) issued a show without a composer. Surface,
		// no silent skip (the paused run would be unanswerable).
		throw new Error(
			"multi input bar: the #composer slot is missing — cannot mount the bar for terminal " +
				terminalId,
		);
	}
	// Rebuild from scratch (remove a prior bar first).
	const existing = /** @type {HTMLElement | null} */ (
		/** @type {unknown} */ (composer.querySelector(".multi-input-bar"))
	);
	if (existing) existing.remove();

	activeTerminalId = terminalId;
	activeAskInfos = askInfos;
	tabStates = askInfos.map(() => null);
	tabEls = [];
	panelEls = [];
	statusEls = [];

	// Hide the input bar — the bar REPLACES it (the send row stays:
	// `#send-btn` IS the ONE global submit).
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById("message-input")
	);
	if (input) input.hidden = true;

	barEl = document.createElement("div");
	barEl.className = "multi-input-bar";
	if (askInfos.length === 1) barEl.classList.add("n1");

	// The tab strip (HIDDEN at N=1 — the single call shows its panel
	// directly). Each tab: a CSS `.tab-status` dot (pending = a hollow gray
	// ring, answered = a filled teal dot via refreshTab) + the truncated
	// question label.
	if (askInfos.length > 1) {
		const tabs = document.createElement("div");
		tabs.className = "multi-input-tabs";
		askInfos.forEach((info, i) => {
			const tab = /** @type {HTMLButtonElement} */ (
				document.createElement("button")
			);
			tab.type = "button";
			tab.className = "multi-input-tab";
			const status = document.createElement("span");
			status.className = "tab-status";
			const label = document.createElement("span");
			label.className = "multi-input-tab-label";
			label.textContent = truncateTabLabel(
				info.tab_name || info.question || info.id,
			);
			tab.appendChild(status);
			tab.appendChild(label);
			tab.onclick = () => activateTab(i);
			tabs.appendChild(tab);
			tabEls.push(tab);
			statusEls.push(status);
		});
		barEl.appendChild(tabs);
	} else {
		// N=1: no tab strip, but the dot tracking stays uniform (a dummy slot
		// keeps refreshTab's index math identical).
		statusEls.push(null);
	}

	// One panel per pending call (C order) reusing the ask_calibration form's
	// DOM (buildAskCalibrationFormDom — render_cards.js); only the active
	// tab's panel is shown.
	askInfos.forEach((info, i) => {
		const panel = document.createElement("div");
		panel.className = "multi-input-panel";
		panel.hidden = i !== 0;
		const form = buildAskCalibrationFormDom(info);
		panel.appendChild(form);
		wirePanelCapture(i, form);
		barEl?.appendChild(panel);
		panelEls.push(panel);
	});

	// Mount INTO the .composer-row — the bar takes the input's seat: a flex:1
	// child between the (hidden) #message-input and the one #send-btn (the
	// classic [input][Send] swap: the Send keeps its right-end seat,
	// bottom-aligned). The row is the bar's home slot — missing = a contract
	// violation (the render path issued a show without a composer row), so
	// surface it, no silent fallback.
	const row = /** @type {HTMLElement | null} */ (
		/** @type {unknown} */ (composer.querySelector(".composer-row"))
	);
	if (!row) {
		throw new Error(
			"multi input bar: the .composer-row slot is missing — cannot mount the bar for terminal " +
				terminalId,
		);
	}
	if (input && input.parentNode === row) {
		// Insert right after the input (its seat) — before the Send.
		row.insertBefore(barEl, input.nextSibling);
	} else {
		// The input isn't a direct child of the row (unexpected) — the bar
		// takes the end of the row (still the input's flex seat; the Send is
		// the last row child).
		row.appendChild(barEl);
	}

	if (askInfos.length > 1) activateTab(0);
	updateSendBtn();
}

/**
 * Clear the multi input bar (the swap-out): remove it from `#composer` and
 * restore the input bar. A safe no-op when the bar is not active (the
 * restore is idempotent). Issued by appendRunCard's C/R terminal branch when
 * the visible leaf is not paused on ask_calibration, and on a conversation
 * switch (conversation.js showConversation).
 */
function hideMultiInputBar() {
	if (barEl) {
		barEl.remove();
		barEl = null;
	}
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById("message-input")
	);
	if (input) input.hidden = false;
	activeTerminalId = null;
	activeAskInfos = [];
	tabStates = [];
	tabEls = [];
	panelEls = [];
	statusEls = [];
}

/** @returns {boolean} whether the bar is currently showing. */
function isMultiInputBarActive() {
	return activeTerminalId !== null;
}

/**
 * The ONE global (batched) submit: fire ONE `continueRun` for the paused
 * terminal with `answers: [{tool_use_id, content}, …]` in C order (the
 * plan 0115 wire). Refuses to fire while any tab is unanswered (the send
 * button is disabled in that state — a partial batch is never sent).
 * @returns {Promise<boolean>} continueRun's result.
 */
async function submitMultiInputBar() {
	if (activeTerminalId === null) return false;
	if (!isMultiInputBarReady()) return false; // not all tabs answered — never a partial batch
	/** @type {Array<JDContinuationAnswer>} */
	const answers = [];
	for (let i = 0; i < activeAskInfos.length; i++) {
		const s = tabStates[i];
		// Unreachable when isMultiInputBarReady() is true — surfaced, not
		// defaulted (a missing capture would mean a partial batch).
		if (s === null) {
			throw new Error(
				"multi input bar: tab " +
					i +
					" has no captured answer — refusing to send a partial batch",
			);
		}
		answers.push({ tool_use_id: activeAskInfos[i].id, content: s.value });
	}
	return continueRun(activeTerminalId, answers);
}

window.showMultiInputBar = showMultiInputBar;
window.hideMultiInputBar = hideMultiInputBar;
window.isMultiInputBarActive = isMultiInputBarActive;
window.isMultiInputBarReady = isMultiInputBarReady;
window.submitMultiInputBar = submitMultiInputBar;
