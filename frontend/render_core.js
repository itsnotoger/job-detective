/// <reference path="./global.d.ts" />

/**
 * DOM rendering (core): owns `messagesDiv` (#messages), the shared entry
 * builders (activity / reasoning), and the per-message chrome
 * (attachMessageChrome); loaded first of the render family (render_turn.js,
 * render_cards.js, render_ladder.js, then render_notices.js, which shares
 * this file's `messagesDiv`). The role/content model lives on JDRole
 * (types/core.d.ts). Invariant: callers must run `buildTree()` before
 * `appendMessage` / `appendTurn` (childrenByParent must be current).
 */

const messagesDiv = /** @type {HTMLDivElement} */ (
	document.getElementById("messages")
);

if (!messagesDiv) {
	console.error("Missing #messages element — rendering disabled.");
	window.appendMessage = () => "";
	window.appendTurn = () => "";
	window.appendTurnRobust = () => {};
	window.splitTrailingSynthetics = () => null;
	window.appendNeutralBox = () => {};
	window.markFallbackMessages = () => {};
	window.clearMessages = () => {};
	window.clearMessagesExcept = () => {};
	window.appendInProgressEllipsis = () => {};
	window.removeInProgressEllipsis = () => {};
}

function clearMessages() {
	messagesDiv.innerHTML = "";
}

/**
 * @param {Set<string>} keptIds
 */
function clearMessagesExcept(keptIds) {
	for (const child of Array.from(messagesDiv.children)) {
		const id = child.getAttribute("data-msg-id");
		// A stray bubble (data-msg-id="") is a surface owned by the surface
		// registry (render_notices.js), not a message card: its lifecycle is
		// hold + grace, managed by the registry (the ONLY clear source). The
		// diff-render must not detach it - only a full re-render
		// (clearMessages) wipes it.
		if (id === "") continue;
		if (id === null || !keptIds.has(id)) {
			child.remove();
		}
	}
}

function appendInProgressEllipsis() {
	if (messagesDiv.querySelector(".in-progress")) return;
	const leafId =
		JD.state.activePath.length > 0
			? JD.state.activePath[JD.state.activePath.length - 1][0]
			: null;
	let hostCard = null;
	if (leafId !== null) {
		hostCard = messagesDiv.querySelector(`[data-msg-id="${leafId}"]`);
		if (hostCard && !hostCard.classList.contains("assistant")) {
			hostCard = null;
		}
	}
	const el = document.createElement("div");
	el.className = "ellipsis-placeholder in-progress";
	el.innerText = "…";
	if (hostCard) {
		const anchor =
			hostCard.querySelector(".branch-badge") ||
			hostCard.querySelector(".msg-actions");
		if (anchor) {
			hostCard.insertBefore(el, anchor);
		} else {
			hostCard.appendChild(el);
		}
	} else {
		const card = document.createElement("div");
		card.className = "message assistant";
		card.classList.add("on-path");
		card.appendChild(el);
		messagesDiv.appendChild(card);
	}
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

function removeInProgressEllipsis() {
	const block = messagesDiv.querySelector(".in-progress");
	if (!block) return;
	const card = block.parentElement;
	if (
		card?.classList.contains("message") &&
		!card.hasAttribute("data-msg-id")
	) {
		card.remove();
	} else {
		block.remove();
	}
}

/**
 * @param {Array<JDContentBlock>} blocks
 * @returns {string}
 */
function plainTextBlocks(blocks) {
	let out = "";
	for (const block of blocks) {
		if (block.type === "text") {
			out += block.text;
		}
	}
	return out;
}

/**
 * @param {JDContentBlock} block
 * @param {string} nodeId
 * @param {string | undefined} toolName
 * @returns {HTMLDetailsElement}
 */
function buildActivityEntry(block, nodeId, toolName) {
	if (block.type !== "tool_use" && block.type !== "tool_result") {
		throw new Error(
			`buildActivityEntry: node ${nodeId} carries a ${block.type} block, which is not an activity entry (expected tool_use/tool_result)`,
		);
	}
	const details = document.createElement("details");
	details.className = "activity-entry";

	const summary = document.createElement("summary");
	summary.className = "activity-summary";
	details.appendChild(summary);

	if (block.type === "tool_use") {
		summary.innerText = `tool call: ${block.name}`;
		const body = document.createElement("pre");
		body.className = "activity-json";
		body.innerText = JSON.stringify(block.input, null, 2);
		details.appendChild(body);
		return details;
	}

	summary.innerText = block.is_error ? "tool result (error)" : "tool result";
	const sql =
		toolName === "query_sql" ? parseQuerySqlResult(block.content) : null;
	if (sql) {
		const body = document.createElement("div");
		body.className = "activity-table";
		body.appendChild(buildDataTable(sql.rows, sql.total));
		details.appendChild(body);
		return details;
	}
	const body = document.createElement("pre");
	body.className = "activity-result";
	body.innerText = block.content;
	details.appendChild(body);
	return details;
}

/**
 * Build the collapsible reasoning entry - the same entry shape as the tool
 * entries, for the model's reasoning. The signature is null on this
 * render path and deliberately not rendered.
 * @param {JDContentBlock} block - a reasoning block.
 * @returns {HTMLDetailsElement}
 */
function buildReasoningEntry(block) {
	if (block.type !== "reasoning") {
		throw new Error(
			`buildReasoningEntry: carries a ${block.type} block, which is not a reasoning entry (expected reasoning)`,
		);
	}
	const details = document.createElement("details");
	details.className = "activity-entry";

	const summary = document.createElement("summary");
	summary.className = "activity-summary";
	summary.innerText = "reasoning";
	const body = document.createElement("pre");
	body.className = "activity-result";
	body.innerText = block.text;
	details.appendChild(summary);
	details.appendChild(body);
	return details;
}

/**
 * @param {HTMLElement} cardEl - the card element to append the body into.
 * @param {Array<Message>} body - the body nodes, in path order.
 * @param {Array<Message>} mapNodes - nodes scanned for tool_use blocks to build the tool-name map.
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call - render_turn.js / render_cards.js
function appendCardBody(cardEl, body, mapNodes) {
	const toolNameById = /** @type {Record<string, string>} */ ({});
	for (const node of mapNodes) {
		for (const block of node.content) {
			if (block.type === "tool_use") toolNameById[block.id] = block.name;
		}
	}

	/** @type {HTMLElement | null} */
	let activity = null;
	for (const node of body) {
		if (node.role === "tool_use" || node.role === "tool_result") {
			if (!activity) {
				activity = document.createElement("div");
				activity.className = "turn-activity";
				cardEl.appendChild(activity);
			}
			for (const block of node.content) {
				if (block.type === "text") {
					if (block.text) {
						const text = document.createElement("div");
						text.className = "activity-text";
						text.innerText = block.text;
						activity.appendChild(text);
					}
				} else if (block.type === "reasoning") {
					activity.appendChild(buildReasoningEntry(block));
				} else {
					activity.appendChild(
						buildActivityEntry(
							block,
							node.id,
							block.type === "tool_result"
								? toolNameById[block.tool_use_id]
								: undefined,
						),
					);
				}
			}
		} else if (node.role === "assistant") {
			activity = null;
			for (const block of node.content) {
				if (block.type === "reasoning") {
					cardEl.appendChild(buildReasoningEntry(block));
				}
			}
			const trunc = document.createElement("div");
			trunc.className = "auto-continue-text";
			trunc.setAttribute("data-msg-id", node.id);
			trunc.innerText = plainTextBlocks(node.content);
			cardEl.appendChild(trunc);
		} else {
			activity = null;
			if (JD.state.developerMode) {
				const noticeBody = buildNoticeBody(splitNoticeContent(node));
				if (noticeBody) {
					noticeBody.className = "notice";
					noticeBody.setAttribute("data-msg-id", node.id);
					cardEl.appendChild(noticeBody);
				}
			}
		}
	}
}

