/// <reference path="./global.d.ts" />

/**
 * DOM rendering: append messages, show/hide errors, clear.
 *
 * Critical invariant: `childrenByParent` must be current before calling
 * `appendMessage` — the caller must call `buildTree()` first.
 */

const messagesDiv = /** @type {HTMLDivElement} */ (
	document.getElementById("messages")
);

// Guard: if #messages is missing, skip rendering entirely.
if (!messagesDiv) {
	console.error("Missing #messages element — rendering disabled.");
	window.appendMessage = () => "";
	window.appendError = () => {};
	window.showError = () => {};
	window.hideError = () => {};
	window.clearMessages = () => {};
}

/**
 * Clear the messages container.
 */
function clearMessages() {
	messagesDiv.innerHTML = "";
}

/**
 * Append a message bubble to the messages container.
 * @param {string} role — 'user' | 'assistant'
 * @param {string} text — message content
 * @param {string} messageId — unique message ID
 * @param {number} variant — variant number (1-based)
 * @param {number} depth — rendering depth (for indentation)
 * @param {boolean} onPath — whether this message is on the active path
 */
function appendMessage(
	role,
	text,
	messageId,
	variant,
	depth = 0,
	onPath = false,
) {
	console.log(
		"[appendMessage] called for messageId:",
		messageId,
		"role:",
		role,
		"onPath:",
		onPath,
	);
	const messageEl = document.createElement("div");
	messageEl.className = `message ${role}`;
	messageEl.setAttribute("data-msg-id", messageId);
	messageEl.style.paddingLeft = `${depth * 24}px`;
	if (onPath) {
		messageEl.style.borderLeft = "3px solid #007bff";
	}

	const content = document.createElement("div");
	content.innerText = text;
	messageEl.appendChild(content);

	const v = variant || 1;
	const parentId = JD.state.messageById[messageId]?.parent_id;

	// Variant switcher + stale indicator for assistant messages.
	if (role === "assistant") {
		// Count distinct branch numbers among siblings with the same parent.
		// NOTE: childrenByParent must be current — caller must call buildTree() first.
		let totalBranches = 1;
		if (parentId) {
			const siblings = JD.state.childrenByParent.get(parentId);
			if (siblings) {
				totalBranches = siblings.length;
			}
		}
		const hasSiblings = totalBranches > 1;

		const branchBadge = document.createElement("span");
		branchBadge.className = "branch-badge";

		if (hasSiblings) {
			// "vN/M" format with left/right arrows.
			const leftArrow = document.createElement("span");
			leftArrow.className = "v-arrow";
			leftArrow.innerText = "◀";
			leftArrow.title = "Previous branch";
			leftArrow.onclick = (e) => {
				e.stopPropagation();
				navigateBranch(messageId, -1);
			};

			const vLabel = document.createElement("span");
			vLabel.className = "v-label";
			vLabel.innerText = `v${v}/${totalBranches}`;
			vLabel.title = `Branch ${v} of ${totalBranches}`;

			const rightArrow = document.createElement("span");
			rightArrow.className = "v-arrow";
			rightArrow.innerText = "▶";
			rightArrow.title = "Next branch";
			rightArrow.onclick = (e) => {
				e.stopPropagation();
				navigateBranch(messageId, 1);
			};

			branchBadge.appendChild(leftArrow);
			branchBadge.appendChild(vLabel);
			branchBadge.appendChild(rightArrow);
		} else {
			branchBadge.className += " v-label";
			branchBadge.innerText = `v${v}`;
			branchBadge.title = "Single branch";
		}
		messageEl.appendChild(branchBadge);

		// Stale-child indicator: the parent user message was edited after this
		// answer was written, so it was generated against the OLD text. Never
		// silently regenerated — nudge toward Branch (a new variant is fresh).
		const staleThreshold = parentId
			? JD.state.staleChildren[parentId]
			: undefined;
		if (staleThreshold !== undefined && v <= staleThreshold) {
			const stale = document.createElement("div");
			stale.className = "stale-indicator";

			const note = document.createElement("span");
			note.className = "stale-note";
			note.innerText = "This answer was written to the old text";
			stale.appendChild(note);

			const branchHereBtn = document.createElement("button");
			branchHereBtn.className = "stale-branch-btn";
			branchHereBtn.innerText = "Branch here";
			branchHereBtn.title =
				"Explore a fresh alternative written to the edited text";
			branchHereBtn.onclick = (e) => {
				e.stopPropagation();
				branchMessage(messageId);
			};
			stale.appendChild(branchHereBtn);

			messageEl.appendChild(stale);
		}
	}

	// One coherent on-hover action set for every message (Edit any, Branch
	// assistant, Fork any, Delete any).
	{
		const actions = document.createElement("div");
		actions.className = "msg-actions";

		const editBtn = document.createElement("button");
		editBtn.className = "msg-action-btn edit-action";
		editBtn.innerText = "Edit";
		editBtn.title = "Edit this message";
		editBtn.onclick = () => editMessage(messageId);
		actions.appendChild(editBtn);

		if (role === "assistant") {
			const branchBtn = document.createElement("button");
			branchBtn.className = "msg-action-btn branch-action";
			branchBtn.innerText = "Branch";
			branchBtn.title = "Explore an alternative here";
			branchBtn.onclick = () => branchMessage(messageId);
			actions.appendChild(branchBtn);
		}

		const forkBtn = document.createElement("button");
		forkBtn.className = "msg-action-btn fork-action";
		forkBtn.innerText = "Fork";
		forkBtn.title = "Clone the viewed path from here into a new conversation";
		forkBtn.onclick = () => forkConversation(messageId);
		actions.appendChild(forkBtn);

		const deleteBtn = document.createElement("button");
		deleteBtn.className = "msg-action-btn delete-action";
		deleteBtn.innerText = "Delete";
		deleteBtn.title = "Delete this message";
		deleteBtn.onclick = () => deleteMessage(messageId);
		actions.appendChild(deleteBtn);

		messageEl.appendChild(actions);
	}

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return messageId;
}

/**
 * Append an error message bubble to the messages container.
 * @param {string} text
 */
function appendError(text) {
	const messageEl = document.createElement("div");
	messageEl.className = "message assistant";
	messageEl.setAttribute("data-msg-id", "");

	const content = document.createElement("div");
	content.style.color = "#dc2626";
	content.style.whiteSpace = "pre-wrap";
	content.innerText = text;
	messageEl.appendChild(content);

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
		section.style.display = "none";

		const details = document.createElement("div");
		details.className = "error-details";
		details.style.whiteSpace = "pre-wrap";
		section.appendChild(details);

		const ts = document.createElement("span");
		ts.className = "error-timestamp";
		ts.style.display = "block";
		ts.style.fontSize = "0.8rem";
		ts.style.color = "#6b7280";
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

window.appendMessage = appendMessage;
window.appendError = appendError;
window.showError = showError;
window.hideError = hideError;
window.clearMessages = clearMessages;
