/**
 * Escape HTML special characters to prevent XSS when inserting user content.
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

// @ts-expect-error [TS2339] escapeHtml is a custom window extension
window.escapeHtml = escapeHtml;

/**
 * Extract a human-readable error message from a fetch Response.
 * Attempts JSON parse first, falls back to trimmed plain text.
 * @param {Response} response
 * @returns {Promise<string>}
 */
async function extractErrorMessage(response) {
	let errMsg = `HTTP ${response.status}`;
	try {
		const errData = await response.json();
		errMsg = errData.details || errData.error || errMsg;
	} catch {
		errMsg = await response.text().then(
			/** @type {(t: string) => string} */
			((t) => t.trim() || errMsg),
		);
	}
	return errMsg;
}

window.extractErrorMessage = extractErrorMessage;
