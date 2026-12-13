/// <reference path="./global.d.ts" />

if (!messagesDiv) {
	window.appendNotice = () => "";
	window.appendTurnDiagnostic = () => {};
	window.showError = () => {};
	window.hideError = () => {};
	window.showInflightGuard = () => {};
	window.clearInflightGuard = () => {};
	window.showRunFailure = () => {};
	window.showTransientError = () => {};
	window.showHint = () => {};
	window.clearRunFailure = () => {};
	window.clearTransientSurfaces = () => {};
	window.rerenderRunFailure = () => {};
	window.registerTransientSurface = () => {};
	window.armHoldExpiry = () => {};
}

/**
 * @typedef {"transient-error" | "hint" | "record"} SurfaceKind
 */

const CLEAR_GRACE_MS = 200;

const FADE_OUT_MS = 200;

/**
 * @typedef {{ el: HTMLElement, text: string, kind: SurfaceKind, held: boolean, expiryTimer: number | null }} SurfaceEntry
 */

/**
 * @typedef {{ surfaces: SurfaceEntry[] }} SurfaceRegistryEntry
 */

/** @type {Map<string, SurfaceRegistryEntry>} convId -> its registered surfaces */
const surfaceRegistry = new Map();

/**
 * @param {SurfaceEntry} s
 */
function releaseHoldClock(s) {
	if (s.expiryTimer !== null) {
		clearTimeout(s.expiryTimer);
		s.expiryTimer = null;
	}
}

/**
 * @param {SurfaceEntry} s
 */
function holdSurface(s) {
	if (s.held) return;
	s.held = true;
}

/**
 * Arm the hold expiry clocks: for each held surface of `convId` that has no
 * clock yet, start a one-shot clock that fades it out at grace expiry
 * (CLEAR_GRACE_MS). This is the canonical statement of the hold/arm/expire
 * protocol: the clock arms when the re-emission is ruled out - whichever
 * comes first: (i) the op's response is a NON-2xx rejection (the op sites
 * call this in the !response.ok branch), or (ii) the op settles
 * (clearInflightGuard). A 2xx acceptance of a STREAMING run op (send /
 * continue / branch) does NOT arm: the run can still fail later as a
 * relayed RunFailedError line, which must find the held surface and wiggle
 * it in place instead of flashing (clear→reappear); that late re-emit
 * arrives before the op settles, so the settle event arms it in time.
 * Non-streaming ops (fork, delete, edit) arm on their single response. A
 * sibling switch (navigateBranch) arms immediately when no op is in flight -
 * the one clear moment with no op to arm it. Surfaces already wiggled
 * (un-held) are never armed; an already-armed clock is kept one-shot (not
 * extended).
 * @param {string} convId
 */
function armHoldExpiry(convId) {
	const entry = surfaceRegistry.get(convId);
	if (!entry) return;
	for (const s of entry.surfaces) {
		if (s.held && s.expiryTimer === null) {
			s.expiryTimer = setTimeout(
				() => expireHeldSurface(convId, s),
				CLEAR_GRACE_MS,
			);
		}
	}
}

/**
 * Grace expiry: the held clock has fired.
 * Un-hold the surface and drop it from the registry; if its element is still
 * connected, fade it out (CSS animation) before removing it - the removal
 * is timer-driven so it is deterministic under happy-dom (no animationend).
 * A kind-`record` surface also deletes its record with it, guarded by the
 * surface's text: the record is deleted only when the live record still
 * matches this surface's text AND the bubble is still connected (the clear
 * moment's own record) - or the bubble is already dead (wiped by a
 * re-render) and the record was viewed (navigate-away + op success: a stale
 * record). A different-text record is a FRESHER cross-op re-record that
 * must survive this fade, and an unviewed re-record keeps its sidebar
 * status.
 * @param {string} convId
 * @param {SurfaceEntry} s
 */
function expireHeldSurface(convId, s) {
	s.expiryTimer = null;
	if (!s.held) return;
	const entry = surfaceRegistry.get(convId);
	if (entry) {
		entry.surfaces = entry.surfaces.filter((x) => x !== s);
	}
	s.held = false;
	const connected = s.el.isConnected;
	const rec =
		s.kind === "record" ? JD.state.conversationErrors[convId] : undefined;
	const stale =
		rec != null && rec.text.trim() === s.text && (connected || rec.viewed);
	if (s.kind === "record" && stale) {
		delete JD.state.conversationErrors[convId];
		window.renderConversationList();
	}
	if (connected) {
		s.el.classList.add("fade-out-once");
		setTimeout(() => s.el.remove(), FADE_OUT_MS);
	}
}

/**
 * @param {string} convId
 * @returns {SurfaceRegistryEntry}
 */
