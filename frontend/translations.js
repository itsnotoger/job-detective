/// <reference path="./global.d.ts" />

/**
 * Frontend-owned English copy for the read-only validation flow (plan 0055
 * Inc 1). The backend sends SEMANTIC KEYS (`violation.type`); every display
 * string lives here, not in the backend response.
 */

/**
 * The copy map: one entry per violation type the validate endpoint can
 * report. `label` is the row's tag, `description` explains the violation,
 * and `solutions` is a list of `{ text, available }` entries. `text` is the
 * line the user reads and acts on via the normal UI (the panel itself offers
 * NO fix actions); `available` says whether the UI can actually do it right
 * now. `available: false` means the UI can't do it yet — the line is still
 * shown, but dimmed with a "(not yet)" marker (never silently dropped).
 */
window.VIOLATION_COPY = {
	childless_u: {
		label: "Can't send a new message",
		description:
			"This conversation ends on a user message with no reply, so there's no place to send from. Clear it to continue.",
		solutions: [
			{ text: "Delete the last message", available: true },
			{ text: "Send a reply to it", available: false },
			{ text: "Edit it and regenerate", available: false },
		],
	},
	truncated_run: {
		label: "Incomplete run",
		description:
			"A run is truncated — it ends at a tool_use/tool_result with no final assistant message. Not normally reachable from the UI.",
		solutions: [
			{ text: "(Diagnostic) Regenerate or delete the run", available: false },
		],
	},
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
 * Display snippet for a violating node: the first 40 chars of the message's
 * plain text (plus a trailing "…" when the text was longer), or the node id
 * (uuid) itself when no such message exists or it has no text.
 * @param {string} nodeId — the violation's node id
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
