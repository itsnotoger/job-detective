/// <reference path="./global.d.ts" />

/**
 * Frontend-owned English copy for the read-only validation flow (plan 0055
 * Inc 1). The backend sends SEMANTIC KEYS (`violation.type`); every display
 * string lives here, not in the backend response.
 */

/**
 * The copy map: one entry per violation type the validate endpoint can
 * report. `label` is the row's tag, `description` explains the violation,
 * and `solutions` are plain-text lines the user reads and acts on via the
 * normal UI (the panel itself offers NO fix actions).
 */
window.VIOLATION_COPY = {
	childless_u: {
		label: "Unanswered question",
		description:
			"A user message has no reply — its run was deleted, leaving a dangling question.",
		solutions: [
			"Generate an assistant reply to this question",
			"Edit the question and regenerate a reply",
			"Delete the question",
		],
	},
	truncated_run: {
		label: "Incomplete run",
		description:
			"A run is truncated — it ends at a tool_use/tool_result with no final assistant message. Not normally reachable from the UI.",
		solutions: ["(Diagnostic) Regenerate or delete the run."],
	},
	invariant: {
		label: "Internal state error",
		description:
			"The backend detected an impossible navigation state — a backend bug.",
		solutions: ["(No user action) This indicates a backend bug; report it."],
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
