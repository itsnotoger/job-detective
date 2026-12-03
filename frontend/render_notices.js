/// <reference path="./global.d.ts" />

/**
 * Companion to render_core.js (shares its `messagesDiv`): staleness notices,
 * stray bubbles, the render-failure diagnostic, the per-message error section
 * (show/hide), the in-flight guard bubble, and the per-conversation
 * error/hint SURFACE REGISTRY (plan 0147).
 *
 * The registry is the ONLY production path to the error/hint DOM and the
 * ONLY clear source: a per-conversation list of registered surfaces
 * (elements the framework itself appended or was told to track). Clearing
 * iterates the registry and removes elements BY IDENTITY — never a DOM
 * class query — so an unregistered element can never be swept as
 * collateral (plan 0147, decisions 1/5).
 */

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
 * The meaning class of a registered surface. `record` surfaces are the
 * rendered bubbles of a recorded run-failure - held (grace, Inc 8) by
 * clearRunFailure at the explicit clear moments and deleted WITH the record
 * at grace expiry; every other kind is TRANSIENT - held by
 * clearTransientSurfaces at every authoritative op start and left to
 * re-render on navigation.
 * @typedef {"transient-error" | "hint" | "record"} SurfaceKind
 */

/**
 * The grace window (issue B, event-based) for a clear: at an op start a
 * non-record surface (clearTransientSurfaces) and, since Inc 8, the
 * record's bubble (clearRunFailure) are HELD (no clock yet) until the
 * re-emission is ruled out, then their one-shot expiry clocks run for this
 * long before the surfaces fade out (FADE_OUT_MS) and are removed. The
 * clock arms when the re-emission is ruled out - whichever comes first:
 * (i) the op's response is a NON-2xx rejection (a synchronous failure - the
 * re-emit already happened as the rejection bubble), or (ii) the op settles
 * (clearInflightGuard). A 2xx acceptance of a STREAMING run op (send /
 * continue / branch) does NOT arm: the run can still fail later as a
 * relayed RunFailedError line, which must find the held surface and wiggle
 * it in place instead of flashing (clear→reappear); that late re-emit
 * arrives before the op settles, so the settle event arms it in time.
 * Non-streaming ops (fork, delete, edit) arm on their single response. A
 * sibling switch (navigateBranch) arms immediately when no op is in
 * flight - the one clear moment with no op to arm it.
 * @type {number}
 */
const CLEAR_GRACE_MS = 200;

/** The held surface's fade-out animation length (ms) at grace expiry. */
const FADE_OUT_MS = 200;

/**
 * @typedef {{ el: HTMLElement, text: string, kind: SurfaceKind, held: boolean, expiryTimer: number | null }} SurfaceEntry
 * a registered surface: the element (removed by identity on clear), its
 * trimmed text (the wiggle-on-duplicate key), its meaning class, and its
 * grace state — `held` (held at the last op-start clear) and the one-shot
 * expiry clock that fades it out at grace expiry (null while held but not
 * yet armed, and when not held).
 */

/**
 * @typedef {{ surfaces: SurfaceEntry[] }} SurfaceRegistryEntry
 */

/** @type {Map<string, SurfaceRegistryEntry>} convId -> its registered surfaces */
const surfaceRegistry = new Map();

/**
 * Release a surface's hold clock (issue B): cancel the pending grace-expiry
 * timer, if any. Called when a held surface is wiggled (un-held) or dropped
 * before its clock fires.
 * @param {SurfaceEntry} s
 */
function releaseHoldClock(s) {
	if (s.expiryTimer !== null) {
		clearTimeout(s.expiryTimer);
		s.expiryTimer = null;
	}
}

/**
 * Hold a surface across a clear (issue B, event-based; records since Inc 8):
 * keep it in the DOM and the registry, ARMED BUT NOT TICKING (no clock yet).
 * The expiry clock is started later by armHoldExpiry when the re-emission is
 * ruled out. An already-held surface is untouched (a second clear does not
 * extend or re-arm anything).
 * @param {SurfaceEntry} s
 */
