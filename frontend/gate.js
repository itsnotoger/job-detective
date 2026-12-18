/// <reference path="./global.d.ts" />

/** Mounts only on confirmed failure - no spinner or intermediate state, ever. */

/** Matches the generations poll cadence (generations.js GENERATIONS_POLL_MS). */
const GATE_POLL_MS = 2000;

/** @type {HTMLElement | null} */
let gateOverlay = null;
/** @type {{ title: HTMLElement, detail: HTMLElement, help: HTMLElement, note: HTMLElement, btn: HTMLElement, indicators: HTMLElement } | null} */
let gateParts = null;
/** @type {JDGateState | null} */
let gateState = null;
/** @type {ReturnType<typeof setInterval> | null} */
let gatePollTimer = null;
let gatePollInFlight = false;
/** @type {Promise<void> | null} */
let gateLiftPromise = null;
/** @type {(() => void) | null} */
let gateLiftResolve = null;

/**
 * @param {JDGateState} state
 * @param {string} [detail]
 * @returns {Promise<void>}
 */
function mountConnectionGate(state, detail) {
	if (gateOverlay) {
		if (state === "backend-down" || state === "provider-unreachable") {
			swapGateContent(state, detail ?? "");
		}
		return state === "setup-missing"
			? Promise.resolve()
			: (gateLiftPromise ?? Promise.resolve());
	}
	if (state === "setup-missing") {
		mountSetupGate();
		return Promise.resolve();
	}
	gateState = state;
	buildGateSkeleton();
	gateLiftPromise = new Promise((resolve) => {
		gateLiftResolve = resolve;
	});
	gatePollTimer = setInterval(gatePollTick, GATE_POLL_MS);
	applyStateCopy(state, detail ?? "");
	return gateLiftPromise;
}
window.mountConnectionGate = mountConnectionGate;

function buildGateSkeleton() {
	const overlay = document.createElement("div");
	overlay.id = "connection-gate";
	const card = document.createElement("div");
	card.className = "gate";

	const status = document.createElement("div");
	status.className = "gate-status";
	const title = document.createElement("span");
	title.className = "gate-title-down";
	const indicators = document.createElement("span");
	indicators.className = "gate-indicators";
	status.append(indicators, title);

	const detail = document.createElement("div");
	detail.className = "gate-detail";

	const help = document.createElement("div");
	help.className = "gate-help";

	const footer = document.createElement("div");
	footer.className = "gate-footer";
	const note = document.createElement("span");
	note.className = "gate-poll-note";
	const btn = document.createElement("button");
	btn.className = "gate-btn";
	btn.type = "button";
	footer.append(note, btn);

	card.append(status, detail, help, footer);
	overlay.append(card);
	document.body.append(overlay);
	gateOverlay = overlay;
	gateParts = { title, detail, help, note, btn, indicators };
	return gateParts;
}

/**
 * @param {string} label
 * @param {"err" | "ok"} tone
 */
function makeIndicator(label, tone) {
	const chip = document.createElement("span");
	chip.className = `gate-indicator ${tone}`;
	chip.textContent = label;
	return chip;
}

function mountSetupGate() {
	const { title, detail, help, note, btn, indicators } = buildGateSkeleton();
	indicators.remove();
	const dot = document.createElement("span");
	dot.className = "err-dot";
	title.before(dot);
	title.textContent = "Job Detective isn't set up yet";
	detail.textContent =
		window.__JD_CONFIG__ === undefined
			? ".jd-config.js not found — this frontend has never been configured by the setup script"
			: ".jd-config.js is present but incomplete — re-run the setup script";
	help.innerHTML =
		"Run setup once, from the project root:<br>" +
		"<code>.\\setup.ps1</code> (Windows) &nbsp;/&nbsp; <code>./setup.sh</code> (macOS / Linux)<br>" +
		"Then reload this page.";
	note.textContent = "No backend to poll — the port lives in .jd-config.js.";
	btn.textContent = "Reload";
	btn.onclick = () => {
		window.location.reload();
	};
}

/**
 * @param {"backend-down" | "provider-unreachable"} state
 * @param {string} detail
 */
function applyStateCopy(state, detail) {
	if (!gateParts) return;
	gateParts.detail.textContent = detail;
	gateParts.indicators.replaceChildren(
		makeIndicator("Backend", state === "backend-down" ? "err" : "ok"),
		makeIndicator("Provider", "err"),
	);
	if (state === "backend-down") {
		gateParts.title.textContent = "Backend unreachable";
		gateParts.help.innerHTML =
			"Start the backend from the project root:<br>" +
			"<code>cd backend</code><br>" +
			"<code>cargo run</code><br>" +
			"This page picks it up automatically — no reload needed.";
	} else {
		gateParts.title.textContent = "Provider unreachable";
		gateParts.help.innerHTML =
			"Make sure the provider is running, or fix its config in <code>backend/.env.local</code>:<br>" +
			"<code>BASE_URL</code> / <code>API_KEY</code> / <code>PROVIDER_TYPE</code><br>" +
			"This page picks it up automatically — no reload needed.";
	}
	gateParts.note.textContent = "Retrying every 2s…";
	gateParts.btn.textContent = "Retry now";
	gateParts.btn.onclick = () => {
		gatePollTick();
	};
}

/**
 * @param {"backend-down" | "provider-unreachable"} state
 * @param {string} detail
 */
function swapGateContent(state, detail) {
	if (gateState === state) {
		if (gateParts) gateParts.detail.textContent = detail;
		return;
	}
	gateState = state;
	applyStateCopy(state, detail);
}

async function gatePollTick() {
	if (gatePollInFlight) return;
	gatePollInFlight = true;
	try {
		const health = await window.checkConnectivity();
		if (!health.ok) {
			swapGateContent("backend-down", health.detail);
			return;
		}
		const provider = await window.checkProviderConnectivity();
		if (!provider.ok) {
			swapGateContent("provider-unreachable", provider.detail);
			return;
		}
		liftGate();
	} finally {
		gatePollInFlight = false;
	}
}

function liftGate() {
	if (gatePollTimer !== null) {
		clearInterval(gatePollTimer);
		gatePollTimer = null;
	}
	if (gateOverlay) {
		gateOverlay.remove();
		gateOverlay = null;
	}
	gateParts = null;
	gateState = null;
	const resolve = gateLiftResolve;
	gateLiftResolve = null;
	gateLiftPromise = null;
	if (resolve) resolve();
}
