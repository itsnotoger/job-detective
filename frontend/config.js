/// <reference path="./global.d.ts" />

const BACKEND_PORT = (() => {
	if (
		typeof window.__JD_CONFIG__ !== "undefined" &&
		window.__JD_CONFIG__.port > 0
	) {
		return window.__JD_CONFIG__.port;
	}
	throw new Error(
		"job-detective: missing .jd-config.js — run the provisioner or setup script",
	);
})();

const BACKEND_URL = `http://localhost:${BACKEND_PORT}`;

/**
 * The LLM HTTP request timeout, in seconds — the one value kept in sync across
 * the backend (reqwest client), the provisioner (written to both .env and
 * .jd-config.js), and the frontend (the jdFetch helper's wall-clock / idle
 * limit). Loud-fail, mirroring the port check: a missing value means the
 * provisioner hasn't written .jd-config.js.
 */
const REQUEST_TIMEOUT_SECS = (() => {
	if (
		typeof window.__JD_CONFIG__ !== "undefined" &&
		typeof window.__JD_CONFIG__.requestTimeout === "number" &&
		window.__JD_CONFIG__.requestTimeout > 0
	) {
		return window.__JD_CONFIG__.requestTimeout;
	}
	throw new Error(
		"job-detective: missing requestTimeout in .jd-config.js — run the provisioner or setup script",
	);
})();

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
