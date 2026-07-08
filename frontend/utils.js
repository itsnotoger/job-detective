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
