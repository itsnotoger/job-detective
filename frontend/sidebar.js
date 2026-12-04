/// <reference path="./global.d.ts" />
/**
 * Sidebar management: toggle visibility, fetch and render the conversation
 * list, the per-row ⋮ menu (the app's first menu — plan-0054 D2), and its
 * Rename (D4, the inline input) and Delete (Inc 2) entries.
 */

const { sidebarVisible } = JD.state;

/**
 * @param {string} str
 * @returns {string}
 */
function escapeHtml(str) {
	const div = document.createElement("div");
	div.appendChild(document.createTextNode(str));
	return div.innerHTML;
}

function toggleSidebar() {
	const sidebar = /** @type {HTMLElement | null} */ (
		document.getElementById("sidebar")
	);
	sidebarVisible.value = !sidebarVisible.value;
	if (sidebar) {
		sidebar.style.display = sidebarVisible.value ? "" : "none";
	}
}

/** @type {((convId: string, modelId: string) => void) | null} */
let onConversationSelected = null;

/**
 * @param {((convId: string, modelId: string) => void) | null} fn
 */
function setOnConversationSelected(fn) {
	onConversationSelected = fn;
}
window.setOnConversationSelected = setOnConversationSelected;

// --- The JD menu (plan-0054 D2) ---------------------------------------------
// The app's first menu, and the convention future menus reuse (the Inc 2
// Delete entry, later menus): one fixed-position dropdown appended to
// <body>, anchored to its button — right-aligned to the anchor's right edge,
// below it by default, anchored UPWARD when the clipping ancestor's visible
// bottom would clip it (rows near the end of a scrolled list). At most ONE
// menu is open at a time; it closes on outside mousedown, Escape, a click
// on its own ⋮ again (the standard menu toggle), and a scroll of ITS OWN
// clipping ancestor (the scroll container the anchor lives in — a fixed menu
// would desync from its anchor as THAT container scrolls; scroll of any other
// element, e.g. the chat, must not close it). The anchor's click stops
// propagation (no row-select); every item closes the menu before running its
// action.
//
// Transient-UI liveness - the convention this file's re-renders must honor:
// the active transient UI is (a) an open JD menu and (b) an in-progress
// inline rename edit. A re-render of the sidebar list for ANY reason (a
// generation poll, a sync, a delete) must keep them alive: the menu element
// lives in <body>, outside every re-rendered subtree, and its anchor ⋮
// button survives keyed re-renders (the row keeps it) - the render's
// re-point is a no-op re-assignment in the ordinary case and closes the menu
// when its row is deleted. The rename input is created once, on edit entry,
// and a mid-rename row is SKIPPED by the keyed reconciliation (the row owns
// its own DOM until save/cancel) - the typed text, the selection, and the
// focus all live on the one input, so a re-render can drop none of them, and
// the entry focus uses focus({preventScroll:true}) (a bare focus() would let
// the browser natively scroll the focused element into view, snapping the
// sidebar). And a sidebar scroll that scrolls the edit's row OUT of the
// visible viewport closes the edit (onRenameScroll) with the SAME
// eager-save-on-close semantics as a blur - scrolling away is a close, not a
// cancel; a chat/document scroll must not close it (the menu's clip-ancestor
// scoping, mirrored).

/**
 * One JD menu item.
 * @property {string} label — the item's text.
 * @property {string} [className] — extra class (e.g. the Inc 2 danger item).
 * @property {() => void} onclick — runs after the menu is closed.
 */
/** @typedef {{ label: string, className?: string, onclick: () => void }} JDMenuItem */

/**
 * The one open JD menu at a time: its element, its anchor button, the
 * anchor's clipping scroll container (null when the viewport clips), and the
 * conversation row the anchor lives in (null for non-row menus) — the latter
 * two let renderConversationList re-point the anchor / keep the menu alive.
 * @type {{ el: HTMLElement, anchor: HTMLElement, clipEl: HTMLElement | null, anchorConvId: string | null } | null}
 */
let jdMenu = null;

/**
 * Close the open JD menu (no-op when none is open).
 */
function closeJdMenu() {
	if (!jdMenu) return;
	jdMenu.el.remove();
	document.removeEventListener("mousedown", onJdMenuOutsideClick);
	document.removeEventListener("keydown", onJdMenuKeydown);
	window.removeEventListener("scroll", onJdMenuScroll, true);
	jdMenu = null;
}

/**
 * Open a JD menu anchored to `anchor` with entries `items`, closing any menu
 * already open (at most one at a time). See the convention note above for
 * the positioning and close-handling rules.
 * @param {HTMLElement} anchor — the button the menu anchors to.
 * @param {Array<JDMenuItem>} items — the menu entries, in order.
 */
