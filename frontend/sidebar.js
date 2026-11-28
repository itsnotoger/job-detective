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
// menu is open at a time; it closes on outside mousedown, Escape, and scroll
// (a fixed menu would desync from its anchor as the list scrolls). The
// anchor's click stops propagation (no row-select); every item closes the
// menu before running its action.

/**
 * One JD menu item.
 * @property {string} label — the item's text.
 * @property {string} [className] — extra class (e.g. the Inc 2 danger item).
 * @property {() => void} onclick — runs after the menu is closed.
 */
/** @typedef {{ label: string, className?: string, onclick: () => void }} JDMenuItem */

/**
 * The one open JD menu at a time: its element and its anchor button.
 * @type {{ el: HTMLElement, anchor: HTMLElement } | null}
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
	jdMenu = { el, anchor };

	// Position: right-aligned to the anchor's right edge, below it — or
	// anchored upward when the clipping ancestor's visible bottom would clip
	// a downward menu (rows near the end of a scrolled list).
	const anchorRect = anchor.getBoundingClientRect();
	const clip = jdMenuClipRect(anchor);
	const gap = 4;
	const down = anchorRect.bottom + gap + el.offsetHeight <= clip.bottom;
	el.style.top = down
		? `${anchorRect.bottom + gap}px`
		: `${Math.max(clip.top + 4, anchorRect.top - gap - el.offsetHeight)}px`;
	el.style.left = `${Math.max(
		clip.left + 4,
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
 * Any scroll (capture) closes the menu: the fixed-position menu does not
 * follow its anchor as the list scrolls.
 */
function onJdMenuScroll() {
	closeJdMenu();
}

/**
 * The visible rect of `anchor`'s nearest overflow-clipping ancestor — the
 * element whose visible bottom would clip the menu — the viewport when no
 * ancestor clips (the sidebar list scrolls inside `#sidebar`, overflow-y
 * auto).
 * @param {HTMLElement} anchor
 * @returns {{ left: number, top: number, right: number, bottom: number }}
 */
