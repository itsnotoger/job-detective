/// <reference path="./global.d.ts" />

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

/**
 * @property {string} label — the item's text.
 * @property {string} [className] — extra class (e.g. the Inc 2 danger item).
 * @property {() => void} onclick — runs after the menu is closed.
 */
/** @typedef {{ label: string, className?: string, onclick: () => void }} JDMenuItem */

/**
 * @type {{ el: HTMLElement, anchor: HTMLElement, clipEl: HTMLElement | null, anchorConvId: string | null } | null}
 */
let jdMenu = null;

function closeJdMenu() {
	if (!jdMenu) return;
	jdMenu.el.remove();
	document.removeEventListener("mousedown", onJdMenuOutsideClick);
	document.removeEventListener("keydown", onJdMenuKeydown);
	window.removeEventListener("scroll", onJdMenuScroll, true);
	jdMenu = null;
}

/**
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
 * @param {MouseEvent} e
 */
function onJdMenuOutsideClick(e) {
	if (!jdMenu) return;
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

/** @param {KeyboardEvent} e */
function onJdMenuKeydown(e) {
	if (e.key === "Escape") closeJdMenu();
}

/**
 * @param {Event} e
 */
function onJdMenuScroll(e) {
	if (!jdMenu) return;
	const t = /** @type {EventTarget | null} */ (e.target);
	if (jdMenu.clipEl !== null) {
		if (t === jdMenu.clipEl) closeJdMenu();
		return;
	}
	if (t === document || t === document.documentElement) closeJdMenu();
}

/**
 * @param {HTMLElement} anchor
 * @returns {string | null}
 */
function anchorConvIdOf(anchor) {
	const li = anchor.closest("li");
	return li ? (li.dataset.convId ?? null) : null;
}

/**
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

/**
 * @type {{ convId: string, message: string } | null}
 */
let deleteError = null;

/**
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
	if (isOpen) beginAuthoritativeOp(convId, false);
	deleteError = null;
	try {
		const response = await jdFetch(api(`/conversations/${convId}`), {
			method: "DELETE",
		});
		armHoldExpiry(convId);
		if (!response.ok) {
			const details = await extractErrorMessage(response);
			deleteError = {
				convId,
				message: `DELETE /conversations/${convId} failed (HTTP ${response.status}): ${details}`,
			};
		} else {
			if (renamingConv && renamingConv.convId === convId) {
				renamingConv = null;
				renamingWantsFocus = false;
				window.removeEventListener("scroll", onRenameScroll, true);
			}
			if (isOpen) {
				// Delete deliberately does not clear JD.state.pendingConversationKind
				// (createNewConversation does): deleting a conversation must not
				// discard a pending kind for the next one.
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

/**
 * @type {{ convId: string, draft: string } | null}
 */
let renamingConv = null;

let renamingWantsFocus = false;

let renamingSelectOnFocus = false;

let renamePending = false;

/**
 * @type {{ convId: string, message: string } | null}
 */
let renameError = null;

/**
 * @param {string} convId
 * @param {string} currentTitle — the row's stored title.
 */
function enterRename(convId, currentTitle) {
	if (renameError && renameError.convId === convId) renameError = null;
	renamingConv = { convId, draft: currentTitle };
	renamingWantsFocus = true;
	renamingSelectOnFocus = true;
	window.addEventListener("scroll", onRenameScroll, true);
	renderConversationList();
}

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
	if (clip.el !== null) {
		if (t !== clip.el) return;
	} else if (t !== document && t !== document.documentElement) {
		return;
	}
	const row = input.closest("li");
	if (!row) return;
	const rowRect = row.getBoundingClientRect();
	const out =
		rowRect.bottom <= clip.rect.top || rowRect.top >= clip.rect.bottom;
	if (out) saveRenameOnBlur(renamingConv.convId, input);
}

/**
 * @param {string} convId
 * @param {HTMLInputElement} input
 */
async function saveRename(convId, input) {
	if (renamePending) return;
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
			renameError = {
				convId,
				message: `PATCH /conversations/${convId} failed (HTTP ${response.status}): ${details}`,
			};
		} else {
			const entry = JD.state.conversations.find((c) => c.id === convId);
			if (entry) entry.title = trimmed;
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
		if (!renamingConv)
			window.removeEventListener("scroll", onRenameScroll, true);
		renderConversationList();
	}
}

/**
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
	input.onblur = () => saveRenameOnBlur(conv.id, input);
	return input;
}

/**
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
				status.title = recordedError.text;
			} else if (conv.unseen) {
				status.className = "conv-status conv-status-dot";
			} else {
				status.className = "conv-status";
			}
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
	/** @type {Map<string, HTMLElement>} */
	const rows = new Map();
	for (const child of [...listEl.children]) {
		const el = /** @type {HTMLElement} */ (child);
		const id = el.dataset.convId;
		if (id !== undefined && present.has(id)) rows.set(id, el);
		else el.remove();
	}
	/** @type {Element | null} */
	let expectedPrev = null;
	for (const conv of convs) {
		const id = String(conv.id);
		const renaming =
			renamingConv !== null && renamingConv.convId === conv.id
				? renamingConv
				: null;
		const existing = /** @type {HTMLElement | null} */ (rows.get(id) ?? null);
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
			li.classList.toggle(
				"active",
				convIdInput !== null && String(conv.id) === convIdInput.value,
			);
			continue;
		}
		syncConversationRow(li, conv, renaming, convIdInput);
	}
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

/**
 * Fetch the conversation list. Resolves true only when the fetch SUCCEEDED
 * and the payload was a valid array; every failure path resolves false (the
 * error is still surfaced in the sidebar list). The first-run gate in app.js
 * consumes this boolean so a failed fetch cannot masquerade as an empty list.
 * @returns {Promise<boolean>}
 */
async function fetchConversations() {
	const listEl = /** @type {HTMLDivElement | null} */ (
		document.getElementById("sidebar-list")
	);
	if (!listEl) return false;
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
			return false;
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
			return false;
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
			return false;
		}
		recordRequestSuccess("GET /conversations");
		renameError = null;
		deleteError = null;
		const editingId = renamingConv?.convId;
		if (editingId !== undefined && !data.some((c) => c.id === editingId)) {
			renamingConv = null;
			renamingWantsFocus = false;
			renamingSelectOnFocus = false;
			window.removeEventListener("scroll", onRenameScroll, true);
		}
		JD.state.conversations = data;
		renderConversationList();
		return true;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		listEl.innerHTML = `<li class="empty" style="color:var(--jd-red)">Conversations: ${escapeHtml(msg)}</li>`;
		recordRequestFailure("GET /conversations", "network error", err, true);
		return false;
	}
}

window.toggleSidebar = toggleSidebar;
window.fetchConversations = fetchConversations;
window.renderConversationList = renderConversationList;
window.patchConversationListEntry = patchConversationListEntry;
window.refetchConversationsIfClosed = refetchConversationsIfClosed;