function openJdMenu(anchor, items) {
	closeJdMenu();
	const el = document.createElement("div");
	el.className = "jd-menu";
	el.setAttribute("role", "menu");
	for (const item of items) {
		const btn = document.createElement("button");
		btn.type = "button";
		btn.className = item.className
			? `jd-menu-item ${item.className}`
			: "jd-menu-item";
		btn.setAttribute("role", "menuitem");
		btn.innerText = item.label;
		btn.onclick = (e) => {
			e.stopPropagation();
			closeJdMenu();
			item.onclick();
		};
		el.appendChild(btn);
	}
	document.body.appendChild(el);
	const clip = jdMenuClip(anchor);
	jdMenu = {
		el,
		anchor,
		clipEl: clip.el,
		anchorConvId: anchorConvIdOf(anchor),
	};

	// Position: right-aligned to the anchor's right edge, below it (top =
	// the anchor's bottom + a small gap) — or anchored upward when the
	// clipping ancestor's visible bottom would clip a downward menu (rows
	// near the end of a scrolled list).
	const anchorRect = anchor.getBoundingClientRect();
	const gap = 4;
	const down = anchorRect.bottom + gap + el.offsetHeight <= clip.rect.bottom;
	el.style.top = down
		? `${anchorRect.bottom + gap}px`
		: `${Math.max(clip.rect.top + 4, anchorRect.top - gap - el.offsetHeight)}px`;
	el.style.left = `${Math.max(
		clip.rect.left + 4,
		anchorRect.right - el.offsetWidth,
	)}px`;

	document.addEventListener("mousedown", onJdMenuOutsideClick);
	document.addEventListener("keydown", onJdMenuKeydown);
	window.addEventListener("scroll", onJdMenuScroll, true);
}

/**
 * The outside-click close: a mousedown landing on neither the menu nor its
 * anchor closes it (a press on the anchor is a toggle — the anchor's own
 * handler runs on click).
 * @param {MouseEvent} e
 */
function onJdMenuOutsideClick(e) {
	if (!jdMenu) return;
	// Duck-typed contains: the event target is a Node in the browser and in
	// the happy-dom test harness alike, but the bare `Node` global is not
	// part of the classic-script closure's assumptions.
	const t = /** @type {{ contains?: (n: unknown) => boolean } | null} */ (
		e.target
	);
	if (
		t &&
		typeof t.contains === "function" &&
		(jdMenu.el.contains(/** @type {Node} */ (t)) ||
			jdMenu.anchor.contains(/** @type {Node} */ (t)))
	)
		return;
	closeJdMenu();
}

/** Escape closes the open menu. @param {KeyboardEvent} e */
function onJdMenuKeydown(e) {
	if (e.key === "Escape") closeJdMenu();
}

/**
 * Only a scroll of the menu's OWN clipping ancestor (the scroll container
 * the anchor lives in) closes it: the fixed menu would desync from its
 * anchor as THAT container scrolls. Scroll of any other element — the chat,
 * the document — is unrelated and must not close the menu (transient-UI
 * liveness).
 * @param {Event} e
 */
function onJdMenuScroll(e) {
	if (!jdMenu) return;
	const t = /** @type {EventTarget | null} */ (e.target);
	if (jdMenu.clipEl !== null) {
		if (t === jdMenu.clipEl) closeJdMenu();
		return;
	}
	// Viewport clip: a document-level scroll is the only one that desyncs.
	if (t === document || t === document.documentElement) closeJdMenu();
}

/**
 * The conversation row the anchor ⋮ button lives in (null for a non-row
 * menu) - renderConversationList re-points jdMenu.anchor at the row's
 * (surviving) button for this row, closing the menu if the row is gone.
 * @param {HTMLElement} anchor
 * @returns {string | null}
 */
function anchorConvIdOf(anchor) {
	const li = anchor.closest("li");
	return li ? (li.dataset.convId ?? null) : null;
}

/**
 * The nearest overflow-SCROLLING ancestor of `anchor` (overflow-y
 * auto/scroll) — the element whose scrolling would desync the fixed menu
 * from its anchor — and its visible rect; the viewport when no ancestor
 * scrolls (the sidebar list scrolls inside `#sidebar`, overflow-y auto).
 * overflow:hidden ancestors are skipped: they do not scroll, and a
 * fixed-position menu on <body> is not clipped by them (the row's
 * text-overflow ellipsis is one such).
 * @param {HTMLElement} anchor
 * @returns {{ el: HTMLElement | null, rect: { left: number, top: number, right: number, bottom: number } }}
 */
function jdMenuClip(anchor) {
	/** @type {HTMLElement | null} */
	let el = anchor.parentElement;
	while (el) {
		const oy = getComputedStyle(el).overflowY;
		if (oy === "auto" || oy === "scroll") {
			const r = el.getBoundingClientRect();
			return {
				el,
				rect: { left: r.left, top: r.top, right: r.right, bottom: r.bottom },
			};
		}
		el = el.parentElement;
	}
	return {
		el: null,
		rect: {
			left: 0,
			top: 0,
			right: window.innerWidth,
			bottom: window.innerHeight,
		},
	};
}

