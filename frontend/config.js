/// <reference path="./global.d.ts" />
// Backend connection config — reads port from .jd-config.js (plain script).
// This module is loaded as an ES module; the port comes from window.__JD_CONFIG__.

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
 * Build a full URL to the backend API.
 * @param {string} path — e.g. '/conversations'
 * @returns {string}
 */
function api(path) {
	return `http://localhost:${BACKEND_PORT}${path}`;
}

window.BACKEND_URL = BACKEND_URL;
window.api = api;
