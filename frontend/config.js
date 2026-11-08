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
 * @param {string} path — e.g. '/conversations'
 * @returns {string}
 */
function api(path) {
	return `${BACKEND_URL}${path}`;
}

window.BACKEND_URL = BACKEND_URL;
window.api = api;
