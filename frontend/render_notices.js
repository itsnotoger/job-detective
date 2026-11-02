/// <reference path="./global.d.ts" />

/**
 * DOM rendering (render.js companion): the synthetic staleness-notice
 * renderers (the chat-flow standalone block — 0081 follow-up — plus the
 * shared body builder), the error bubble, the render-failure diagnostic
 * (plan 0082 Stage 1), the per-message error section (show/hide), and the
 * in-flight guard bubble (plan 0111 D3).
 *
 * Sibling of render.js (core message rendering): shares its `messagesDiv`
 * (render.js loads first) and calls its `plainTextBlocks` at call time.
 *
 * Developer-mode gating for the notices: when `JD.state.developerMode` is
 * true the chat-flow notice renders fully (preamble + raw `@@jd-app` marker
 * lines); when false NO DOM is emitted. The diagnostic is always visible
 * (NOT dev-gated) — a repair signal for the real user.
 */

// Guard: if #messages is missing, skip rendering entirely. (messagesDiv is
// declared in render.js, which loads before this file and logs the error.)
if (!messagesDiv) {
	window.appendNotice = () => "";
	window.appendError = () => {};
	window.appendTurnDiagnostic = () => {};
	window.showError = () => {};
	window.hideError = () => {};
	window.showInflightGuard = () => {};
	window.clearInflightGuard = () => {};
}

/**
 * Split a synthetic notice's single text block into the human-readable
 * preamble and the raw marker lines (plan 0078 F2: shared by the chat-flow
 * standalone block (0081 follow-up) and the in-card branch-flow notice). The
 * notice's content
 * is a single `text` block: a human-readable preamble line(s) followed by
 * one marker line per stale/removed app, each of the form `@@jd-app <uuid> …`.
 * Marker lines are exactly the lines whose trimmed form starts with
 * `@@jd-app `.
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
 * Build the notice BODY element — the preamble div (`.notice-preamble`) and
 * the raw marker-lines block (`.notice-markers > pre`, kept verbatim) — for
 * a synthetic notice. Returns null when there is nothing to show (empty
 * content — no preamble text, no marker lines): the caller skips the append
 * rather than emit a bare empty box. The caller sets the element's class
 * (standalone `.message.notice` vs in-card `.notice`) and its data-msg-id.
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
 * Append ONE chat-flow synthetic staleness-notice node (run_id NULL, 0081
 * follow-up) as a STANDALONE amber block between the user card and the
 * assistant card — NOT a card: no chrome, no actions (the backend does not
 * let you edit/branch/delete it), so `attachMessageChrome` is never called
 * here. (The branch-flow interior notice — a run MEMBER that hangs between
 * the U node and the run head — renders INSIDE the assistant card via
 * `appendTurn`, plan 0078 F2, and does NOT come through here.)
 *
 * Developer-mode gating (read from state AT RENDER TIME): when
 * `JD.state.developerMode` is true the notice renders fully (preamble + the
 * raw marker lines verbatim); when false NO DOM is emitted at all — the run
 * model still accounts for the node (the tree renders correctly), only the
 * display is hidden.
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
	// Normal mode: the notice is hidden entirely — no DOM emitted.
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
 * Append a STRAY bubble (a `data-msg-id=""` node — wiped by
 * `clearMessagesExcept` on the next navigation, so no legitimate same-text
 * stacking survives a re-render) with content-text DEDUP (0112 item 3): a
 * stray whose trimmed text matches an existing stray's trimmed text is NEVER
 * appended twice — the existing bubble gets a one-shot shake instead
 * (re-armed on `animationend`, so a later duplicate re-triggers). Private:
 * `appendError` / `appendInfo` / `showInflightGuard` route through it.
 * @param {string} text — the bubble's content text.
 * @param {{ color: string, extraClass?: string }} opts — `color` for the
 * content element's inline style (the existing per-bubble color), and an
 * extra class to add to the bubble (e.g. `inflight-guard-bubble`, which
 * `clearInflightGuard` keys on).
 */
