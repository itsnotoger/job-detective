/// <reference path="./global.d.ts" />

/**
 * Conversation management: show, send, delete.
 */

/**
 * Update the read-only conversation-model display (the `#conversation-model`
 * element in the conversation header). Distinct from the top-bar DEFAULT model
 * selector: this is the model the open conversation actually answers with.
 * Shows the model name when known, else the raw id, else nothing.
 * @param {string} modelId
 */
function updateConversationModelDisplay(modelId) {
	const el = document.getElementById("conversation-model");
	if (!el) return;
	if (!modelId || modelId.trim() === "") {
		el.innerText = "";
		el.title = "";
		return;
	}
	const m = JD.state.models.find((x) => x.id === modelId);
	const label = m ? m.name : modelId;
	el.innerText = `Model: ${label}`;
	el.title = modelId;
}

/**
 * Show a conversation by ID.
 * @param {string} conversationId
 * @param {string} modelId
 */
async function showConversation(conversationId, modelId) {
	const s = JD.state;
	if (s.isFetchingConversation.value) return;
	s.isFetchingConversation.value = true;

	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	const modelIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-model-id")
	);
	const headerInfo = /** @type {HTMLElement | null} */ (
		document.getElementById("header-info")
	);

	convIdInput.value = conversationId;
	// The open conversation's OWN model (from the sidebar list) — stored in the
	// cross-module channel and shown read-only in the header. The top-bar
	// DEFAULT selector is deliberately NOT touched: an open conversation keeps
	// its own model, locked at creation (backend chat.rs:109 / forking.rs:143).
	if (modelId?.trim()) {
		modelIdInput.value = modelId;
	} else {
		modelIdInput.value = "";
	}
	updateConversationModelDisplay(modelId);

	// Selecting a conversation returns to the conversation view.
	switchView("conversation");

	// Update active state in sidebar
	for (const li of document.querySelectorAll("#sidebar-list li")) {
		li.classList.remove("active");
	}
	const activeItem = document.querySelector(
		`#sidebar-list li[data-conv-id="${conversationId}"]`,
	);
	if (activeItem) {
		activeItem.classList.add("active");
	}

	// Load conversation history
	clearMessages();
	if (headerInfo) {
		headerInfo.innerText = `Conversation: ${conversationId.slice(0, 8)}`;
	}

	try {
		// Seed bvcv + rebuild the tree from the authoritative GET.
		await syncConversation(conversationId);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Error loading conversation:\n${msg}`);
		console.error("showConversation failed:", err);
	} finally {
		s.isFetchingConversation.value = false;
	}
}

/**
 * Primary sync rule: rebuild the whole conversation state from a fresh
 * GET /conversations/:id — messages + selected_path_variants + bvcv all come
 * from that one authoritative response. Wholesale-replaces bvcv (never
 * merges, never defaults a missing key), rebuilds activePath as [id, variant]
 * pairs (keeping the variant), rebuilds messageById, then re-renders.
 *
 * Called on load (showConversation) and after every edit op (chat, branch,
 * fork, edit, delete).
 * @param {string} conversationId
 * @returns {Promise<boolean>} true on success, false if the GET failed
 */
async function syncConversation(conversationId) {
	const response = await fetch(window.api(`/conversations/${conversationId}`));
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response);
		appendError(`Failed to sync conversation:\n${errMsg}`);
		console.error("syncConversation failed:", errMsg);
		return false;
	}
	const data = await response.json();

	// Wholesale-replace the dense bvcv map from the authoritative response.
	JD.state.bvcv = data.branch_viewed_child_variant;

	// Authoritative model for this conversation (from the fresh GET). Kept in
	// the cross-module channel and shown read-only in the header.
	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	if (modelIdInput) modelIdInput.value = data.model_id ?? "";
	updateConversationModelDisplay(data.model_id ?? "");

	// Rebuild activePath from selected_path_variants, KEEPING the variant
	// (root → leaf [id, variant] pairs — never discard the variant).
	JD.state.activePath.length = 0;
	if (Array.isArray(data.selected_path_variants)) {
		for (const pair of data.selected_path_variants) {
			JD.state.activePath.push([pair[0], pair[1]]);
		}
	}

	// Wholesale-rebuild messageById.
	for (const key of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[key];
	}
	if (data.messages && Array.isArray(data.messages)) {
		for (const msgRow of data.messages) {
			JD.state.messageById[msgRow.id || ""] = {
				id: msgRow.id || "",
				role: msgRow.role,
				content: msgRow.content,
				variant: msgRow.variant || 1,
				parent_id: msgRow.parent_message_id || null,
			};
		}
	}

	// Build the tree from all messages, then render the active path.
	buildTree();
	if (JD.state.activePath.length > 0) {
		renderTree();
	} else if (data.messages && data.messages.length > 0) {
		appendError("This conversation has no messages on the active path.");
	}
	return true;
}

/**
 * Send a message to the current conversation.
 * @param {string} text
 * @returns {Promise<boolean>} true on success, false on failure
 */
async function sendMessage(text) {
	/** @type {State} */
	const s = JD.state;

	if (!text || typeof text !== "string") {
		appendError("Cannot send: message text is empty or invalid.");
		return false;
	}

	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const modelSelect = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	const headerInfo = /** @type {HTMLElement | null} */ (
		document.getElementById("header-info")
	);
	const messageInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("message-input")
	);

	if (s.isSending.value) {
		appendError("Already sending a message — please wait.");
		return false;
	}

	// Guard against missing DOM element (should never happen in practice).
	if (!convIdInput) {
		appendError("Internal error: missing conversation ID input element.");
		return false;
	}

	const conversationId = convIdInput.value;

	s.isSending.value = true;

	try {
		const url = window.api("/");
		// parent_id: last message on active path (its id), or null for new
		// conversations.
		const parentId =
			JD.state.activePath.length > 0
				? JD.state.activePath[JD.state.activePath.length - 1][0]
				: null;
		const response = await fetch(url, {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				message: text,
				conversation_id: conversationId || null,
				model_id: /** @type {string} */ (modelSelect?.value ?? ""),
				parent_id: parentId,
				// Dense pre-op bvcv map (dense in, dense out).
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			if (messageInput) messageInput.value = text;
			appendError(`Failed to send message:\n${errMsg}`);
			console.error("sendMessage failed:", errMsg);
			return false;
		}

		const data = await response.json();

		// Validate response has expected fields — fail loudly if not.
		if (!data.conversation_id || !data.user_message_id || !data.reply) {
			const badResp = JSON.stringify(data).slice(0, 300);
			console.error("sendMessage: unexpected response format:", badResp);
			appendError(`Chat endpoint returned unexpected format:\n${badResp}`);
			return false;
		}

		// Wholesale-replace the dense bvcv map from the post-op response.
		JD.state.bvcv = data.branch_viewed_child_variant;

		// Switch to (or stay on) the authoritative conversation id.
		convIdInput.value = data.conversation_id;
		const modelIdInput = /** @type {HTMLInputElement} */ (
			document.getElementById("current-model-id")
		);
		modelIdInput.value = data.model_id;

		if (!conversationId) {
			if (headerInfo) headerInfo.innerText = "New Conversation";
			// Refresh sidebar: a new conversation was just created.
			window.fetchConversations();
		} else {
			if (headerInfo)
				headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0, 8)}`;
		}

		// Primary sync rule: full re-fetch + rebuild from the authoritative GET.
		await syncConversation(data.conversation_id);

		return true;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		if (messageInput) messageInput.value = text;
		appendError(`Error connecting to backend:\n${msg}`);
		console.error("sendMessage failed:", err);
		return false;
	} finally {
		s.isSending.value = false;
	}
}