window.openJdMenu = openJdMenu;
window.closeJdMenu = closeJdMenu;

/**
 * The ⋮ menu's entries for a conversation row (plan-0054 Inc 1 + Inc 2:
 * Rename, then Delete — danger via the className hook, styled in shell.css).
 * @param {JDConversationListItem} conv
 * @returns {Array<JDMenuItem>}
 */
function conversationMenuItems(conv) {
	return [
		{
			label: "Rename",
			onclick: () => enterRename(conv.id, conv.title ?? ""),
		},
		{
			label: "Delete",
			className: "danger",
			onclick: () => deleteConversation(conv.id, conv.title ?? ""),
		},
	];
}

// --- Delete (plan-0054 Inc 2) ---------------------------------------------------
// The menu's Delete entry (danger): confirm() FIRST (the deleteMessage
// precedent, conversation.js), then DELETE /conversations/:id. A failure —
// including the 409 while a generation is in flight (D5: no auto-stop; the
// row's Stop button is the explicit escape path) — surfaces the raw details
// as a line under the row (the rename-error convention) and the row REMAINS
// (no list mutation). A success on the OPEN conversation returns to the
// no-conversation state — the same path the New-Chat button uses
// (resetConversationState + switchView("conversation")) — then refetches the
// list; a non-open delete just refetches.

/**
 * The last delete failure, shown as a red line under the row (raw details per
 * the project error policy — never swallowed). Cleared by a new delete
 * attempt on the row and by a list re-fetch.
 * @type {{ convId: string, message: string } | null}
 */
let deleteError = null;

/**
 * The menu's Delete entry: confirm() (the deleteMessage precedent) then
 * DELETE /conversations/:id.
 * @param {string} convId
 * @param {string} title — the row's stored title, named in the prompt.
 */