function jdMenuClipRect(anchor) {
	/** @type {HTMLElement | null} */
	let el = anchor.parentElement;
	while (el) {
		const oy = getComputedStyle(el).overflowY;
		if (oy === "auto" || oy === "scroll" || oy === "hidden") {
			const r = el.getBoundingClientRect();
			return { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
		}
		el = el.parentElement;
	}
	return {
		left: 0,
		top: 0,
		right: window.innerWidth,
		bottom: window.innerHeight,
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
		const response = await fetch(api(`/conversations/${convId}`), {
			method: "DELETE",
		});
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
			// drop the draft (it would point at a nonexistent row).
			if (renamingConv && renamingConv.convId === convId) {
				renamingConv = null;
				renamingWantsFocus = false;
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
// The inline input replaces the row's title span. The in-progress draft
// lives here (not in the input), because renderConversationList rebuilds
// every row on ANY re-render (a sync, a generation ending) — the draft must
// survive that, or a re-render mid-edit would silently drop the typed text.

/**
 * The in-progress rename: the row being edited and the input's current text.
 * @type {{ convId: string, draft: string } | null}
 */
let renamingConv = null;

/**
 * Set when a re-render should re-focus the rename input (entering the edit,
 * or an error re-render) — cleared after the render that focuses, so an
 * unrelated re-render does not steal focus.
 */
let renamingWantsFocus = false;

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
	renderConversationList();
}

/**
 * Cancel the in-progress rename (Esc / blur): revert without a request,
 * clear any pending error, re-render. Idempotent (a blur that follows an
 * Enter-save finds nothing to cancel).
 */
function cancelRename() {
	if (!renamingConv) return;
	renamingConv = null;
	renamingWantsFocus = false;
	if (renameError) renameError = null;
	renderConversationList();
}

/**
 * Save the rename (Enter): trim, and a blank-after-trim reverts WITHOUT a
 * request (D4). On success the list entry's title is patched in place and
 * the list re-renders — NO re-sort (D3: a rename is metadata-only, the row
 * must not jiggle). On failure the raw details are shown under the row and
 * the edit stays open.
 * @param {string} convId
 * @param {HTMLInputElement} input
 */
async function saveRename(convId, input) {
	if (renamePending) return;
	// Sync the draft from the live input: if the error path re-renders while
	// the edit stays open, the re-created input must restore what was typed.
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
		const response = await fetch(api(`/conversations/${convId}`), {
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
			renamingConv = null;
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		renameError = {
			convId,
			message: `PATCH /conversations/${convId} failed: ${msg}`,
		};
	} finally {
		renamePending = false;
		renamingWantsFocus = renamingConv !== null;
		renderConversationList();
	}
}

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
	listEl.innerHTML = "";
	for (const conv of convs) {
		const li = document.createElement("li");
		const title = conv.title?.trim() ? conv.title : "Untitled";
		const renaming =
			renamingConv !== null && renamingConv.convId === conv.id
				? renamingConv
				: null;

		const row1 = document.createElement("div");
		row1.className = "conv-row1";

		if (renaming) {
			// Inline rename (D4): the input replaces the title span; the
			// draft survives re-renders (see the rename-state note).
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
			input.onblur = () => cancelRename();
			row1.appendChild(input);
			if (renamingWantsFocus) {
				renamingWantsFocus = false;
				input.focus();
			}
		} else {
			const titleSpan = document.createElement("span");
			titleSpan.className = "conv-title";
			titleSpan.textContent = title;
			row1.appendChild(titleSpan);
		}

		// Spinner from isConversationGenerating (immediate on send, survives reload).
		const isGenerating = window.isConversationGenerating(conv.id);
		const status = document.createElement("span");
		if (isGenerating) {
			status.className = "conv-status conv-status-spinner";
		} else if (conv.unseen) {
			status.className = "conv-status conv-status-dot";
		} else {
			status.className = "conv-status";
		}
		row1.appendChild(status);

		const actions = document.createElement("div");
		actions.className = "conv-actions";
		if (isGenerating) {
			const stopBtn = document.createElement("button");
			stopBtn.type = "button";
			stopBtn.className = "conv-stop";
			stopBtn.innerText = "Stop";
			stopBtn.title = `Stop this conversation's generation`;
			stopBtn.onclick = (e) => {
				e.stopPropagation();
				window.stopGeneration(conv.id);
			};
			actions.appendChild(stopBtn);
		}
		// The ⋮ (D1): ALWAYS VISIBLE, at the very right of the bar (after the
		// Stop slot); its click must not select the row.
		const menuBtn = document.createElement("button");
		menuBtn.type = "button";
		menuBtn.className = "conv-menu-btn";
		menuBtn.innerText = "⋮";
		menuBtn.title = "Conversation actions";
		menuBtn.onclick = (e) => {
			e.stopPropagation();
			openJdMenu(menuBtn, conversationMenuItems(conv));
		};
		actions.appendChild(menuBtn);
		row1.appendChild(actions);

		li.appendChild(row1);

		// A rename / delete failure: the raw details under the row (error
		// policy — never swallowed, never a generic message).
		if (renameError && renameError.convId === conv.id) {
			const errLine = document.createElement("div");
			errLine.className = "conv-rename-error";
			errLine.textContent = renameError.message;
			li.appendChild(errLine);
		}
		if (deleteError && deleteError.convId === conv.id) {
			const errLine = document.createElement("div");
			errLine.className = "conv-delete-error";
			errLine.textContent = deleteError.message;
			li.appendChild(errLine);
		}

		if (conv.kind === "insight") {
			const tag = document.createElement("span");
			tag.className = "conv-kind-tag";
			tag.innerText = "insight";
			li.appendChild(tag);
		}
		li.title = title;
		li.dataset.convId = conv.id;
		li.onclick = () => {
			if (onConversationSelected) {
				onConversationSelected(conv.id, conv.model_id || "");
			}
		};
		if (convIdInput && String(conv.id) === convIdInput.value) {
			li.classList.add("active");
		}
		listEl.appendChild(li);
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
		const response = await fetch(api("/conversations"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(errMsg)}</li>`;
			console.error("fetchConversations failed:", errMsg);
			return;
		}
		const data = await response.json();
		if (!Array.isArray(data)) {
			const bad = JSON.stringify(data).slice(0, 300);
			listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: expected an array, got ${escapeHtml(bad)}</li>`;
			console.error("fetchConversations: non-array response:", bad);
			return;
		}
		// Full list in shared state — the Insights view filters it on kind.
		// A fresh list is a natural reset point for stale rename/delete
		// errors.
		renameError = null;
		deleteError = null;
		JD.state.conversations = data;
		renderConversationList();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(msg)}</li>`;
		console.error("fetchConversations failed:", err);
	}
}

window.toggleSidebar = toggleSidebar;
window.fetchConversations = fetchConversations;
window.renderConversationList = renderConversationList;
window.patchConversationListEntry = patchConversationListEntry;
window.refetchConversationsIfClosed = refetchConversationsIfClosed;
