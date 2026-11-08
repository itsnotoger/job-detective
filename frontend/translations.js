/// <reference path="./global.d.ts" />

window.VIOLATION_COPY = {
	invariant: {
		label: "Internal state error",
		description:
			"The backend detected an impossible navigation state — a backend bug.",
		solutions: [
			{
				text: "(No user action) This indicates a backend bug; report it.",
				available: false,
			},
		],
	},
	misplaced_notice: {
		label: "Notice out of place",
		description:
			"A staleness notice must be preceded by a user message — this one is preceded by an assistant message, so it is out of place. The conversation still renders, but whether it can be used or continued depends on the provider.",
		solutions: [
			{
				text: "Potentially this might work, depending on the provider.",
				available: true,
			},
			{ text: "Delete the misplaced notice.", available: false },
		],
	},
	notice_leaf: {
		label: "Can't continue from here",
		description:
			"This conversation ends on a run-boundary notice whose run has been deleted, so there is no place to send from. The conversation cannot continue from here.",
		solutions: [{ text: "Delete the notice", available: false }],
	},
};

/**
 * @param {string} nodeId
 * @returns {string}
 */
function violationSnippet(nodeId) {
	const msg = JD.state.messageById[nodeId];
	if (msg) {
		const text = plainTextBlocks(msg.content);
		if (text) {
			return text.length > 40 ? `${text.slice(0, 40)}…` : text;
		}
	}
	return nodeId;
}

window.violationSnippet = violationSnippet;
