/// <reference path="./global.d.ts" />

// Plan 0159 State A: a missing (or incomplete) .jd-config.js used to throw at
// script-eval time, which broke the whole classic-script chain and left a blank
// page. Instead the incompleteness is flagged here, and app.js mounts the
// static connection gate (gate.js) and returns from init before any network
// call. The port - and therefore the backend URL - cannot exist until the
// setup script writes the config, so State A makes zero fetches; recovery is
// the gate's Reload button.
const SETUP = (() => {
	const cfg = window.__JD_CONFIG__;
	const complete =
		typeof cfg !== "undefined" &&
		cfg !== null &&
		typeof cfg.port === "number" &&
		cfg.port > 0 &&
		typeof cfg.requestTimeout === "number" &&
		cfg.requestTimeout > 0;
	return {
		incomplete: !complete,
		// Empty in State A: api() then yields the bare path. Nothing fetches in
		// State A (init returns before the first network call), so this is
		// inert; the flag itself is what the gate keys off.
		backendUrl: complete ? `http://localhost:${cfg.port}` : "",
		// The LLM HTTP request timeout, in seconds - the one value kept in sync
		// across the backend (reqwest client), the provisioner (written to both
		// .env and .jd-config.js), and the frontend (the jdFetch helper's
		// wall-clock / idle limit). 0 in State A so any fetch that ever leaked
		// through would fail fast instead of hanging silently.
		requestTimeoutSecs: complete ? cfg.requestTimeout : 0,
	};
})();

window.__JD_SETUP_MISSING__ = SETUP.incomplete;

const BACKEND_URL = SETUP.backendUrl;
const REQUEST_TIMEOUT_SECS = SETUP.requestTimeoutSecs;

/**
 * @param {string} path — e.g. '/conversations'
 * @returns {string}
 */
function api(path) {
	return `${BACKEND_URL}${path}`;
}

window.BACKEND_URL = BACKEND_URL;
window.REQUEST_TIMEOUT_SECS = REQUEST_TIMEOUT_SECS;
window.api = api;
