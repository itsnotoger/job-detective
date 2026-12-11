/// <reference path="./global.d.ts" />

/**
 * Plan 0159: the full-page connection gate. It renders ONLY on confirmed
 * failure - there is no spinner or intermediate state, ever.
 *
 * Two states (same overlay skeleton, different recovery):
 * - "setup-missing": .jd-config.js absent/incomplete, so the backend port
 *   is unknown and polling is impossible. Static gate pointing at the setup
 *   scripts; recovery is the Reload button. Zero network calls, zero timers.
 * - "backend-down": config exists but the one-time health ping failed. The
 *   gate shows the raw fetch error, polls GET / every 2s (the same cadence
 *   as the generations poll), and lifts itself - instant swap, no animation -
 *   when the ping succeeds, at which point init continues.
 */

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
 * Mount the gate. Idempotent: a mounted gate is never rebuilt, the detail
 * updates in place (no DOM churn).
 * @param {"setup-missing" | "backend-down"} state
 * @param {string} [detail] raw failure detail (backend-down only)
 * @returns {Promise<void>} backend-down resolves when the gate lifts;
 *   setup-missing resolves immediately (the gate stays: recovery is Reload).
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
 * Build the overlay skeleton (overlay > card > status/detail/help/footer),
 * append it, and record the refs used for in-place updates.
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

/** State A: static gate, no polling - the port is unknown until config exists. */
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
 * State B: polls GET / every 2s; lifts itself when the ping succeeds.
 * @param {string} detail raw failure detail from the failed health ping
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

/**
 * One health-ping attempt. In-flight guarded, so the 2s interval and the
 * Retry-now button cannot stack concurrent pings.
 */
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

/**
 * The gate lifts on a successful ping: instant swap (no animation), the
 * overlay is removed, and init's await resumes.
 */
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