function surfaceEntryFor(convId) {
	let entry = surfaceRegistry.get(convId);
	if (!entry) {
		entry = { surfaces: [] };
		surfaceRegistry.set(convId, entry);
	}
	return entry;
}

/**
 * @param {SurfaceRegistryEntry} entry
 */
function dropDeadSurfaces(entry) {
	entry.surfaces = entry.surfaces.filter((s) => {
		if (s.el.isConnected) return true;
		if (s.held) releaseHoldClock(s);
		return false;
	});
}

/**
 * @param {string} convId
 * @param {HTMLElement} el
 * @param {string} text - the surface's trimmed text (the wiggle key).
 * @param {SurfaceKind} kind
 */
function registerSurface(convId, el, text, kind) {
	surfaceEntryFor(convId).surfaces.push({
		el,
		text,
		kind,
		held: false,
		expiryTimer: null,
	});
}

/**
 * @param {Message} node - the synthetic notice node (one text block).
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
 * @param {{ preamble: string, markerLines: string[] }} parts - the output of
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
 * STANDALONE amber block between the user card and the assistant card - no
 * chrome: `attachMessageChrome` is keyed on the card's run (`run_id`), which
 * a standalone notice lacks. (The branch-flow interior notice - a run MEMBER
 * hanging between the U node and the run head - renders INSIDE the assistant
 * card via `appendTurn`, not here.)
 * @param {Message} node - the synthetic notice node (one text block, run_id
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
 * @param {string} text - the bubble's content text.
 * @param {{ color: string, extraClass?: string, action?: JDErrorBubbleAction }} opts
 * @returns {HTMLElement}
 */
function buildStrayEl(text, { color, extraClass, action }) {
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
	if (action) {
		const btn = document.createElement("button");
		btn.className = "error-action-btn";
		btn.innerText = action.label;
		btn.title = action.title;
		btn.onclick = () => action.onclick();
		messageEl.appendChild(btn);
	}
	return messageEl;
}

/**
 * @param {string} convId
 * @param {string} text
 * @returns {HTMLElement | null} the wiggled existing surface, or null.
 */
function wiggleExistingSurface(convId, text) {
	const entry = surfaceRegistry.get(convId);
	if (!entry) return null;
	entry.surfaces = entry.surfaces.filter((s) => s.el.isConnected || s.held);
	for (const s of entry.surfaces) {
		if (s.text != null && s.text.trim() === text.trim()) {
			if (!s.el.isConnected) {
				messagesDiv.appendChild(s.el);
				messagesDiv.scrollTop = messagesDiv.scrollHeight;
			}
			if (s.held) {
				s.held = false;
				releaseHoldClock(s);
			}
			s.el.classList.remove("shake-once");
			void s.el.offsetWidth;
			s.el.classList.add("shake-once");
			s.el.addEventListener(
				"animationend",
				() => s.el.classList.remove("shake-once"),
				{ once: true },
			);
			return s.el;
		}
	}
	return null;
}

/**
 * @param {string | null} convId
 * @param {string} text
 * @param {{ color: string, extraClass?: string, action?: JDErrorBubbleAction }} opts
 * @param {SurfaceKind} kind
 * @returns {HTMLElement} the (wiggled or new) bubble element.
 */
function appendStrayRegistered(convId, text, opts, kind) {
	const key = convId ?? "";
	const wiggled = wiggleExistingSurface(key, text);
	if (wiggled) return wiggled;
	const el = buildStrayEl(text, opts);
	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	registerSurface(key, el, text.trim(), kind);
	return el;
}

/**
 * @param {string} conversationId
 * @param {string} text - the raw error text (never a generic fallback).
 */
function showRunFailure(conversationId, text) {
	if (!conversationId) {
		showTransientError(text);
		return;
	}
	const openId = window.openConversationId();
	JD.state.conversationErrors[conversationId] = {
		text,
		viewed: openId === conversationId,
	};
	window.renderConversationList();
	if (openId === conversationId) {
		appendStrayRegistered(
			conversationId,
			text,
			{ color: "var(--jd-red)", extraClass: "conversation-error-bubble" },
			"record",
		);
	}
}

/**
 * Transient errors are persistent records: the text is recorded against the
 * open conversation (latest wins per convId) and rendered as a record surface
 * that survives re-renders. With no conversation open it stays a transient
 * stray surface.
 *
 * @param {string} text
 * @param {JDErrorBubbleAction} [action] the 400 in-bubble action slot
 */
function showTransientError(text, action) {
	const openId = window.openConversationId();
	if (openId !== null) {
		JD.state.conversationErrors[openId] = { text, viewed: true };
		window.renderConversationList();
		appendStrayRegistered(
			openId,
			text,
			{
				color: "var(--jd-red)",
				extraClass: "conversation-error-bubble",
				action,
			},
			"record",
		);
		return;
	}
	appendStrayRegistered(
		"",
		text,
		{ color: "var(--jd-red)", extraClass: "conversation-error-bubble", action },
		"transient-error",
	);
}

