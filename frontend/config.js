/// <reference path="./global.d.ts" />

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
		backendUrl: complete ? `http://localhost:${cfg.port}` : "",
		requestTimeoutSecs: complete ? cfg.requestTimeout : 0,
	};
})();

window.__JD_SETUP_MISSING__ = SETUP.incomplete;

const BACKEND_URL = SETUP.backendUrl;
const REQUEST_TIMEOUT_SECS = SETUP.requestTimeoutSecs;

/**
 * @param {string} path - e.g. '/conversations'
 * @returns {string}
 */
function api(path) {
	return `${BACKEND_URL}${path}`;
}

window.BACKEND_URL = BACKEND_URL;
window.REQUEST_TIMEOUT_SECS = REQUEST_TIMEOUT_SECS;
window.api = api;