function holdSurface(s) {
	if (s.held) return;
	s.held = true;
}

/**
 * Arm the hold expiry clocks (issue B, event-based): for each held surface
 * of `convId` that has no clock yet, start a one-shot clock that fades it
 * out at grace expiry. Called from the events that rule out a
 * re-emission, whichever comes first: (i) the op's response is a NON-2xx
 * rejection (the op sites call this in the !response.ok branch), and (ii)
 * the op settles (clearInflightGuard). A 2xx acceptance of a streaming run
 * op does NOT arm (the relay can still fail later as a RunFailedError
 * line); its settle arms. Surfaces already wiggled (un-held) are never
 * armed; an already-armed clock is kept one-shot (not extended).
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
 * Grace expiry (issue B, records since Inc 8): the held clock has fired.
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
 * Look up (or create) the registry entry for a conversation.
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
 * Drop DEAD surfaces (elements no longer in the DOM) from an entry,
 * releasing any held clock. After a re-render every surface is detached, so
 * clear decisions are made against the current DOM generation only. (The
 * wiggle path does NOT use this for its pre-pass: it keeps HELD dead
 * surfaces, which a same-text re-emission may still re-attach.)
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
 * Register an existing surface element under `convId` (the internal
 * registration used by the show* APIs and registerTransientSurface).
 * @param {string} convId
 * @param {HTMLElement} el
 * @param {string} text — the surface's trimmed text (the wiggle key).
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
 * Build (without appending) a stray bubble element for `text`.
 * @param {string} text — the bubble's content text.
 * @param {{ color: string, extraClass?: string, action?: JDErrorBubbleAction }} opts
 * — `color` for the content element's inline style (the existing per-bubble
 * color), an extra class to add to the bubble (e.g. `inflight-guard-bubble`,
 * which `clearInflightGuard` keys on, and `conversation-error-bubble`, the
 * run-failure / transient-error class), and the 400 in-bubble action slot —
 * appended INTO the bubble content when present, so the action shares the
 * bubble's one surface and one lifecycle (the wiggle covers the button too).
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
 * Wiggle-on-duplicate (preserved from the pre-0147 appendStray): if a
 * registered surface for `convId` already carries the same trimmed text,
 * re-trigger its shake-once and return it instead of appending a duplicate.
 * Two shapes of same-text survivor: a LIVE element is wiggled in place; a
 * DETACHED HELD element is the same-op grace survivor whose bubble a mid-op
 * full re-render wiped (e.g. the relayed U node's renderTree) - the SAME
 * element is re-attached (identity preserved: no fresh append, no flash). A
 * detached NON-held element was wiped on purpose by a re-render: it is
 * dropped and the caller appends fresh (original semantics).
 * @param {string} convId
 * @param {string} text
 * @returns {HTMLElement | null} the wiggled existing surface, or null.
 */