/**
 * @param {string} text
 */
function showHint(text) {
	appendStrayRegistered(
		window.openConversationId(),
		text,
		{ color: "var(--jd-gray-400)" },
		"hint",
	);
}

/**
 * @param {string} conversationId
 */
function clearTransientSurfaces(conversationId) {
	const openId = window.openConversationId() ?? "";
	if (openId !== conversationId) return;
	const entry = surfaceRegistry.get(conversationId);
	if (entry) {
		dropDeadSurfaces(entry);
		for (const s of entry.surfaces) {
			if (s.kind !== "record") holdSurface(s);
		}
	}
	removeInProgressEllipsis();
}

/**
 * @param {string} conversationId
 */
function clearRunFailure(conversationId) {
	if (!(conversationId in JD.state.conversationErrors)) return;
	const entry = surfaceRegistry.get(conversationId);
	if (entry) {
		dropDeadSurfaces(entry);
		for (const s of entry.surfaces) {
			if (s.kind === "record") holdSurface(s);
		}
	}
}

/**
 * @param {string} conversationId
 */
function rerenderRunFailure(conversationId) {
	const rec = JD.state.conversationErrors[conversationId];
	if (!rec) return;
	rec.viewed = true;
	appendStrayRegistered(
		conversationId,
		rec.text,
		{ color: "var(--jd-red)", extraClass: "conversation-error-bubble" },
		"record",
	);
	window.renderConversationList();
}

/**
 * @param {string | null} conversationId
 * @param {HTMLElement} el
 * @param {string} [text] the surface's trimmed text (defaults to the
 * element's own textContent; the wiggle-on-duplicate key).
 */
function registerTransientSurface(conversationId, el, text) {
	if (!conversationId) return;
	registerSurface(
		conversationId,
		el,
		(text ?? el.textContent ?? "").trim(),
		"transient-error",
	);
}

/**
 * @param {string} convId
 * @param {Element | null} el
 */
function unregisterSurface(convId, el) {
	const entry = surfaceRegistry.get(convId);
	if (!entry || !el) return;
	entry.surfaces = entry.surfaces.filter((s) => {
		if (s.el !== el) return true;
		if (s.held) releaseHoldClock(s);
		return false;
	});
}

/**
 * @param {string} convId - the conversation the guarded generation belongs to.
 */
function showInflightGuard(convId) {
	const existing = messagesDiv.querySelector(".inflight-guard-bubble");
	if (existing && JD.state.guardBubbleFor === convId) return;
	if (existing) existing.remove();

	appendStrayRegistered(
		convId,
		"A generation is already in flight for this conversation — please wait.",
		{ color: "var(--jd-red)", extraClass: "inflight-guard-bubble" },
		"transient-error",
	);
	JD.state.guardBubbleFor = convId;
}

/**
 * @param {string} convId - the conversation whose op/generation just ended.
 */
function clearInflightGuard(convId) {
	armHoldExpiry(convId);
	if (JD.state.guardBubbleFor !== convId) return;
	const bubble = messagesDiv.querySelector(".inflight-guard-bubble");
	if (bubble) bubble.remove();
	unregisterSurface(convId, bubble);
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
 * render: the region's nodes plus the thrown error VERBATIM (raw - never
 * obfuscated). Always visible, NOT dev-gated - a repair signal for the real
 * user. No repair: it shows what's there; it does not re-partition,
 * re-render the broken region, or make it branchable/editable.
 * @param {Array<Message | [string, number]>} nodes - the region's nodes in
 * path order, or the active-path [id, variant] pairs when the node objects
 * are not fully available (a path-resolution failure).
 * @param {unknown} err - the thrown value, shown verbatim.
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
		ts.style.fontSize = "var(--jd-fs-sm)";
		ts.style.color = "var(--jd-gray-500)";
		ts.style.marginTop = "var(--jd-sp-xs)";
		section.appendChild(ts);

		const btn = document.createElement("button");
		btn.className = "retry-btn";
		btn.style.display = "none";
		btn.style.marginTop = "var(--jd-sp-xs)";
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
window.appendTurnDiagnostic = appendTurnDiagnostic;
window.showError = showError;
window.hideError = hideError;
window.showInflightGuard = showInflightGuard;
window.clearInflightGuard = clearInflightGuard;
window.showRunFailure = showRunFailure;
window.showTransientError = showTransientError;
window.showHint = showHint;
window.clearRunFailure = clearRunFailure;
window.clearTransientSurfaces = clearTransientSurfaces;
window.rerenderRunFailure = rerenderRunFailure;
window.registerTransientSurface = registerTransientSurface;
window.armHoldExpiry = armHoldExpiry;
