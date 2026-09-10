/// <reference path="./global.d.ts" />

/**
 * Branching operations: branchMessage, forkConversation, navigateBranch.
 *
 * This module uses a local `branching` flag to debounce rapid branch operations.
 * It is NOT stored in the shared state because it is a transient debounce flag,
 * not persistent application state.
 *
 * navigateBranch additionally persists the navigated dense bvcv durably via
 * PUT /conversations/:id/view, debounced by VIEW_FLUSH_DELAY_MS. Edit ops
 * remain the AUTHORITATIVE sync (their responses + the GET re-fetch
 * wholesale-replace bvcv): each edit op cancels any pending flush and
 * invalidates in-flight ones the moment it sets JD.state.isSending.value =
 * true, so a stale navigation write never races an edit op.
 */

/**
 * Debounce flag for branching operations.
 * Local to this module — not shared state.
 */
let branching = false;

/**
 * Debounce window (ms) for persisting navigation via
 * PUT /conversations/:id/view.
 */
const VIEW_FLUSH_DELAY_MS = 500;

/** Pending view-flush timer id; null when no flush is scheduled. */
/** @type {number | null} */
let viewFlushTimer = null;

/**
 * Monotonic epoch, bumped by cancelViewFlush / invalidateViewFlush. A flush
 * in flight compares the epoch it captured at schedule time against the
 * current one when its response lands: if it changed, an edit op (or a
 * conversation switch) intervened and its authoritative sync owns bvcv — the
 * stale echo is discarded.
 */
let viewFlushEpoch = 0;

/**
 * Set the current conversation ID.
 * @param {string} id
 */
function setConversationId(id) {
	const el = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (el) el.value = id;
}

/**
 * Branch from a message, creating a new variant.
 * @param {string} messageId
 */
async function branchMessage(messageId) {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	const messageEl = /** @type {HTMLElement | null} */ (
		document.querySelector(`[data-msg-id="${messageId}"]`)
	);
	const branchBtn = messageEl?.querySelector(".branch-action");

	if (!convIdInput.value || !messageId || JD.state.isSending.value || branching)
		return;

	branching = true;
	JD.state.isSending.value = true;
	// An authoritative edit op is beginning — drop any pending navigation flush
	// and invalidate any in-flight one so it can't race this op's sync.
	cancelViewFlush();

	if (branchBtn) {
		/** @type {HTMLButtonElement} */ (branchBtn).disabled = true;
		/** @type {HTMLButtonElement} */ (branchBtn).innerText = "Branching...";
	}

	const branchFn = () => branchMessage(messageId);

	try {
		const response = await fetch(
			api(`/conversations/${convIdInput.value}/branch`),
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					message_id: messageId,
					// Dense pre-op bvcv map (dense in, dense out).
					branch_viewed_child_variant: JD.state.bvcv,
				}),
			},
		);

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			// Handle SQLite lock errors specifically.
			if (errMsg.includes("database is locked")) {
				showError(
					messageId,
					"Database is busy. Please wait a moment and try again.",
					branchFn,
				);
			} else {
				showError(messageId, `Failed to branch message:\n${errMsg}`, branchFn);
			}
			return;
		}

		hideError(messageId);
		const data = await response.json();

		// Wholesale-replace bvcv from the post-op response.
		JD.state.bvcv = data.branch_viewed_child_variant;

		// Primary sync rule: full re-fetch + rebuild from the authoritative GET.
		await syncConversation(convIdInput.value);
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		showError(messageId, `Failed to branch message:\n${errText}`, branchFn);
	} finally {
		JD.state.isSending.value = false;
		branching = false;
		if (branchBtn) {
			/** @type {HTMLButtonElement} */ (branchBtn).disabled = false;
			/** @type {HTMLButtonElement} */ (branchBtn).innerText = "Branch";
		}
	}
}

/**
 * Fork a conversation from a message, creating a new conversation.
 * @param {string} messageId
 */
async function forkConversation(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value || !messageId || JD.state.isSending.value) return;

	JD.state.isSending.value = true;
	// An authoritative edit op is beginning — drop any pending navigation flush
	// and invalidate any in-flight one so it can't race this op's sync.
	cancelViewFlush();

	const _messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
	const retryFn = () => forkConversation(messageId);

	try {
		const response = await fetch(
			api(`/conversations/${convIdInput.value}/fork`),
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					forking_point_id: messageId,
					// Dense pre-op bvcv map (dense in, dense out).
					branch_viewed_child_variant: JD.state.bvcv,
				}),
			},
		);

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			console.error("forkConversation failed:", errMsg);
			showError(messageId, `Failed to fork conversation:\n${errMsg}`, retryFn);
			return;
		}

		hideError(messageId);

		const data = await response.json();

		// Wholesale-replace bvcv with the new conversation's dense map.
		JD.state.bvcv = data.branch_viewed_child_variant;

		// Switch to the new conversation id and full re-fetch + rebuild.
		// showConversation updates the header/sidebar UI and delegates the
		// authoritative re-fetch to syncConversation.
		await showConversation(data.id, "");

		// A new conversation was just created — refresh the sidebar list so
		// the fork shows up without a manual page reload.
		window.fetchConversations();
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		console.error(err);
		showError(messageId, `Failed to fork conversation:\n${errText}`, retryFn);
	} finally {
		JD.state.isSending.value = false;
	}
}

