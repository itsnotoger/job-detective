/// <reference path="./global.d.ts" />

/** Mounts only on confirmed failure - no spinner or intermediate state, ever. */

/** Matches the generations poll cadence (generations.js GENERATIONS_POLL_MS). */
const GATE_POLL_MS = 2000;

/** @type {HTMLElement | null} */
let gateOverlay = null;
/** @type {HTMLElement | null} */
let gateDetailEl = null;
/** @type {ReturnType<typeof setInterval> | null} */
let gatePollTimer = null;
let gatePollInFlight = false;
/** @type {Promise<void> | null} */
let gateLiftPromise = null;
/** @type {(() => void) | null} */
let gateLiftResolve = null;

/**
 * @param {"setup-missing" | "backend-down"} state
 * @param {string} [detail]
 * @returns {Promise<void>}
 */
function mountConnectionGate(state, detail) {
	if (gateOverlay) {
		if (gateDetailEl && typeof detail === "string") {
			gateDetailEl.textContent = detail;
		}
		return state === "backend-down"
			? (gateLiftPromise ?? Promise.resolve())
			: Promise.resolve();
	}
	if (state === "setup-missing") {
		mountSetupGate();
		return Promise.resolve();
	}
	mountBackendDownGate(detail ?? "");
	gateLiftPromise = new Promise((resolve) => {
		gateLiftResolve = resolve;
	});
	gatePollTimer = setInterval(gatePollTick, GATE_POLL_MS);
	return gateLiftPromise;
}
window.mountConnectionGate = mountConnectionGate;

/**
 * @returns {{ title: HTMLElement, detail: HTMLElement, help: HTMLElement, note: HTMLElement, btn: HTMLElement }}
 */
function buildGateSkeleton() {
	const overlay = document.createElement("div");
	overlay.id = "connection-gate";
	const card = document.createElement("div");
	card.className = "gate";

	const status = document.createElement("div");
	status.className = "gate-status";
	const dot = document.createElement("span");
	dot.className = "err-dot";
	const title = document.createElement("span");
	title.className = "gate-title-down";
	status.append(dot, title);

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
	gateDetailEl = detail;
	return { title, detail, help, note, btn };
}

function mountSetupGate() {
	const { title, detail, help, note, btn } = buildGateSkeleton();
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
 * @param {string} detail
 */
function mountBackendDownGate(detail) {
	const { title, detail: detailEl, help, note, btn } = buildGateSkeleton();
	title.textContent = "Backend unreachable";
	detailEl.textContent = detail;
	help.innerHTML =
		"Start the backend from the project root:<br>" +
		"<code>cd backend</code><br>" +
		"<code>cargo run</code><br>" +
		"This page picks it up automatically — no reload needed.";
	note.textContent = "Retrying every 2s…";
	btn.textContent = "Retry now";
	btn.onclick = () => {
		gatePollTick();
	};
}

async function gatePollTick() {
	if (gatePollInFlight) return;
	gatePollInFlight = true;
	try {
		const result = await window.checkConnectivity();
		if (result.ok) {
			liftGate();
		} else if (gateDetailEl) {
			gateDetailEl.textContent = result.detail;
		}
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
	gateDetailEl = null;
	const resolve = gateLiftResolve;
	gateLiftResolve = null;
	gateLiftPromise = null;
	if (resolve) resolve();
}
