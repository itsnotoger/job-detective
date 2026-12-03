/// <reference path="./global.d.ts" />

/**
 * The multi input bar: the ONE answer UI for a run paused on ask_calibration
 * call(s). Signaling: showMultiInputBar(terminalId, askInfos) when the
 * visible leaf is so paused, hideMultiInputBar() when it is not (any
 * re-render or conversation switch). Selection is a visual state: the
 * free-form value is never wiped when a choice is picked. Loaded after
 * render_cards.js + conversation_continue.js, before app.js.
 */

const TAB_LABEL_MAX = 30;

/** @type {string | null} */
let activeTerminalId = null;

/** @type {Array<{id: string, question: string, choices: string[], preamble: string, tab_name: string}>} */
let activeAskInfos = [];

/** @type {Array<{kind: "choice" | "free" | "skip", value: string} | null>} */
let tabStates = [];

/** @type {HTMLElement | null} */
let barEl = null;

/** @type {Array<HTMLButtonElement>} */
let tabEls = [];

/** @type {Array<HTMLDivElement>} */
let panelEls = [];

/** @type {Array<HTMLElement | null>} */
let statusEls = [];

/** @param {string} text */
function truncateTabLabel(text) {
	return text.length > TAB_LABEL_MAX
		? `${text.slice(0, TAB_LABEL_MAX - 1)}…`
		: text;
}

/** @returns {boolean} */
function isMultiInputBarReady() {
	if (activeTerminalId === null) return false;
	return tabStates.every((s) => s !== null);
}

/** @param {number} i */
function refreshTab(i) {
	const dot = statusEls[i];
	if (dot) dot.classList.toggle("answered", tabStates[i] !== null);
	updateSendBtn();
}

function updateSendBtn() {
	if (activeTerminalId === null) return;
	const sendBtn = /** @type {HTMLButtonElement | null} */ (
		document.getElementById("send-btn")
	);
	if (sendBtn) sendBtn.disabled = !isMultiInputBarReady();
}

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
 * Show the bar for a run paused on ask_calibration call(s). Rebuilds from
 * scratch — a re-render resets the local capture (mirrors the reload
 * behavior).
 * @param {string} terminalId the paused run's terminal node id (a C/R leaf)
 * @param {Array<{id: string, question: string, choices: string[], preamble: string, tab_name: string}>} askInfos the pending ask_calibration blocks (C order)
 */
function showMultiInputBar(terminalId, askInfos) {
	const composer = /** @type {HTMLElement | null} */ (
		document.getElementById("composer")
	);
	if (!composer) {
		throw new Error(
			"multi input bar: the #composer slot is missing — cannot mount the bar for terminal " +
				terminalId,
		);
	}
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

	const input = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("message-input")
	);
	if (input) input.hidden = true;

	barEl = document.createElement("div");
	barEl.className = "multi-input-bar";
	if (askInfos.length === 1) barEl.classList.add("n1");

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
		statusEls.push(null);
	}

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
		row.insertBefore(barEl, input.nextSibling);
	} else {
		row.appendChild(barEl);
	}

	if (askInfos.length > 1) activateTab(0);
	updateSendBtn();
}

function hideMultiInputBar() {
	if (barEl) {
		barEl.remove();
		barEl = null;
	}
	const input = /** @type {HTMLTextAreaElement | null} */ (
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

/** @returns {boolean} */
function isMultiInputBarActive() {
	return activeTerminalId !== null;
}

/** @returns {Promise<boolean>} continueRun's result. */
async function submitMultiInputBar() {
	if (activeTerminalId === null) return false;
	if (!isMultiInputBarReady()) return false;
	/** @type {Array<JDContinuationAnswer>} */
	const answers = [];
	for (let i = 0; i < activeAskInfos.length; i++) {
		const s = tabStates[i];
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
