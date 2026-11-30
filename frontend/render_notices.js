/// <reference path="./global.d.ts" />

/**
 * Companion to render_core.js (shares its `messagesDiv`): staleness notices,
 * stray bubbles, the render-failure diagnostic, the per-message error section
 * (show/hide), and the in-flight guard bubble.
 */

if (!messagesDiv) {
	window.appendNotice = () => "";
	window.appendError = () => {};
	window.appendTurnDiagnostic = () => {};
	window.showError = () => {};
	window.hideError = () => {};
	window.showInflightGuard = () => {};
	window.clearInflightGuard = () => {};
	window.appendConversationError = () => {};
	window.recordConversationError = () => {};
	window.clearConversationError = () => {};
}

/**
 * @param {Message} node — the synthetic notice node (one text block).
 * @returns {{ preamble: string, markerLines: string[] }}
 */
function splitNoticeContent(node) {
	const lines = plainTextBlocks(node.content).split("\n");
	/** @type {string[]} */
	const markerLines = [];
	/** @type {string[]} */
	const preambleLines = [];
	for (const line of lines) {
		if (line.trim().startsWith("@@jd-app ")) {
			markerLines.push(line);
		} else {
			preambleLines.push(line);
		}
	}
	return {
		preamble: preambleLines.join("\n").trim(),
		markerLines,
	};
}

/**
 * @param {{ preamble: string, markerLines: string[] }} parts — the output of
 * splitNoticeContent.
 * @returns {HTMLDivElement | null}
 */
function buildNoticeBody(parts) {
	if (!parts.preamble && parts.markerLines.length === 0) {
		return null;
	}
	const body = document.createElement("div");
	if (parts.preamble) {
		const pre = document.createElement("div");
		pre.className = "notice-preamble";
		pre.innerText = parts.preamble;
		body.appendChild(pre);
	}
	if (parts.markerLines.length > 0) {
		const markers = document.createElement("div");
		markers.className = "notice-markers";
		const pre = document.createElement("pre");
		pre.innerText = parts.markerLines.join("\n");
		markers.appendChild(pre);
		body.appendChild(markers);
	}
	return body;
}

/**
 * Append ONE chat-flow synthetic staleness-notice node (run_id NULL) as a
 * STANDALONE amber block between the user card and the assistant card — no
 * chrome: `attachMessageChrome` is keyed on the card's run (`run_id`), which
 * a standalone notice lacks. (The branch-flow interior notice — a run MEMBER
 * hanging between the U node and the run head — renders INSIDE the assistant
 * card via `appendTurn`, not here.)
 * @param {Message} node — the synthetic notice node (one text block, run_id
 * NULL).
 * @returns {string} the rendered node's id.
 */
function appendNotice(node) {
	if (node.role !== "synthetic") {
		throw new Error(
			`appendNotice: node ${node.id} has role=${node.role} — only synthetic staleness-notice nodes render as notices`,
		);
	}
	if (!JD.state.developerMode) {
		return node.id;
	}

	const noticeEl = buildNoticeBody(splitNoticeContent(node));
	if (noticeEl) {
		noticeEl.className = "message notice";
		noticeEl.setAttribute("data-msg-id", node.id);
		messagesDiv.appendChild(noticeEl);
		messagesDiv.scrollTop = messagesDiv.scrollHeight;
	}
	return node.id;
}

/**
 * @param {string} text — the bubble's content text.
 * @param {{ color: string, extraClass?: string }} opts — `color` for the
 * content element's inline style (the existing per-bubble color), and an
 * extra class to add to the bubble (e.g. `inflight-guard-bubble`, which
 * `clearInflightGuard` keys on, and `conversation-error-bubble`, which
 * `clearConversationError` keys on).
 */