/**
 * Delete a message from the current conversation.
 * @param {string} messageId
 */
async function deleteMessage(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	if (!confirm("Delete this message?")) return;

	// Default delete mode deletes only the target (delete_sibling_set: false).
	// Expose the sibling-set option as a simple confirm when the target has
	// siblings (its parent has more than one child).
	let deleteSiblingSet = false;
	const target = JD.state.messageById[messageId];
	if (target?.parent_id) {
		const siblings = JD.state.childrenByParent.get(target.parent_id);
		if (siblings && siblings.length > 1) {
			deleteSiblingSet = confirm(
				"This message has sibling branches. Delete the whole sibling set?",
			);
		}
	}

	try {
		const response = await fetch(
			window.api(`/conversations/${convIdInput.value}/messages/${messageId}`),
			{
				method: "DELETE",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					branch_viewed_child_variant: JD.state.bvcv,
					delete_sibling_set: deleteSiblingSet,
				}),
			},
		);
		if (response.ok) {
			// Wholesale-replace bvcv from the post-op response.
			const data = await response.json();
			JD.state.bvcv = data.branch_viewed_child_variant;
			// Primary sync rule: full re-fetch + rebuild.
			await syncConversation(convIdInput.value);
		} else {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to delete message: ${errText}`);
	}
}

/**
 * Edit a user message: prompt for new text, persist it with a real PUT,
 * then full re-fetch + rebuild.
 * @param {string} messageId
 */
async function editMessage(messageId) {
	const msg = JD.state.messageById[messageId];
	if (!msg || msg.role !== "user") return;

	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	const newText = prompt("Edit your message:", msg.content);
	if (newText === null || newText.trim() === "") return;

	try {
		const response = await fetch(
			window.api(`/conversations/${convIdInput.value}/messages/${messageId}`),
			{
				method: "PUT",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					content: newText.trim(),
					branch_viewed_child_variant: JD.state.bvcv,
				}),
			},
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to edit message:\n${errMsg}`);
			return;
		}
		// Wholesale-replace bvcv from the post-op response.
		const data = await response.json();
		JD.state.bvcv = data.branch_viewed_child_variant;
		// Primary sync rule: full re-fetch + rebuild.
		await syncConversation(convIdInput.value);
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to edit message: ${errText}`);
	}
}

window.showConversation = showConversation;
window.syncConversation = syncConversation;
window.sendMessage = sendMessage;
window.deleteMessage = deleteMessage;
window.editMessage = editMessage;
window.updateConversationModelDisplay = updateConversationModelDisplay;
