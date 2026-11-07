/// <reference path="./global.d.ts" />

/**
 * @param {JDRole} role
 * @param {string} contentType
 * @param {Array<JDContentBlock>} blocks
 * @param {string} messageId
 * @param {boolean} onPath
 * @returns {string} the rendered node's id
 */
function appendMessage(role, contentType, blocks, messageId, onPath = false) {
	if (contentType === "tool_use" || contentType === "tool_result") {
		throw new Error(
			`appendMessage: node ${messageId} (content_type=${contentType}) must render as an activity entry inside its turn's assistant card (appendTurn) — never as a standalone card`,
		);
	}
	console.log(
		"[appendMessage] called for messageId:",
		messageId,
		"role:",
		role,
		"content_type:",
		contentType,
		"onPath:",
		onPath,
	);
	const messageEl = document.createElement("div");
	messageEl.className = `message ${role}`;
	messageEl.setAttribute("data-msg-id", messageId);
	if (onPath) {
		messageEl.classList.add("on-path");
	}

	const content = document.createElement("div");
	content.innerText = plainTextBlocks(blocks);
	messageEl.appendChild(content);

	attachMessageChrome(messageEl, role, messageId);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return messageId;
}

/**
 * @param {Array<Message>} run — the turn's nodes in path order.
 * @param {boolean} onPath
 * @returns {string} the run's terminal node's id.
 */
