/// <reference path="./global.d.ts" />

/**
 * Branching operations: branchMessage, forkConversation, navigateBranch.
 *
 * This module uses a local `branching` flag to debounce rapid branch operations.
 * It is NOT stored in the shared state because it is a transient debounce flag,
 * not persistent application state.
 */

/**
 * Debounce flag for branching operations.
 * Local to this module — not shared state.
 */
let branching = false;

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
	const branchBtn = messageEl?.querySelector(".branch-btn-toolbar");

	if (!convIdInput.value || !messageId || JD.state.isSending.value || branching)
		return;

	branching = true;
	JD.state.isSending.value = true;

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
				body: JSON.stringify({ message_id: messageId }),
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

		// Add new assistant message to local state.
		JD.state.messageById[data.assistant_message_id] = {
			id: data.assistant_message_id,
			role: "assistant",
			content: data.reply,
			variant: data.variant,
			parent_id: data.parent_message_id,
		};

		// Update activePath from the response's selected_path_variants.
		if (Array.isArray(data.selected_path_variants)) {
			JD.state.activePath.length = 0;
			const _pairs = data.selected_path_variants.map(
				/** @type {(pair: [string, number]) => string} */
				(pair) => pair[0],
			);
			JD.state.activePath.push(..._pairs);
		} else {
			// Fallback: replace target with new message on path.
			const targetIdx = JD.state.activePath.indexOf(messageId);
			if (targetIdx >= 0) {
				const prefix = JD.state.activePath.slice(0, targetIdx);
				JD.state.activePath.length = 0;
				JD.state.activePath.push(...prefix, data.assistant_message_id);
			} else {
				JD.state.activePath.push(data.assistant_message_id);
			}
		}

		// Rebuild tree before any code reads childrenByParent.
		buildTree();

		// Log state before appending new message
		console.log(
			"[branchMessage] activePath after update:",
			JD.state.activePath,
		);
		console.log(
			"[branchMessage] messageById keys:",
			Object.keys(JD.state.messageById),
		);

		// Render the new message.
		appendMessage(
			"assistant",
			data.reply,
			data.assistant_message_id,
			data.variant,
			JD.state.activePath.length - 1,
			true,
			countBranches(data.assistant_message_id),
		);

		// Log state after appending but before renderTree
		console.log(
			"[branchMessage] before renderTree activePath:",
			JD.state.activePath,
		);

		// Re-render.
		renderTree();
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showError(messageId, `Failed to branch message:\n${msg}`, branchFn);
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

	const _messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
	const retryFn = () => forkConversation(messageId);

	try {
		const response = await fetch(
			api(`/conversations/${convIdInput.value}/fork`),
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({ forking_point_id: messageId }),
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

		// Update the hidden input with the new conversation ID.
		convIdInput.value = data.id;

		// Clear local message state.
		for (const key in JD.state.messageById) {
			delete JD.state.messageById[key];
		}
		JD.state.activePath.length = 0;

		// Navigate to the new conversation.
		await showConversation(data.id, "");
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		console.error(err);
		showError(messageId, `Failed to fork conversation:\n${msg}`, retryFn);
	} finally {
		JD.state.isSending.value = false;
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

	// Walk up from target to root to build new path.
	const newPath = [];
	let currentId = newSibling.id;
	while (currentId) {
		newPath.unshift(currentId);
		const m = JD.state.messageById[currentId];
		if (!m || !m.parent_id) break;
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
}

window.setConversationId = setConversationId;
window.branchMessage = branchMessage;
window.forkConversation = forkConversation;
window.navigateBranch = navigateBranch;