function appendStray(text, { color, extraClass }) {
	if (!messagesDiv) return;
	for (const stray of messagesDiv.querySelectorAll('[data-msg-id=""]')) {
		const el = /** @type {HTMLElement} */ (stray);
		if (el.textContent.trim() === text.trim()) {
			el.classList.remove("shake-once");
			void el.offsetWidth;
			el.classList.add("shake-once");
			el.addEventListener(
				"animationend",
				() => el.classList.remove("shake-once"),
				{ once: true },
			);
			return;
		}
	}

	const messageEl = document.createElement("div");
	messageEl.className = extraClass
		? `message assistant ${extraClass}`
		: "message assistant";
	messageEl.setAttribute("data-msg-id", "");

	const content = document.createElement("div");
	content.style.color = color;
	content.style.whiteSpace = "pre-wrap";
	content.textContent = text;
	messageEl.appendChild(content);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * Rendered error bubbles carry `conversation-error-bubble` so
 * `clearConversationError` can find and remove them from the live DOM (the
 * op-start / sibling-switch clear is a REAL clear, not just an in-memory
 * one).
 * @param {string} text
 */
function appendError(text) {
	appendStray(text, {
		color: "var(--jd-red)",
		extraClass: "conversation-error-bubble",
	});
}

/**
 * U11: surface a generation error for `conversationId` in the right place.
 * The raw error text is ALWAYS recorded in JD.state.conversationErrors
 * (recordConversationError). If the conversation is the open one, the red
 * bubble is rendered now as well (the existing appendError path) and the
 * record is marked viewed immediately — the user is literally looking at it,
 * so the sidebar stays clean. In-memory only: gone on reload.
 *
 * @param {string} conversationId — the conversation the error belongs to.
 * @param {string} text — the raw error text (never a generic fallback).
 */
function appendConversationError(conversationId, text) {
	if (!conversationId) {
		appendError(text);
		return;
	}
	recordConversationError(conversationId, text);
	if (isOpenConv(conversationId)) {
		appendError(text);
	}
}

/**
 * U11: record a raw generation error for `conversationId` and refresh the
 * sidebar. The record is `{ text, viewed }`: `viewed` follows unseen-dot
 * semantics — the sidebar error status is shown only while the conversation
 * has NOT yet been viewed, so an error arriving while the conversation is
 * the open one is viewed immediately (the bubble renders; the sidebar stays
 * clean), and an error for a not-yet-viewed conversation shows the status
 * until it is opened. The record itself persists across navigation
 * (opening the conversation re-renders the bubble and marks it viewed,
 * WITHOUT deleting it); the next edit operation in that conversation
 * (send/continue/branch/fork) or a sibling switch (navigateBranch) deletes
 * it (clearConversationError).
 *
 * @param {string} conversationId
 * @param {string} text — the raw error text.
 */
function recordConversationError(conversationId, text) {
	JD.state.conversationErrors[conversationId] = {
		text,
		viewed: isOpenConv(conversationId),
	};
	window.renderConversationList();
}

/**
 * U11: clear the recorded generation error for `conversationId` — the
 * deferred clear moment: the next edit operation IN that conversation
 * (send/continue/branch/fork) calls this at operation start, and a sibling
 * switch (navigateBranch) calls it when the new path becomes active — so a
 * fresh error from the operation (if it fails) re-records through
 * appendConversationError. When the conversation is the open one, the
 * rendered error bubble(s) are removed from the live DOM too — the visual
 * clear is a REAL clear (other stray bubble types, e.g. the gray notice,
 * are untouched). No-op when there is no record.
 *
 * @param {string} conversationId
 */
function clearConversationError(conversationId) {
	if (!(conversationId in JD.state.conversationErrors)) return;
	delete JD.state.conversationErrors[conversationId];
	if (isOpenConv(conversationId)) {
		for (const el of messagesDiv.querySelectorAll(
			".conversation-error-bubble",
		)) {
			el.remove();
		}
	}
	window.renderConversationList();
}

/**
 * Append a NEUTRAL inline notice — gray, not red — for endings that are
 * explicit but NOT failures (a stopped generation). Append it AFTER the
 * re-sync that re-renders (a notice appended before the re-render would be
 * wiped by it).
 * @param {string} text
 */
function appendInfo(text) {
	appendStray(text, { color: "var(--jd-gray-400)" });
}

/**
 * Ensure the in-flight guard bubble is showing for `convId` (the at-most-one
 * invariant lives on `JD.state.guardBubbleFor`).
 * @param {string} convId — the conversation the guarded generation belongs to.
 */
function showInflightGuard(convId) {
	const existing = messagesDiv.querySelector(".inflight-guard-bubble");
	if (existing && JD.state.guardBubbleFor === convId) return;
	if (existing) existing.remove();

	appendStray(
		"A generation is already in flight for this conversation — please wait.",
		{ color: "var(--jd-red)", extraClass: "inflight-guard-bubble" },
	);
	JD.state.guardBubbleFor = convId;
}

/**
 * @param {string} convId — the conversation whose generation just ended.
 */
function clearInflightGuard(convId) {
	if (JD.state.guardBubbleFor !== convId) return;
	const bubble = messagesDiv.querySelector(".inflight-guard-bubble");
	if (bubble) bubble.remove();
	JD.state.guardBubbleFor = null;
}

/**
 * @param {Array<JDContentBlock>} blocks
 * @returns {string}
 */
function diagnosticSnippet(blocks) {
	const text = plainTextBlocks(blocks);
	if (text.length === 0) return "(empty)";
	if (text.length <= 80) return text;
	return `${text.slice(0, 80)}…`;
}

/**
 * Render a loud inline diagnostic for a conversation region that failed to
 * render: the region's nodes plus the thrown error VERBATIM (raw — never
 * obfuscated). Always visible, NOT dev-gated — a repair signal for the real
 * user. No repair: it shows what's there; it does not re-partition,
 * re-render the broken region, or make it branchable/editable.
 * @param {Array<Message | [string, number]>} nodes — the region's nodes in
 * path order, or the active-path [id, variant] pairs when the node objects
 * are not fully available (a path-resolution failure).
 * @param {unknown} err — the thrown value, shown verbatim.
 */
function appendTurnDiagnostic(nodes, err) {
	const messageEl = document.createElement("div");
	messageEl.className = "message render-diagnostic";
	messageEl.setAttribute("data-msg-id", "");

	const heading = document.createElement("div");
	heading.className = "render-diagnostic-heading";
	heading.innerText = "Could not render this region";
	messageEl.appendChild(heading);

	const nodeList = document.createElement("div");
	nodeList.className = "render-diagnostic-nodes";
	for (const node of nodes) {
		const row = document.createElement("div");
		row.className = "render-diagnostic-node";
		if (Array.isArray(node)) {
			row.innerText = `id=${node[0]} variant=${node[1]}`;
		} else {
			const isToolNode =
				node.role === "tool_use" || node.role === "tool_result";
			const snippet = isToolNode
				? `[${node.role} content: ${node.content.length} block(s)]`
				: diagnosticSnippet(node.content);
			row.innerText = `id=${node.id} role=${node.role} — ${snippet}`;
		}
		nodeList.appendChild(row);
	}
	messageEl.appendChild(nodeList);

	const errorText = err instanceof Error ? err.message : String(err);
	const errorEl = document.createElement("pre");
	errorEl.className = "render-diagnostic-error";
	errorEl.innerText = errorText;
	messageEl.appendChild(errorEl);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * @param {string} messageId
 * @param {string} text
 * @param {(() => void) | null} branchFn
 */
function showError(messageId, text, branchFn = null) {
	const messageEl = /** @type {HTMLElement} */ (
		messagesDiv.querySelector(`[data-msg-id="${messageId}"]`)
	);
	if (!messageEl) return;

	let section = /** @type {HTMLElement} */ (
		messageEl.querySelector(".error-section")
	);

	if (!section) {
		section = document.createElement("div");
		section.className = "error-section";

		const details = document.createElement("div");
		details.className = "error-details";
		details.style.whiteSpace = "pre-wrap";
		section.appendChild(details);

		const ts = document.createElement("span");
		ts.className = "error-timestamp";
		ts.style.display = "block";
		ts.style.fontSize = "0.8rem";
		ts.style.color = "var(--jd-gray-500)";
		ts.style.marginTop = "0.25rem";
		section.appendChild(ts);

		const btn = document.createElement("button");
		btn.className = "retry-btn";
		btn.style.display = "none";
		btn.style.marginTop = "0.25rem";
		btn.innerText = "Retry";
		section.appendChild(btn);

		messageEl.appendChild(section);
	}

	/** @type {HTMLElement} */ (
		section.querySelector(".error-details")
	).innerText = text;
	/** @type {HTMLElement} */ (
		section.querySelector(".error-timestamp")
	).innerText = new Date().toLocaleTimeString();
	const btn = /** @type {HTMLButtonElement} */ (
		section.querySelector(".retry-btn")
	);
	if (branchFn) {
		btn.style.display = "inline-block";
		btn.onclick = branchFn;
	} else {
		btn.style.display = "none";
	}
	section.classList.add("visible");
}

/**
 * @param {string} messageId
 */
function hideError(messageId) {
	const messageEl = /** @type {HTMLElement} */ (
		messagesDiv.querySelector(`[data-msg-id="${messageId}"]`)
	);
	if (!messageEl) return;
	const section = /** @type {HTMLElement} */ (
		messageEl.querySelector(".error-section")
	);
	if (!section) return;
	section.classList.remove("visible");
	const btn = /** @type {HTMLButtonElement | null} */ (
		section.querySelector(".retry-btn")
	);
	if (btn) btn.style.display = "none";
}

window.appendNotice = appendNotice;
window.appendError = appendError;
window.appendConversationError = appendConversationError;
window.recordConversationError = recordConversationError;
window.clearConversationError = clearConversationError;
window.appendInfo = appendInfo;
window.appendTurnDiagnostic = appendTurnDiagnostic;
window.showError = showError;
window.hideError = hideError;
window.showInflightGuard = showInflightGuard;
window.clearInflightGuard = clearInflightGuard;