function appendTurn(run, onPath) {
	if (!Array.isArray(run) || run.length < 1) {
		throw new Error(
			`appendTurn: a turn needs at least the user(text) node; got ${run?.length ?? run} node(s)`,
		);
	}
	const userNode = run[0];
	if (userNode.role !== "user") {
		throw new Error(
			`appendTurn: the turn's first node must be the U (user) node; got role=${userNode.role} content_type=${userNode.content_type} id=${userNode.id}`,
		);
	}
	const notice = run.length >= 3 && run[1].role === "synthetic" ? run[1] : null;
	const isUserRunNotice =
		notice !== null && notice.run_id === `r_${userNode.id}`;
	const isBranchNotice =
		notice !== null && notice.run_id !== null && !isUserRunNotice;
	const stalenessNotice =
		isUserRunNotice &&
		run.length >= 4 &&
		run[2].role === "synthetic" &&
		run[2].run_id !== null &&
		run[2].run_id !== `r_${userNode.id}`
			? run[2]
			: null;
	const runStart = stalenessNotice ? 3 : notice ? 2 : 1;

	// A childless U (all runs under it deleted) is a leaf — the viewed path
	// ends at the question. No notice follows it: notices follow only a
	// COMPLETED assistant turn.
	if (run.length === 1) {
		appendMessage(
			userNode.role,
			userNode.content_type,
			userNode.content,
			userNode.id,
			onPath,
		);
		return userNode.id;
	}

	const finalNode = run[run.length - 1];
	const isTruncationNoticeLeaf =
		finalNode.role === "synthetic" &&
		run[run.length - 2].role === "assistant" &&
		isTruncatedStopReason(run[run.length - 2].stop_reason);
	if (finalNode.role !== "assistant" && !isTruncationNoticeLeaf) {
		throw new Error(
			`appendTurn: the turn's last node must be the final assistant (A) node (or the synthetic truncation notice of a run mid auto-continue, plan 0099 N7); got role=${finalNode.role} content_type=${finalNode.content_type} id=${finalNode.id}`,
		);
	}

	if (isBranchNotice) {
		const headNode = run[2];
		if (
			notice.run_id === null ||
			headNode.run_id === null ||
			notice.run_id !== headNode.run_id
		) {
			throw new Error(
				`appendTurn: branch-flow notice ${notice.id} (span after ${userNode.id}) is not a run member — notice run_id=${notice.run_id}, head run_id=${headNode.run_id}. A branch-flow notice carries the run's run_id (plan 0078 F4); a missing/mismatching run_id is corruption`,
			);
		}
	}

	if (stalenessNotice) {
		const headNode = run[3];
		if (
			headNode.run_id === null ||
			stalenessNotice.run_id !== headNode.run_id
		) {
			throw new Error(
				`appendTurn: staleness notice ${stalenessNotice.id} is not a run member — notice run_id=${stalenessNotice.run_id}, head run_id=${headNode.run_id} (plan 0078 F4); a missing/mismatching run_id is corruption`,
			);
		}
	}

	for (let i = runStart; i < run.length - 1; i++) {
		const node = run[i];
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			continue;
		}
		if (node.role === "assistant" && isTruncatedStopReason(node.stop_reason)) {
			const next = run[i + 1];
			if (next?.role !== "synthetic" || next?.run_id === null) {
				throw new Error(
					`appendTurn: truncated assistant ${node.id} (stop_reason=${node.stop_reason}) must be immediately followed by its synthetic truncation notice (a run member, plan 0099 auto-continue); got ${next ? `role=${next.role} id=${next.id} run_id=${next.run_id}` : "end of run"}`,
				);
			}
			i++;
			continue;
		}
		throw new Error(
			`appendTurn: node ${i} of the turn (id=${node.id}) must be a tool_use/tool_result node or a token-limit-truncated assistant with its truncation notice (plan 0099 auto-continue); got role=${node.role} content_type=${node.content_type} stop_reason=${node.stop_reason}`,
		);
	}

	if (isUserRunNotice) {
		// Continued user run: the [U, N] unit renders via appendUserRun
		// (render_cards.js) — the chrome-LESS U card + dev-gated user-run N block.
		appendUserRun(userNode, notice, onPath);
	} else {
		appendMessage(
			userNode.role,
			userNode.content_type,
			userNode.content,
			userNode.id,
			onPath,
		);

		// Chat-flow notice: a standalone block between the two cards —
		// appendNotice (render_notices.js) dev-gates it (no DOM in normal mode).
		if (notice && !isBranchNotice) {
			appendNotice(notice);
		}
	}

	const messageEl = document.createElement("div");
	messageEl.className = "message assistant";
	messageEl.setAttribute("data-msg-id", finalNode.id);
	if (onPath) {
		messageEl.classList.add("on-path");
	}

	const inCardNotice = stalenessNotice
		? stalenessNotice
		: isBranchNotice
			? notice
			: null;
	if (inCardNotice && JD.state.developerMode) {
		const noticeBody = buildNoticeBody(splitNoticeContent(inCardNotice));
		if (noticeBody) {
			noticeBody.className = "notice";
			noticeBody.setAttribute("data-msg-id", inCardNotice.id);
			messageEl.appendChild(noticeBody);
		}
	}

	const interior = run.slice(runStart, -1);
	const toolNameById = /** @type {Record<string, string>} */ ({});
	for (const node of interior) {
		for (const block of node.content) {
			if (block.type === "tool_use") toolNameById[block.id] = block.name;
		}
	}
	/** @type {HTMLElement | null} */
	let activity = null;
	for (const node of interior) {
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			if (!activity) {
				activity = document.createElement("div");
				activity.className = "turn-activity";
				messageEl.appendChild(activity);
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
					messageEl.appendChild(buildReasoningEntry(block));
				}
			}
			const trunc = document.createElement("div");
			trunc.className = "auto-continue-text";
			trunc.setAttribute("data-msg-id", node.id);
			trunc.innerText = plainTextBlocks(node.content);
			messageEl.appendChild(trunc);
		} else {
			activity = null;
			if (JD.state.developerMode) {
				const noticeBody = buildNoticeBody(splitNoticeContent(node));
				if (noticeBody) {
					noticeBody.className = "notice";
					noticeBody.setAttribute("data-msg-id", node.id);
					messageEl.appendChild(noticeBody);
				}
			}
		}
	}

	if (isTruncationNoticeLeaf) {
		// MID auto-continue: the leaf is the truncation notice itself. The
		// card stays keyed on it so appendInProgressEllipsis (render_core.js)
		// finds it and nests the ellipsis inside this card.
		if (JD.state.developerMode) {
			const noticeBody = buildNoticeBody(splitNoticeContent(finalNode));
			if (noticeBody) {
				noticeBody.className = "notice";
				noticeBody.setAttribute("data-msg-id", finalNode.id);
				messageEl.appendChild(noticeBody);
			}
		}
		// In-progress run chrome: same shape as the C/R run terminal
		// (appendRunCard, render_cards.js). Delete/Continue are absent by
		// their own rules (deleteMessage, continueLeafForNode).
		attachMessageChrome(messageEl, "synthetic", finalNode.id, {
			hideEdit: true,
			hideFork: true,
			hideDelete: true,
			showSiblings: true,
			showBranch: true,
		});
	} else {
		for (const block of finalNode.content) {
			if (block.type === "reasoning") {
				messageEl.appendChild(buildReasoningEntry(block));
			}
		}

		const content = document.createElement("div");
		content.innerText = plainTextBlocks(finalNode.content);
		messageEl.appendChild(content);

		attachMessageChrome(messageEl, "assistant", finalNode.id);
	}

	messagesDiv.appendChild(messageEl);

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return finalNode.id;
}

window.appendMessage = appendMessage;
window.appendTurn = appendTurn;