/**
 * Cancel any pending view flush and invalidate any in-flight one.
 *
 * Call this the moment an AUTHORITATIVE sync begins (an edit op sets
 * JD.state.isSending.value = true) or on a conversation switch (show /
 * create): the pending flush is dropped, and any flush already in flight finds
 * its captured epoch stale when its response lands, so it discards its echo
 * rather than wholesale-replacing bvcv.
 */
function cancelViewFlush() {
	if (viewFlushTimer !== null) {
		clearTimeout(viewFlushTimer);
		viewFlushTimer = null;
	}
	// Bump the epoch so any in-flight flush's echo is discarded on arrival.
	viewFlushEpoch++;
}

/**
 * Schedule a debounced persist of the CURRENT dense bvcv via
 * PUT /conversations/:id/view.
 *
 * The conversation id is captured AT SCHEDULE TIME (not at flush time) so a
 * conversation switch cannot redirect a pending write to a different
 * conversation. Last navigation wins: rescheduling within the debounce window
 * resets the timer, and the flush always PUTs the bvcv as it is when it fires.
 */
function scheduleViewFlush() {
	const convIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdEl?.value ?? "";
	// No conversation open → nothing to persist (and none to redirect to).
	if (!convId) return;

	// Debounce: collapse rapid navigations into a single trailing flush.
	if (viewFlushTimer !== null) clearTimeout(viewFlushTimer);
	const epoch = viewFlushEpoch;
	viewFlushTimer = setTimeout(() => {
		viewFlushTimer = null;
		flushView(convId, epoch);
	}, VIEW_FLUSH_DELAY_MS);
}

/**
 * Persist the current dense bvcv via PUT /conversations/:id/view.
 * @param {string} convId — conversation id captured at schedule time.
 * @param {number} epoch — flush epoch captured at schedule time.
 */
async function flushView(convId, epoch) {
	try {
		const response = await fetch(api(`/conversations/${convId}/view`), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				// Dense current map (dense in, dense out).
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

		// An edit op or conversation switch intervened: its authoritative sync
		// owns bvcv, so discard this stale navigation's result entirely.
		if (epoch !== viewFlushEpoch) return;

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			// Never swallow: surface the raw error, keep the local navigation
			// applied, and leave a retry available (the next navigation
			// reschedules a fresh flush of the current map).
			appendError(
				`Failed to persist branch navigation (HTTP ${response.status}):\n${errMsg}`,
			);
			return;
		}

		const data =
			/** @type {{ status: string, branch_viewed_child_variant: JDBvcv }} */ (
				await response.json()
			);
		// Wholesale-replace bvcv from the echoed dense map (never merge).
		JD.state.bvcv = data.branch_viewed_child_variant;
	} catch (err) {
		if (epoch !== viewFlushEpoch) return;
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to persist branch navigation:\n${errText}`);
	}
}

/**
 * Navigate to a sibling branch by index offset.
 * @param {string} messageId — the message to navigate from
 * @param {number} direction — -1 for previous, 1 for next
 */
function navigateBranch(messageId, direction) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (
		!convIdInput?.value ||
		!messageId ||
		JD.state.isSending.value ||
		branching
	)
		return;

	const msg = JD.state.messageById[messageId];
	if (!msg || !msg.parent_id) return;

	const siblings = [];
	for (const m of Object.values(JD.state.messageById)) {
		if (m.parent_id === msg.parent_id) {
			siblings.push(m);
		}
	}
	siblings.sort((a, b) => a.variant - b.variant);
	if (siblings.length < 2) return;

	const currentIndex = siblings.findIndex((m) => m.id === messageId);
	const newIdx = (currentIndex + direction + siblings.length) % siblings.length;
	const newSibling = siblings[newIdx];

	// Frontend-owned navigation (switch_sibling analog): record the
	// newly-viewed sibling in bvcv locally. The durable persist (the view
	// endpoint) is scheduled below, debounced; edit ops remain the
	// authoritative sync and cancel any pending flush.
	JD.state.bvcv[msg.parent_id] = newSibling.variant;

	// Walk up from the newly-viewed sibling to root, keeping [id, variant]
	// pairs (never discard the variant).
	/** @type {Array<[string, number]>} */
	const newPath = [];
	let currentId = newSibling.id;
	while (currentId) {
		const m = JD.state.messageById[currentId];
		if (!m) break;
		newPath.unshift([currentId, m.variant]);
		if (!m.parent_id) break;
		currentId = m.parent_id;
	}

	// Ensure childrenByParent is up-to-date before extending the path.
	buildTree();

	// Extend the path to include all descendants along this branch.
	const fullPath = extendToLeaf(newPath);

	// Update activePath with extended path.
	JD.state.activePath.length = 0;
	JD.state.activePath.push(...fullPath);

	// Log state after navigation
	console.log("[navigateBranch] new activePath:", JD.state.activePath);
	console.log(
		"[navigateBranch] messageById keys:",
		Object.keys(JD.state.messageById),
	);

	// Re-render.
	renderTree();

	// Persist the navigated view durably (debounced; last write wins).
	scheduleViewFlush();
}

window.setConversationId = setConversationId;
window.branchMessage = branchMessage;
window.forkConversation = forkConversation;
window.navigateBranch = navigateBranch;
// Exposed so edit ops and conversation switches (in other modules) can cancel
// a pending navigation flush the moment they begin an authoritative sync.
window.cancelViewFlush = cancelViewFlush;