function appendStray(text, { color, extraClass }) {
	if (!messagesDiv) return;
	// Dedup scan: the EXACT attribute-equals-empty-string selector (a bare
	// [data-msg-id] would match real cards; the in-progress ellipsis shells
	// carry NO data-msg-id attribute at all, so they never match).
	for (const stray of messagesDiv.querySelectorAll('[data-msg-id=""]')) {
		const el = /** @type {HTMLElement} */ (stray);
		if (el.textContent.trim() === text.trim()) {
			// Re-trigger reliably even if a shake is mid-flight (the class is
			// also removed on animationend, so a plain add is the common path).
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
 * Append an error message bubble to the messages container. Routes through
 * `appendStray` (0112 item 3): a duplicate text shakes the existing bubble
 * instead of stacking a second one.
 * @param {string} text
 */
function appendError(text) {
	appendStray(text, { color: "var(--jd-red)" });
}

/**
 * Append a NEUTRAL inline notice — the same stray-bubble shape as
 * `appendError` (a `data-msg-id=""` node: wiped by `clearMessagesExcept` on
 * the next navigation), but gray instead of red — for endings that are
 * explicit but NOT failures (plan 0111 Inc 4, D5: a stopped generation).
 * Append it AFTER the re-sync that re-renders (a notice appended before the
 * re-render would be wiped by it). Routes through `appendStray` (0112 item
 * 3): a duplicate text shakes the existing bubble instead of stacking a
 * second one.
 * @param {string} text
 */
function appendInfo(text) {
	appendStray(text, { color: "var(--jd-gray-400)" });
}

// --- In-flight guard bubble (plan 0111 D3) ---

/**
 * Ensure the in-flight guard bubble is showing for `convId` (plan 0111 D3):
 * at most ONE such bubble exists at a time, scoped to the conversation it
 * refers to (`JD.state.guardBubbleFor`). If a bubble is already shown for the
 * same conversation this is a no-op; otherwise any existing bubble (for a
 * different conversation) is removed and a fresh one appended. The bubble is
 * a stray like an error bubble (`data-msg-id=""`): `clearMessagesExcept`
 * drops it on the next navigation, so the helper re-adds it on demand — the
 * DOM is the anchor, `guardBubbleFor` only records which conversation the
 * shown bubble refers to. The fresh append is delegated to `appendStray`
 * (0112 item 3) — the CLASS-based pre-step above stays the dedup that
 * `clearInflightGuard`'s contract (query by `.inflight-guard-bubble`, gate
 * on `guardBubbleFor`) relies on.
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
 * Clear the in-flight guard bubble, but ONLY when it refers to `convId`
 * (plan 0111 D3): each generation's finally calls this with its OWN
 * (captured) conversation id, so a late-finishing generation never removes a
 * bubble that now belongs to another conversation's in-flight attempt.
 * @param {string} convId — the conversation whose generation just ended.
 */
function clearInflightGuard(convId) {
	if (JD.state.guardBubbleFor !== convId) return;
	const bubble = messagesDiv.querySelector(".inflight-guard-bubble");
	if (bubble) bubble.remove();
	JD.state.guardBubbleFor = null;
}

/**
 * Short content snippet for a diagnostic node row (plan 0082 Stage 1): the
 * first 80 chars of the node's plain text (plus a trailing "…" when longer),
 * "(empty)" for a text node with no text.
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
 * render (plan 0082 Stage 1): the region's nodes — one row each with `id`,
 * `role`, `content_type`, and a short content snippet — plus the thrown error
 * VERBATIM (raw — never obfuscated). It is a repair signal for the REAL
 * USER: always visible, NOT dev-gated.
 *
 * A "stray" like an error bubble (`appendError`): `data-msg-id=""`, so
 * `clearMessagesExcept` removes it on the next navigation and it is
 * re-rendered with the region. No repair — it shows what's there; it does not
 * re-partition, re-render the broken region "correctly", or make it
 * branchable/editable. No validation button (plan 0082 Stage 2).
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

	// The region's nodes — one row each (id / role / content_type / snippet).
	// A [id, variant] pair means the node object itself is not available
	// (the path resolution threw).
	const nodeList = document.createElement("div");
	nodeList.className = "render-diagnostic-nodes";
	for (const node of nodes) {
		const row = document.createElement("div");
		row.className = "render-diagnostic-node";
		if (Array.isArray(node)) {
			row.innerText = `id=${node[0]} variant=${node[1]}`;
		} else {
			const snippet =
				node.content_type === "text"
					? diagnosticSnippet(node.content)
					: `[${node.content_type} content: ${node.content.length} block(s)]`;
			row.innerText = `id=${node.id} role=${node.role} content_type=${node.content_type} — ${snippet}`;
		}
		nodeList.appendChild(row);
	}
	messageEl.appendChild(nodeList);

	// The thrown error, verbatim (raw detail — never obfuscated).
	const errorText = err instanceof Error ? err.message : String(err);
	const errorEl = document.createElement("pre");
	errorEl.className = "render-diagnostic-error";
	errorEl.innerText = errorText;
	messageEl.appendChild(errorEl);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * Show error details in the error section of a message.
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

	// Lazy create: build the error section DOM on first call.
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
 * Hide the error section of a message.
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
window.appendInfo = appendInfo;
window.appendTurnDiagnostic = appendTurnDiagnostic;
window.showError = showError;
window.hideError = hideError;
window.showInflightGuard = showInflightGuard;
window.clearInflightGuard = clearInflightGuard;