async function deleteConversation(convId, title) {
	const display = title.trim() ? title : "Untitled";
	if (!confirm(`Delete conversation "${display}"?`)) return;
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const isOpen = convIdInput !== null && convIdInput.value === convId;
	// While the DELETE is in flight, gate the open conversation's send and
	// cancel its pending navigation flush (the deleteMessage precedent) — a
	// send landing mid-delete would write into a conversation about to
	// vanish. A non-open target needs no gate (its send is not reachable
	// from here).
	if (isOpen) beginAuthoritativeOp(convId, false);
	// A fresh attempt replaces any stale error line for the row.
	deleteError = null;
	try {
		const response = await jdFetch(api(`/conversations/${convId}`), {
			method: "DELETE",
		});
		// Event-based grace (issue B), event (a): the op's first backend
		// response arrived (any status) - arm the hold expiry clocks.
		armHoldExpiry(convId);
		if (!response.ok) {
			// The row REMAINS (no list mutation): the raw details name the
			// cause — a 409's details say a generation is still active (stop
			// it via the row's Stop button, then delete again).
			const details = await extractErrorMessage(response);
			deleteError = {
				convId,
				message: `DELETE /conversations/${convId} failed (HTTP ${response.status}): ${details}`,
			};
		} else {
			// The row vanishes on the refetch: if its rename edit is open,
			// drop the draft (it would point at a nonexistent row) and its
			// scroll-close listener.
			if (renamingConv && renamingConv.convId === convId) {
				renamingConv = null;
				renamingWantsFocus = false;
				window.removeEventListener("scroll", onRenameScroll, true);
			}
			if (isOpen) {
				// The open conversation is gone: the no-conversation state —
				// the same path the New-Chat button uses, deliberately minus
				// its pending-kind clear: deleting X must not discard a
				// pending kind for the NEXT conversation.
				resetConversationState();
				switchView("conversation");
			}
			window.fetchConversations();
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		deleteError = {
			convId,
			message: `DELETE /conversations/${convId} failed: ${msg}`,
		};
	} finally {
		if (isOpen) {
			delete JD.state.inflightOps[convId];
			clearInflightGuard(convId);
			setSendEnabled(JD.state.models.length > 0);
		}
		renderConversationList();
	}
}

// --- Rename (plan-0054 D4) ----------------------------------------------------
// The inline input replaces the row's title span. It is created once, on
// entry, and kept for the edit's lifetime: renderConversationList's keyed
// reconciliation skips a mid-rename row (the row owns its DOM), so the input
// - and its typed text, selection, and focus - survive any re-render.
// renamingConv.draft is the pre-fill for that creation (the stored title)
// plus a live mirror (the oninput/saveRename sync).

/**
 * The in-progress rename: the row being edited and the input's current text.
 * @type {{ convId: string, draft: string } | null}
 */
let renamingConv = null;

/**
 * Set on edit entry: the render that CREATES the rename input focuses it
 * (selecting the pre-filled text when renamingSelectOnFocus is also set).
 * Cleared by that creation, so a later render never steals focus (a
 * mid-rename row is skipped anyway - the input is created exactly once per
 * edit).
 */
let renamingWantsFocus = false;

/**
 * Select the pre-filled text when the rename input is created on entry (the
 * standard inline-edit behavior). Cleared by the creation's focus, so a
 * later focus never re-selects (the input is created exactly once per edit;
 * a mid-rename row is skipped by the keyed render, so a later focus is
 * always a user click into the same, already-created input).
 */
let renamingSelectOnFocus = false;

/**
 * Guard against a double Enter while the PATCH is in flight.
 */
let renamePending = false;

/**
 * The last rename failure, shown as a red line under the row (raw details
 * per the project error policy — never swallowed). Cleared on the next
 * rename entry, a successful save, or a list re-fetch.
 * @type {{ convId: string, message: string } | null}
 */
let renameError = null;

/**
 * Enter the inline rename on `convId`'s row, pre-filled with the current
 * stored title (NOT the "Untitled" display fallback — that is not the
 * title).
 * @param {string} convId
 * @param {string} currentTitle — the row's stored title.
 */
function enterRename(convId, currentTitle) {
	if (renameError && renameError.convId === convId) renameError = null;
	renamingConv = { convId, draft: currentTitle };
	renamingWantsFocus = true;
	renamingSelectOnFocus = true;
	// A sidebar scroll that hides the edit's row closes it (eager-save) —
	// attached for the edit's lifetime (removed on every close path; the same
	// function ref dedupes a re-enter while an edit is already open).
	window.addEventListener("scroll", onRenameScroll, true);
	renderConversationList();
}

/**
 * Cancel the in-progress rename (Esc, or a no-op/blank close): revert
 * without a request, clear any pending error, re-render. Idempotent (a blur
 * that follows an Enter-save finds nothing to cancel).
 */
function cancelRename() {
	if (!renamingConv) return;
	renamingConv = null;
	renamingWantsFocus = false;
	renamingSelectOnFocus = false;
	if (renameError) renameError = null;
	window.removeEventListener("scroll", onRenameScroll, true);
	renderConversationList();
}

/**
 * The rename's close-on-blur path (eager-save): a trimmed value that DIFFERS
 * from the stored title is PATCHed; one equal to it (or blank after trim)
 * closes WITHOUT a request (a no-op edit is not a save). A failed PATCH
 * keeps the edit open (raw details under the row) but does not re-steal
 * focus - the user already moved away.
 * @param {string} convId
 * @param {HTMLInputElement} input
 */
function saveRenameOnBlur(convId, input) {
	if (!renamingConv || renamingConv.convId !== convId) return;
	renamingWantsFocus = false; // a real blur: the user moved away
	const trimmed = input.value.trim();
	if (trimmed === "") {
		cancelRename(); // blank → revert, no request
		return;
	}
	const entry = JD.state.conversations.find((c) => c.id === convId);
	if (trimmed === (entry?.title ?? "").trim()) {
		cancelRename(); // unchanged → close, no request
		return;
	}
	saveRename(convId, input);
}

/**
 * While a rename edit is active, a scroll of the sidebar (the edit's own clip
 * ancestor) that leaves the input's row FULLY OUT of the sidebar's visible
 * viewport closes the edit — scrolling away is a close, and it uses the SAME
 * eager-save-on-close semantics as a blur (saveRenameOnBlur: changed → one
 * PATCH; unchanged/blank → close, no request). A scroll of any OTHER element
 * (the chat, the document) must not close the edit — only the sidebar's own
 * scroll desyncs it, mirroring the menu's onJdMenuScroll clip-ancestor
 * scoping. The listener is attached for the edit's lifetime (see
 * enterRename/cancelRename/saveRename) and guards on renamingConv.
 * @param {Event} e
 */
function onRenameScroll(e) {
	if (!renamingConv) return;
	const t = /** @type {EventTarget | null} */ (e.target);
	const listEl = /** @type {HTMLElement | null} */ (
		document.getElementById("sidebar-list")
	);
	const input = listEl
		? /** @type {HTMLInputElement | null} */ (
				listEl.querySelector(".conv-title-input")
			)
		: null;
	if (!input) return;
	const clip = jdMenuClip(input);
	// Only the edit's OWN clip ancestor scrolling counts (the sidebar); a
	// chat/document scroll is unrelated and must not close the edit.
	if (clip.el !== null) {
		if (t !== clip.el) return;
	} else if (t !== document && t !== document.documentElement) {
		return;
	}
	const row = input.closest("li");
	if (!row) return;
	const rowRect = row.getBoundingClientRect();
	// Fully out of the visible rect (a partially-visible row stays open — the
	// user can still see and reach the input).
	const out =
		rowRect.bottom <= clip.rect.top || rowRect.top >= clip.rect.bottom;
	if (out) saveRenameOnBlur(renamingConv.convId, input);
}

/**
 * Save the rename (Enter): trim, and a blank-after-trim reverts WITHOUT a
 * request (D4). On success the list entry's title is patched in place and
 * the list re-renders — NO re-sort (D3: a rename is metadata-only, the row
 * must not jiggle). On failure the raw details are shown under the row (the
 * render loop syncs the line onto the skipped row) and the edit stays open,
 * with its input untouched (still focused - the user is there to retry).
 * @param {string} convId
 * @param {HTMLInputElement} input
 */
async function saveRename(convId, input) {
	if (renamePending) return;
	// Sync the draft from the live input (a mirror of the oninput sync; the
	// keyed row keeps the input itself, so nothing is lost across a
	// re-render).
	if (renamingConv && renamingConv.convId === convId) {
		renamingConv.draft = input.value;
	}
	const trimmed = input.value.trim();
	if (!trimmed) {
		cancelRename();
		return;
	}
	renamePending = true;
	renameError = null;
	try {
		const response = await jdFetch(api(`/conversations/${convId}`), {
			method: "PATCH",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ title: trimmed }),
		});
		if (!response.ok) {
			const details = await extractErrorMessage(response);
			// Keep the edit open: the user can correct and Enter again.
			renameError = {
				convId,
				message: `PATCH /conversations/${convId} failed (HTTP ${response.status}): ${details}`,
			};
		} else {
			const entry = JD.state.conversations.find((c) => c.id === convId);
			if (entry) entry.title = trimmed;
			// Close ONLY this conversation's edit: if the user moved to
			// another row's edit while this PATCH was in flight, renamingConv
			// now owns THAT edit — nulling it here would silently destroy an
			// unrelated in-progress edit (and lose its draft). The title patch
			// above is still correct (it targets convId's own state entry).
			if (renamingConv?.convId === convId) {
				renamingConv = null;
				renamingSelectOnFocus = false;
			}
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		renameError = {
			convId,
			message: `PATCH /conversations/${convId} failed: ${msg}`,
		};
	} finally {
		renamePending = false;
		// A successful save (or a blank revert) closed the edit — drop the
		// scroll-close listener. A failed save keeps the edit open (and the
		// listener) so the user can correct and retry. `!renamingConv` (not an
		// ownership check): it fires exactly when the edit is closed (null),
		// and the success path above nulls only an edit this save owns — so a
		// race never removes another edit's listener.
		if (!renamingConv)
			window.removeEventListener("scroll", onRenameScroll, true);
		renderConversationList();
	}
}