/**
 * @param {HTMLElement} messageEl
 * @param {JDRole} role
 * @param {string} messageId
 * @param {{hideEdit?: boolean, hideFork?: boolean, hideDelete?: boolean, hideContinue?: boolean, showContinue?: boolean, showSiblings?: boolean, showBranch?: boolean}} [options]
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call - render_turn.js / render_cards.js
function attachMessageChrome(messageEl, role, messageId, options = {}) {
	const {
		hideEdit = false,
		hideFork = false,
		hideDelete = false,
		hideContinue = false,
		showContinue = false,
		showSiblings = false,
		showBranch = role === "assistant",
	} = options;
	// Provisional run_id is self-referencing (backend branching.rs:221 formats r_{node_id}), so
	// the leaf → run → head chain resolves it like any leaf; chrome rules: see JDMessage.provisional.
	const provisional = JD.state.messageById[messageId]?.provisional === true;
	const openConvId = window.openConversationId();
	const busy =
		openConvId !== null &&
		(window.isConversationGenerating(openConvId) ||
			JD.state.inflightOps[openConvId] === true);
	if (role === "assistant" || showSiblings) {
		const leaf = JD.state.messageById[messageId];
		/** @type {Message | undefined} */
		let anchor;
		let branchPoint;
		let variantNode;
		if (!leaf?.run_id) {
			throw new Error(
				`attachMessageChrome: card ${messageId} has no run_id — contract violation (the run is the card's identity)`,
			);
		}
		const head = JD.state.messageById[leaf.run_id.slice(2)];
		if (!head) {
			throw new Error(
				`attachMessageChrome: run ${leaf.run_id} has no head (id=${leaf.run_id.slice(2)}) — contract violation`,
			);
		}
		const { anchor: runAnchor, topmost } = resolveRunAnchor(head);
		anchor = runAnchor;
		branchPoint = branchPointOf(runAnchor, topmost);
		variantNode = variantCarrierOf(head, branchPoint);
		const siblings = JD.state.childrenByParent.get(branchPoint.id);
		if (!siblings) {
			throw new Error(
				`attachMessageChrome: branch point ${branchPoint.id} of run ${leaf.run_id} has no children in the tree — contract violation`,
			);
		}
		const totalBranches = siblings.length;
		const hasSiblings = totalBranches > 1;

		const branchBadge = document.createElement("span");
		branchBadge.className = "branch-badge";

		if (hasSiblings) {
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
			vLabel.innerText = `v${variantNode.variant}/${totalBranches}`;
			vLabel.title = `Branch ${variantNode.variant} of ${totalBranches}`;

			const rightArrow = document.createElement("span");
			rightArrow.className = "v-arrow";
			rightArrow.innerText = "▶";
			rightArrow.title = "Next branch";
			rightArrow.onclick = (e) => {
				e.stopPropagation();
				navigateBranch(messageId, 1);
			};

			const leftUnseen = siblings.some(
				(s) => s.variant < variantNode.variant && subtreeHasUnseen(s.id),
			);
			const rightUnseen = siblings.some(
				(s) => s.variant > variantNode.variant && subtreeHasUnseen(s.id),
			);
			if (leftUnseen) leftArrow.classList.add("v-arrow-unseen");
			if (rightUnseen) rightArrow.classList.add("v-arrow-unseen");

			branchBadge.appendChild(leftArrow);
			branchBadge.appendChild(vLabel);
			branchBadge.appendChild(rightArrow);
		} else {
			branchBadge.className += " v-label";
			branchBadge.innerText = `v${variantNode.variant}`;
			branchBadge.title = "Single branch";
		}
		messageEl.appendChild(branchBadge);

		if (!provisional) {
			if (!anchor) {
				throw new Error(
					`attachMessageChrome: card ${messageId} is not provisional but has no resolved anchor — contract violation`,
				);
			}
			const staleThreshold = JD.state.staleChildren[anchor.id];
			if (
				staleThreshold !== undefined &&
				variantNode.variant <= staleThreshold
			) {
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
				branchHereBtn.disabled = busy;
				branchHereBtn.onclick = (e) => {
					e.stopPropagation();
					branchMessage(messageId);
				};
				stale.appendChild(branchHereBtn);

				messageEl.appendChild(stale);
			}
		}
	}

	{
		const actions = document.createElement("div");
		actions.className = "msg-actions";

		if (!provisional && !hideEdit) {
			const editBtn = document.createElement("button");
			editBtn.className = "msg-action-btn edit-action";
			editBtn.innerText = "Edit";
			editBtn.title = "Edit this message";
			editBtn.disabled = busy;
			editBtn.onclick = () => editMessage(messageId);
			actions.appendChild(editBtn);
		}

		if (!provisional && showBranch) {
			const branchBtn = document.createElement("button");
			branchBtn.className = "msg-action-btn branch-action";
			branchBtn.innerText = "Branch";
			branchBtn.title = "Explore an alternative here";
			branchBtn.disabled = busy;
			branchBtn.onclick = () => branchMessage(messageId);
			actions.appendChild(branchBtn);
		}

		if (!provisional && !hideContinue) {
			const continueInfo = continueLeafForNode(messageId);
			if (showContinue || continueInfo !== null) {
				const continueBtn = document.createElement("button");
				continueBtn.className = "msg-action-btn continue-action";
				continueBtn.innerText = "Continue";
				continueBtn.title =
					continueInfo === null || continueInfo.runId === null
						? "This run has not started — continue it"
						: "This run is in progress — continue it";
				continueBtn.disabled = busy;
				continueBtn.onclick = () => continueRun(messageId);
				actions.appendChild(continueBtn);
			}
		}

		if (!provisional && !hideFork) {
			const forkBtn = document.createElement("button");
			forkBtn.className = "msg-action-btn fork-action";
			forkBtn.innerText = "Fork";
			forkBtn.title = "Clone the viewed path from here into a new conversation";
			forkBtn.onclick = () => forkConversation(messageId);
			actions.appendChild(forkBtn);
		}

		if (!hideDelete) {
			const deleteBtn = document.createElement("button");
			deleteBtn.className = "msg-action-btn delete-action";
			deleteBtn.innerText = "Delete";
			deleteBtn.title = "Delete this message";
			deleteBtn.disabled = busy;
			deleteBtn.onclick = () => deleteMessage(messageId);
			actions.appendChild(deleteBtn);
		}

		messageEl.appendChild(actions);
	}
}

function refreshCardActionChrome() {
	const messagesDiv = document.getElementById("messages");
	if (!messagesDiv) return;
	const openConvId = window.openConversationId();
	const busy =
		openConvId !== null &&
		(window.isConversationGenerating(openConvId) ||
			JD.state.inflightOps[openConvId] === true);
	for (const btn of messagesDiv.querySelectorAll(
		".edit-action, .delete-action, .branch-action, .continue-action, .stale-branch-btn",
	)) {
		/** @type {HTMLButtonElement} */ (btn).disabled = busy;
	}
}

window.clearMessages = clearMessages;
window.clearMessagesExcept = clearMessagesExcept;
window.appendInProgressEllipsis = appendInProgressEllipsis;
window.removeInProgressEllipsis = removeInProgressEllipsis;
window.plainTextBlocks = plainTextBlocks;
window.refreshCardActionChrome = refreshCardActionChrome;