function wiggleExistingSurface(convId, text) {
	const entry = surfaceRegistry.get(convId);
	if (!entry) return null;
	// Pre-pass: drop NON-held dead surfaces (wiped on purpose by a
	// re-render). HELD dead surfaces are KEPT - they are the same-op grace
	// survivors a same-text re-emission may still re-attach (below).
	entry.surfaces = entry.surfaces.filter((s) => s.el.isConnected || s.held);
	for (const s of entry.surfaces) {
		if (s.text != null && s.text.trim() === text.trim()) {
			if (!s.el.isConnected) {
				// A HELD dead same-text surface: a mid-op full re-render
				// detached it. Re-attach the SAME element (identity
				// preserved) and scroll it back into view.
				messagesDiv.appendChild(s.el);
				messagesDiv.scrollTop = messagesDiv.scrollHeight;
			}
			// Issue B: a same-text re-issue within the grace window reuses
			// the HELD element - un-hold it so it survives this and future
			// clears.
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
 * Append (or wiggle) a stray bubble, registering it under `convId`. With no
 * conversation id (a new-chat view, where openConversationId() is null) the
 * bubble is registered under the empty key "": the new-chat view IS the open
 * view, so a same-text re-issue wiggles the same element (never stacking a
 * duplicate) and the next new-chat op start (clearTransientSurfaces(""))
 * sweeps it like any other transient surface.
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
 * U11 run-failure (plan 0147): surface a generation failure for
 * `conversationId` in the right place. ALWAYS records the raw text in
 * JD.state.conversationErrors as `{ text, viewed }` — the ONLY persistent
 * error class (decision 3): `viewed` follows unseen-dot semantics (an error
 * arriving while the conversation is the open one is viewed immediately —
 * the sidebar stays clean). When the conversation is the open one, the red
 * bubble is ALSO rendered now (registered, kind `record`). The record
 * survives navigation (re-rendered on open - rerenderRunFailure). At the
 * explicit clear moments - the next edit operation in that conversation
 * (send/continue/branch/fork op start) or a sibling switch (navigateBranch)
 * - clearRunFailure HOLDS the rendered bubble (grace, Inc 8), and the
 * record is deleted with its bubble at grace expiry (expireHeldSurface), so
 * a same-op re-failure wiggles the held bubble in place instead of
 * flashing.
 *
 * A missing `conversationId` degrades to a transient red bubble with no
 * record (a new-chat pre-run rejection mints nothing to key to).
 *
 * @param {string} conversationId
 * @param {string} text — the raw error text (never a generic fallback).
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
 * Transient error (plan 0147): a red bubble for a synchronous/precondition
 * failure — a 400 rejection, a validation failure, a sync/delete/edit/stop
 * failure, a protocol error, an input precondition. NO record, never a
 * sidebar dot (decision 2). Registered under the open conversation (the
 * empty key when no conversation is open), so the next authoritative op
 * start (clearTransientSurfaces) removes it by identity, and any re-render
 * wipes it.
 * @param {string} text
 * @param {JDErrorBubbleAction} [action] the 400 in-bubble action slot
 * (appended INTO the bubble content when present: one surface, one
 * lifecycle; a same-text re-issue wiggles the bubble WITH the button).
 */
function showTransientError(text, action) {
	appendStrayRegistered(
		window.openConversationId(),
		text,
		{ color: "var(--jd-red)", extraClass: "conversation-error-bubble", action },
		"transient-error",
	);
}

/**
 * Hint (plan 0147): a neutral gray bubble for an explicit but NON-failure
 * ending (a stopped generation). NO record. Same lifecycle as a transient
 * error: cleared at op start, wiped by re-render. (Replaces appendInfo.)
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
 * Transient clear (plan 0147 + issue B, event-based): at every authoritative
 * op start, every TRANSIENT registered surface for `conversationId` -
 * transient-error, hint, validation, and any leftover inflight-guard
 * surface - is HELD rather than removed: it stays in the DOM and the
 * registry, ARMED BUT NOT TICKING (no expiry clock yet). The clock arms when
 * the re-emission is ruled out: the op's response is a NON-2xx rejection
 * (the op sites call armHoldExpiry in the !response.ok branch) or the op
 * settles (clearInflightGuard), whichever comes first; a 2xx acceptance of
 * a streaming run op does NOT arm (the relay can still fail later as a
 * RunFailedError line - that late re-emit must find the held surface and
 * wiggle it, and it arrives before the settle that arms); then the held
 * surface fades out after CLEAR_GRACE_MS. A same-text re-issue BEFORE that
 * point wiggles the held element (un-holding it) instead of flashing
 * clear->reappear - the fix for the issue B flash, including LATE failures
 * (a dead backend whose rejection arrives after any fixed window, or an
 * accepted run whose provider failure relays late).
 * Owner-side removals (the owner re-rendering its own surface) and a
 * re-render (dropDeadSurfaces) are still IMMEDIATE. The in-progress ellipsis
 * is dropped immediately (it has no surface identity to hold). No-op unless
 * the conversation is the open one (the DOM renders exactly one conversation
 * at a time) - the open view's key is its id, or "" when no conversation is
 * open (the new-chat view, where its surfaces register under the empty key).
 * The record is NOT touched (decision 2).
 * @param {string} conversationId
 */
function clearTransientSurfaces(conversationId) {
	// The open view's key: the open conversation's id, or "" for the new-chat
	// view (openConversationId() is null there) - where new-chat surfaces
	// register.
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
 * Run-failure clear (plan 0147, Inc 8 hold + grace): the explicit clear
 * moment for a recorded generation error - the next edit operation IN that
 * conversation (send/continue/branch/fork) calls this at operation start,
 * and a sibling switch (navigateBranch) calls it when the new path becomes
 * active. It HOLDS the kind-`record` surface (keeps it in the DOM and the
 * registry, armed but not ticking) instead of destroying it, and KEEPS the
 * record (JD.state.conversationErrors) consistent with the surface: the
 * sidebar dot stays for the duration of the op, and both are deleted at
 * grace expiry (expireHeldSurface) with a text guard so a newer cross-op
 * re-record survives. A same-op re-failure whose re-emit arrives before the
 * hold is armed wiggles the SAME bubble in place (un-holding it) instead of
 * flashing (destroy at clear → re-append on re-emit) - the Inc 8 fix - and
 * if a mid-op full re-render detached the held element in between, the
 * wiggle re-attaches the SAME element (identity preserved). The hold arms
 * when the re-emission is ruled out: (i) the op's response is a NON-2xx
 * rejection, or (ii) the op settles (clearInflightGuard) - a 2xx acceptance
 * of a streaming run op does NOT arm (the relay can still fail later; the
 * settle arms); a sibling switch arms itself (no op follows). No-op when
 * there is no record.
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
 * Render-on-open (plan 0147): if `conversationId` has a recorded
 * run-failure, (re-)append its bubble (registered, kind `record`), mark the
 * record viewed (the user is opening it — unseen-dot semantics: the
 * sidebar error status clears), and refresh the sidebar. The record is
 * KEPT (the error persists across navigation and re-renders on each open).
 * No-op when there is no record.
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
 * Register an EXISTING element as a clearable transient surface for
 * `conversationId` — the escape hatch for surfaces the framework does not
 * build itself: the validation panel (openValidation) and the in-flight
 * guard bubble (showInflightGuard). A leftover registered surface is swept
 * at the next op start (clearTransientSurfaces); unregistered elements are
 * never swept (identity-based clearing, decision 5). No-op without a
 * conversation id.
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
 * Unregister a surface element from a conversation's registry (by
 * identity).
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
 * Ensure the in-flight guard bubble is showing for `convId` (the at-most-one
 * invariant lives on `JD.state.guardBubbleFor`).
 * @param {string} convId — the conversation the guarded generation belongs to.
 */
function showInflightGuard(convId) {
	const existing = messagesDiv.querySelector(".inflight-guard-bubble");
	if (existing && JD.state.guardBubbleFor === convId) return;
	if (existing) existing.remove();

	// Registered under the guarded conversation (kind `transient-error`), so
	// a leftover guard bubble is swept by clearTransientSurfaces at the next
	// op start if clearInflightGuard never ran.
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
	// Event-based grace (issue B), event (ii): the op has SETTLED, so no
	// re-emission is coming from it - arm the hold expiry clocks for this
	// conversation's still-held surfaces (CLEAR_GRACE_MS to fade). This is
	// the arm that covers a 2xx-accepted streaming run op: if its relay
	// failed late, the re-emit already wiggled the held surface (un-holding
	// it) by now; if the retry SUCCEEDED, the surfaces held at this op's
	// start expire now. Surfaces already armed by the NON-2xx-response
	// event keep their one-shot clock; a wiggled (un-held) surface is never
	// armed. The guard bubble's own clock, if any, is released below by
	// unregisterSurface.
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