/**
 * Build the bare row skeleton for `conv` (plan-0156 inc 2): the one stable
 * node per conversation the keyed reconciliation reuses. No data and no
 * handlers - syncConversationRow assigns all of them.
 * @param {JDConversationListItem} conv
 * @returns {HTMLElement}
 */
function buildConversationRow(conv) {
	const li = document.createElement("li");
	const row1 = document.createElement("div");
	row1.className = "conv-row1";
	const titleSpan = document.createElement("span");
	titleSpan.className = "conv-title";
	const status = document.createElement("span");
	status.className = "conv-status";
	const actions = document.createElement("div");
	actions.className = "conv-actions";
	// The ⋮ (D1): ALWAYS VISIBLE, at the very right of the bar (after the
	// Stop slot); its click must not select the row.
	const menuBtn = document.createElement("button");
	menuBtn.type = "button";
	menuBtn.className = "conv-menu-btn";
	menuBtn.innerText = "⋮";
	menuBtn.title = "Conversation actions";
	actions.appendChild(menuBtn);
	row1.appendChild(titleSpan);
	row1.appendChild(status);
	row1.appendChild(actions);
	li.appendChild(row1);
	li.dataset.convId = conv.id;
	return li;
}

/**
 * Create the inline rename input for `conv`'s row (D4), pre-filled with the
 * edit's draft. Created exactly once per edit: the keyed render SKIPS a
 * mid-rename row, so this input lives for the edit's lifetime.
 * @param {JDConversationListItem} conv
 * @param {{ convId: string, draft: string }} renaming - the edit this row owns.
 * @returns {HTMLInputElement}
 */
function createRenameInput(conv, renaming) {
	const input = document.createElement("input");
	input.type = "text";
	input.className = "conv-title-input";
	input.value = renaming.draft;
	input.onclick = (e) => e.stopPropagation();
	input.oninput = () => {
		renaming.draft = input.value;
	};
	input.onkeydown = (e) => {
		if (e.key === "Enter") {
			e.preventDefault();
			saveRename(conv.id, input);
		} else if (e.key === "Escape") {
			e.stopPropagation();
			cancelRename();
		}
	};
	// Close-on-blur = eager-save (the user's decision for this fix
	// round): changed → PATCH, unchanged/blank → close without a
	// request. See saveRenameOnBlur.
	input.onblur = () => saveRenameOnBlur(conv.id, input);
	return input;
}

/**
 * Keep one of the row's error lines in place: set its text when present,
 * create it (before the kind tag, matching the build order) when it appears,
 * remove it when it goes away (error policy - raw details, never swallowed,
 * never a generic message).
 * @param {HTMLElement} li - the row.
 * @param {string} cls - the line's class (conv-rename-error / conv-delete-error).
 * @param {string | null} text - the raw details, or null for none.
 */
function syncErrorLine(li, cls, text) {
	const line = /** @type {HTMLElement | null} */ (li.querySelector(`.${cls}`));
	if (line) {
		if (text !== null) line.textContent = text;
		else line.remove();
		return;
	}
	if (text === null) return;
	const errLine = document.createElement("div");
	errLine.className = cls;
	errLine.textContent = text;
	const tag = /** @type {HTMLElement | null} */ (
		li.querySelector(".conv-kind-tag")
	);
	if (tag) li.insertBefore(errLine, tag);
	else li.appendChild(errLine);
}

/**
 * Update one keyed row IN PLACE for `conv` (plan-0156 inc 2): the title (or
 * the rename input), the .conv-status variant (and its error tooltip), the
 * .conv-stop presence, the kind tag, the tooltip, the .active class, and the
 * row/menu handlers (the error lines sync in the render loop, so a skipped
 * mid-rename row gets them too). The row's node is never replaced - that is
 * what keeps the spinner animating and the hover alive.
 * @param {HTMLElement} li - the row (already in the DOM).
 * @param {JDConversationListItem} conv
 * @param {{ convId: string, draft: string } | null} renaming - the edit this row owns, if any.
 * @param {HTMLInputElement | null} convIdInput - the open-conversation input.
 */
function syncConversationRow(li, conv, renaming, convIdInput) {
	const title = conv.title?.trim() ? conv.title : "Untitled";
	const row1 = /** @type {HTMLElement | null} */ (
		li.querySelector(".conv-row1")
	);
	if (row1) {
		if (renaming) {
			// Inline rename (D4): the input replaces the title span. Created
			// here, on the FIRST render of the edit (the row is already
			// attached - focusing a detached input is a no-op even in real
			// browsers); a later render skips this whole row instead.
			const input = /** @type {HTMLInputElement | null} */ (
				row1.querySelector(".conv-title-input")
			);
			if (!input) {
				const titleSpan = /** @type {HTMLElement | null} */ (
					row1.querySelector(".conv-title")
				);
				if (titleSpan) titleSpan.remove();
				const fresh = createRenameInput(conv, renaming);
				row1.prepend(fresh);
				// Entry focus (renamingWantsFocus is set by enterRename).
				// preventScroll: a bare focus() would let the browser
				// natively scroll the focused element into view, snapping
				// the sidebar.
				if (renamingWantsFocus) {
					renamingWantsFocus = false;
					fresh.focus({ preventScroll: true });
					if (renamingSelectOnFocus) {
						fresh.select();
						renamingSelectOnFocus = false;
					}
				}
			}
		} else {
			// Out of rename mode (save/cancel): back to the title span.
			const input = /** @type {HTMLElement | null} */ (
				row1.querySelector(".conv-title-input")
			);
			if (input) input.remove();
			let titleSpan = /** @type {HTMLElement | null} */ (
				row1.querySelector(".conv-title")
			);
			if (!titleSpan) {
				titleSpan = document.createElement("span");
				titleSpan.className = "conv-title";
				row1.prepend(titleSpan);
			}
			titleSpan.textContent = title;
		}

		// Spinner from isConversationGenerating (immediate on send, survives
		// reload). Precedence: spinner > error (U11 recorded, live-only,
		// only while the conversation is not yet VIEWED - unseen-dot
		// semantics) > dot > empty.
		const isGenerating = window.isConversationGenerating(conv.id);
		const recordedError = JD.state.conversationErrors[conv.id];
		const status = /** @type {HTMLElement | null} */ (
			row1.querySelector(".conv-status")
		);
		if (status) {
			if (isGenerating) {
				status.className = "conv-status conv-status-spinner";
			} else if (recordedError && !recordedError.viewed) {
				status.className = "conv-status conv-status-error";
				// The raw error text as a tooltip (no generic fallback).
				status.title = recordedError.text;
			} else if (conv.unseen) {
				status.className = "conv-status conv-status-dot";
			} else {
				status.className = "conv-status";
			}
			// The tooltip belongs to the error variant ONLY - a row that
			// leaves it must not keep a stale one.
			if (!(recordedError && !recordedError.viewed))
				status.removeAttribute("title");
		}

		const actions = /** @type {HTMLElement | null} */ (
			row1.querySelector(".conv-actions")
		);
		if (actions) {
			const menuBtn = /** @type {HTMLButtonElement | null} */ (
				actions.querySelector(".conv-menu-btn")
			);
			const stopBtn = /** @type {HTMLElement | null} */ (
				actions.querySelector(".conv-stop")
			);
			if (isGenerating && !stopBtn) {
				const fresh = document.createElement("button");
				fresh.type = "button";
				fresh.className = "conv-stop";
				fresh.innerText = "Stop";
				fresh.title = `Stop this conversation's generation`;
				fresh.onclick = (e) => {
					e.stopPropagation();
					window.stopGeneration(conv.id);
				};
				if (menuBtn) actions.insertBefore(fresh, menuBtn);
				else actions.appendChild(fresh);
			} else if (!isGenerating && stopBtn) {
				stopBtn.remove();
			}
			if (menuBtn) {
				// Reassigned on every sync (the conv the closure reads is the
				// one this sync was given). Toggle: clicking the OPEN menu's
				// own ⋮ again closes it (standard menu behavior); another
				// row's ⋮ closes this one and opens its own (one menu at a
				// time).
				menuBtn.onclick = (e) => {
					e.stopPropagation();
					if (jdMenu && jdMenu.anchor === menuBtn) {
						closeJdMenu();
						return;
					}
					openJdMenu(menuBtn, conversationMenuItems(conv));
				};
			}
		}
	}

	// The kind tag (insight rows), kept in place like everything else.
	const tag = /** @type {HTMLElement | null} */ (
		li.querySelector(".conv-kind-tag")
	);
	if (conv.kind === "insight" && !tag) {
		const fresh = document.createElement("span");
		fresh.className = "conv-kind-tag";
		fresh.innerText = "insight";
		li.appendChild(fresh);
	} else if (conv.kind !== "insight" && tag) {
		tag.remove();
	}
	li.title = title;
	li.onclick = () => {
		if (onConversationSelected) {
			onConversationSelected(conv.id, conv.model_id || "");
		}
	};
	li.classList.toggle(
		"active",
		convIdInput !== null && String(conv.id) === convIdInput.value,
	);
}

/**
 * Render the sidebar conversation list with KEYED reconciliation (plan-0156
 * inc 2): index the existing rows by data-conv-id, reuse or create one node
 * per conversation in sort order (appendChild is a MOVE, not a rebuild),
 * update each row in place, and remove the rows whose conversation is gone.
 * A mid-rename row (its row holds the .conv-title-input) is SKIPPED - the
 * row owns its title area until save/cancel; the only touches are the
 * placement, the in-place error-line sync (a failed save must still show its
 * line), and the .active class (selection must still track).
 */
function renderConversationList() {
	const listEl = /** @type {HTMLDivElement | null} */ (
		document.getElementById("sidebar-list")
	);
	if (!listEl) return;
	const convs = JD.state.conversations;
	if (!Array.isArray(convs) || convs.length === 0) {
		listEl.innerHTML = '<li class="empty">No conversations yet</li>';
		return;
	}
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const present = /** @type {Set<string>} */ (
		new Set(convs.map((c) => String(c.id)))
	);
	// Index the existing rows by key; drop the rows whose conversation is
	// gone (the empty/error branches are the only other writers of this
	// element, and they carry no data-conv-id rows).
	/** @type {Map<string, HTMLElement>} */
	const rows = new Map();
	for (const child of [...listEl.children]) {
		const el = /** @type {HTMLElement} */ (child);
		const id = el.dataset.convId;
		if (id !== undefined && present.has(id)) rows.set(id, el);
		else el.remove();
	}
	// Place the rows in sort order as we go. A row ALREADY in its position
	// is left alone (a no-op appendChild is still a DOM move - an unrelated
	// re-render must touch no row it did not change). A freshly built row is
	// not in the list yet and must be placed; a row already in the list is
	// moved only when it is out of position (previousElementSibling differs
	// from the row we just placed).
	/** @type {Element | null} */
	let expectedPrev = null;
	for (const conv of convs) {
		const id = String(conv.id);
		const renaming =
			renamingConv !== null && renamingConv.convId === conv.id
				? renamingConv
				: null;
		const existing = /** @type {HTMLElement | null} */ (rows.get(id) ?? null);
		// A mid-rename row is skipped (it owns its title area) - it is still
		// PLACED (moved iff out of sort order), and its error lines and
		// selection state still sync in place below.
		const skip =
			renaming !== null &&
			existing !== null &&
			existing.querySelector(".conv-title-input") !== null;
		const li = skip
			? /** @type {HTMLElement} */ (existing)
			: existing !== null
				? existing
				: buildConversationRow(conv);
		if (
			li.parentNode !== listEl ||
			li.previousElementSibling !== expectedPrev
		) {
			listEl.appendChild(li);
		}
		expectedPrev = li;
		// The transient error lines sync in place for EVERY row - including a
		// skipped (mid-rename) row, whose failed save must still show its raw
		// details under the open edit.
		syncErrorLine(
			li,
			"conv-rename-error",
			renameError && renameError.convId === id ? renameError.message : null,
		);
		syncErrorLine(
			li,
			"conv-delete-error",
			deleteError && deleteError.convId === id ? deleteError.message : null,
		);
		if (skip) {
			// The edit owns the title area; the row's selection state still
			// tracks (selecting another row must not leave a stale .active).
			li.classList.toggle(
				"active",
				convIdInput !== null && String(conv.id) === convIdInput.value,
			);
			continue;
		}
		syncConversationRow(li, conv, renaming, convIdInput);
	}
	// Transient-UI liveness: re-point the open menu's anchor at the row's
	// (surviving) button. With keyed rows the anchor survives ordinary
	// re-renders - the re-point is a no-op re-assignment in the ordinary
	// case, and closes the menu when its row was deleted.
	if (jdMenu && jdMenu.anchorConvId !== null) {
		const newAnchor = /** @type {HTMLElement | null} */ (
			listEl.querySelector(
				`li[data-conv-id="${jdMenu.anchorConvId}"] .conv-menu-btn`,
			)
		);
		if (newAnchor) {
			jdMenu.anchor = newAnchor;
		} else {
			closeJdMenu();
		}
	}
}

/**
 * @param {string} convId
 * @param {number} lastSeenRevision — the sync response's `last_seen_revision`
 * @param {string} updatedAt — the sync response's `updated_at`
 * @param {boolean} unseen — the re-derived conversation-level flag (any node
 *   unseen?), from the sync response's per-node `unseen`
 */
function patchConversationListEntry(
	convId,
	lastSeenRevision,
	updatedAt,
	unseen,
) {
	const convs = JD.state.conversations;
	if (!Array.isArray(convs)) return;
	const entry = convs.find((c) => c.id === convId);
	if (!entry) return;
	entry.unseen = unseen;
	entry.last_seen_revision = lastSeenRevision;
	entry.updated_at = updatedAt;
	convs.sort((a, b) =>
		a.updated_at < b.updated_at ? 1 : a.updated_at > b.updated_at ? -1 : 0,
	);
	renderConversationList();
}

/**
 * @param {string} endedConvId
 */
function refetchConversationsIfClosed(endedConvId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput && convIdInput.value === endedConvId) return;
	window.fetchConversations();
}

async function fetchConversations() {
	const listEl = /** @type {HTMLDivElement | null} */ (
		document.getElementById("sidebar-list")
	);
	if (!listEl) return;
	try {
		const response = await jdFetch(api("/conversations"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(errMsg)}</li>`;
			recordRequestFailure(
				"GET /conversations",
				`HTTP ${response.status}`,
				errMsg,
				false,
			);
			return;
		}
		let data;
		try {
			data = await response.json();
		} catch (err) {
			const msg = err instanceof Error ? err.message : String(err);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: malformed JSON: ${escapeHtml(msg)}</li>`;
			recordRequestFailure(
				"GET /conversations",
				"non-JSON response",
				err,
				false,
			);
			return;
		}
		if (!Array.isArray(data)) {
			const bad = JSON.stringify(data).slice(0, 300);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: expected an array, got ${escapeHtml(bad)}</li>`;
			recordRequestFailure(
				"GET /conversations",
				"non-array response",
				bad,
				false,
			);
			return;
		}
		recordRequestSuccess("GET /conversations");
		// Full list in shared state — the Insights view filters it on kind.
		// A fresh list is a natural reset point for stale rename/delete
		// errors.
		renameError = null;
		deleteError = null;
		// The edited row may have vanished from the list (deleted elsewhere):
		// the in-progress edit then dangles (its scroll-close listener stays
		// attached but inert) — clear it (and its listener) so a later render
		// doesn't resurrect a dead edit or capture a stale input. The conv id
		// is captured in a const so the closure below stays narrowed (TS won't
		// narrow a `let` across the arrow function boundary).
		const editingId = renamingConv?.convId;
		if (editingId !== undefined && !data.some((c) => c.id === editingId)) {
			renamingConv = null;
			renamingWantsFocus = false;
			renamingSelectOnFocus = false;
			window.removeEventListener("scroll", onRenameScroll, true);
		}
		JD.state.conversations = data;
		renderConversationList();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(msg)}</li>`;
		// Silent count: the dominant case of this catch is the fetch-throw
		// (network down), where the browser already logged the stackable
		// `GET <url> net::ERR_*` line at the fetch site; our line would break
		// its stack. The raw detail still surfaces in the list element above,
		// and the recovery line carries the count.
		recordRequestFailure("GET /conversations", "network error", err, true);
	}
}

window.toggleSidebar = toggleSidebar;
window.fetchConversations = fetchConversations;
window.renderConversationList = renderConversationList;
window.patchConversationListEntry = patchConversationListEntry;
window.refetchConversationsIfClosed = refetchConversationsIfClosed;
