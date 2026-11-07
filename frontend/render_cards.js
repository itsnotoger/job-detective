/// <reference path="./global.d.ts" />

/**
 * @param {Message} node
 * @param {boolean} onPath
 */
function appendNeutralBox(node, onPath) {
	const el = document.createElement("div");
	el.className = "message render-fallback assistant";
	el.setAttribute("data-msg-id", node.id);
	if (onPath) {
		el.classList.add("on-path");
	}

	const header = document.createElement("div");
	header.className = "render-fallback-header";
	header.innerText = `fallback render: ${node.role} (${node.content_type}) id=${node.id}`;
	el.appendChild(header);

	for (const block of node.content) {
		if (block.type === "text") {
			if (!block.text) continue;
			const text = document.createElement("div");
			text.className = "render-fallback-text";
			text.innerText = block.text;
			el.appendChild(text);
		} else if (block.type === "reasoning") {
			el.appendChild(buildReasoningEntry(block));
		} else if (block.type === "tool_use" || block.type === "tool_result") {
			el.appendChild(buildActivityEntry(block, node.id, undefined));
		} else {
			const pre = document.createElement("pre");
			pre.className = "render-fallback-raw";
			pre.innerText = JSON.stringify(block, null, 2);
			el.appendChild(pre);
		}
	}

	let actions = null;
	try {
		attachMessageChrome(el, "assistant", node.id, { hideDelete: true });
		actions = el.querySelector(".msg-actions");
	} catch (err) {
		console.warn(
			"[appendNeutralBox] chrome not attached for node",
			node.id,
			"— the node does not resolve a full run chain; the box renders without the badge:",
			err instanceof Error ? err.message : String(err),
		);
	}

	const deleteBtn = document.createElement("button");
	deleteBtn.className = "msg-action-btn delete-action";
	deleteBtn.innerText = "Delete";
	deleteBtn.title = "Delete this message";
	deleteBtn.onclick = () => deleteNode(node.id);
	if (!actions) {
		actions = document.createElement("div");
		actions.className = "msg-actions";
		el.appendChild(actions);
	}
	actions.appendChild(deleteBtn);

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * FORM DOM only — multi_input_bar.js owns the per-choice/per-Skip capture
 * and the ONE global submit.
 * @param {{id: string, question: string, choices: string[], preamble: string, tab_name: string}} info
 * @returns {HTMLElement}
 */
// biome-ignore lint/correctness/noUnusedVariables: used cross-file
function buildAskCalibrationFormDom(info) {
	const form = document.createElement("form");
	form.className = "ask-calibration-form";
	form.noValidate = true;

	if (info.preamble) {
		const preamble = document.createElement("div");
		preamble.className = "ask-calibration-preamble";
		preamble.innerText = info.preamble;
		form.appendChild(preamble);
	}

	if (info.question) {
		const question = document.createElement("div");
		question.className = "ask-calibration-question";
		question.innerText = info.question;
		form.appendChild(question);
	}

	if (info.choices.length > 0) {
		const choices = document.createElement("div");
		choices.className = "ask-calibration-choices";
		for (const choice of info.choices) {
			const btn = document.createElement("button");
			btn.type = "button";
			btn.className = "ask-calibration-choice";
			btn.innerText = choice;
			choices.appendChild(btn);
		}
		form.appendChild(choices);
	}

	const answerField = document.createElement("label");
	answerField.className = "calibration-field";
	answerField.textContent = "Or answer in your own words";
	const answerInput = document.createElement("textarea");
	answerInput.rows = 2;
	answerInput.placeholder = "Type your answer…";
	answerField.appendChild(answerInput);
	form.appendChild(answerField);

	const actions = document.createElement("div");
	actions.className = "ask-calibration-actions";

	const skipBtn = document.createElement("button");
	skipBtn.type = "button";
	skipBtn.className = "ask-calibration-skip";
	skipBtn.innerText = "Skip";
	actions.appendChild(skipBtn);

	form.appendChild(actions);

	return form;
}

/**
 * @param {Array<Message>} members
 * @param {boolean} onPath
 * @returns {string}
 */
// biome-ignore lint/correctness/noUnusedVariables: used cross-file
function appendRunCard(members, onPath) {
	const terminal = members[members.length - 1];
	const isTerminalAssistant = terminal.role === "assistant";

	const el = document.createElement("div");
	el.className = "message assistant";
	el.setAttribute("data-msg-id", terminal.id);
	if (onPath) {
		el.classList.add("on-path");
	}

	const toolNameById = /** @type {Record<string, string>} */ ({});
	for (const node of members) {
		for (const block of node.content) {
			if (block.type === "tool_use") toolNameById[block.id] = block.name;
		}
	}

	/** @type {HTMLElement | null} */
	let activity = null;
	const body = isTerminalAssistant ? members.slice(0, -1) : members;
	for (const node of body) {
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			if (!activity) {
				activity = document.createElement("div");
				activity.className = "turn-activity";
				el.appendChild(activity);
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
					el.appendChild(buildReasoningEntry(block));
				}
			}
			const trunc = document.createElement("div");
			trunc.className = "auto-continue-text";
			trunc.setAttribute("data-msg-id", node.id);
			trunc.innerText = plainTextBlocks(node.content);
			el.appendChild(trunc);
		} else {
			activity = null;
			if (JD.state.developerMode) {
				const noticeBody = buildNoticeBody(splitNoticeContent(node));
				if (noticeBody) {
					noticeBody.className = "notice";
					noticeBody.setAttribute("data-msg-id", node.id);
					el.appendChild(noticeBody);
				}
			}
		}
	}

	if (isTerminalAssistant) {
		for (const block of terminal.content) {
			if (block.type === "reasoning") {
				el.appendChild(buildReasoningEntry(block));
			}
		}
		const content = document.createElement("div");
		content.innerText = plainTextBlocks(terminal.content);
		el.appendChild(content);
		try {
			attachMessageChrome(el, "assistant", terminal.id);
		} catch (err) {
			console.warn(
				"[appendRunCard] chrome not attached for terminal leaf",
				terminal.id,
				"— the node does not resolve a full run chain; the card renders without the badge:",
				err instanceof Error ? err.message : String(err),
			);
		}
	} else {
		// A C/R terminal (a run in progress, resumable): chrome keeps the variant
		// switcher (sibling navigation belongs at the end of a run regardless of the
		// terminal's role — showSiblings re-enables it for non-assistant roles) and
		// Branch as the start-over path (a new sibling variant re-runs the run,
		// without finalizing or navigating; branchMessage's in-flight gate still
		// protects an actively streaming run).
		const askInfos = pendingAskCalibrations(terminal);
		try {
			attachMessageChrome(el, terminal.role, terminal.id, {
				hideEdit: true,
				hideFork: true,
				hideContinue: askInfos.length >= 1,
				showSiblings: true,
				showBranch: true,
			});
		} catch (err) {
			console.warn(
				"[appendRunCard] chrome not attached for C/R terminal leaf",
				terminal.id,
				"— the node does not resolve a full run chain; the card renders without the badge:",
				err instanceof Error ? err.message : String(err),
			);
		}
		if (askInfos.length >= 1) {
			window.showMultiInputBar(terminal.id, askInfos);
		} else {
			window.hideMultiInputBar();
		}
	}

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return terminal.id;
}

/**
 * @param {Message} uNode
 * @param {Message} nNode — the user-run notice, the run's leaf (run_id
 *     `'r_' || U.id`, or NULL for legacy data).
 * @param {boolean} onPath
 * @returns {string}
 */
// biome-ignore lint/correctness/noUnusedVariables: used cross-file
function appendUserRun(uNode, nNode, onPath) {
	const uEl = document.createElement("div");
	uEl.className = "message user";
	uEl.setAttribute("data-msg-id", uNode.id);
	if (onPath) {
		uEl.classList.add("on-path");
	}
	const uContent = document.createElement("div");
	uContent.innerText = plainTextBlocks(uNode.content);
	uEl.appendChild(uContent);
	messagesDiv.appendChild(uEl);

	if (JD.state.developerMode) {
		const nEl = document.createElement("div");
		nEl.className = "message notice user-run-notice";
		nEl.setAttribute("data-msg-id", nNode.id);
		const body = buildNoticeBody(splitNoticeContent(nNode));
		if (body) {
			nEl.appendChild(body);
		}
		const actions = document.createElement("div");
		actions.className = "msg-actions";
		const deleteBtn = document.createElement("button");
		deleteBtn.className = "msg-action-btn delete-action";
		deleteBtn.innerText = "Delete";
		deleteBtn.title = "Delete this message";
		deleteBtn.onclick = () => deleteNode(nNode.id);
		actions.appendChild(deleteBtn);
		const continueBtn = document.createElement("button");
		continueBtn.className = "msg-action-btn continue-action";
		continueBtn.innerText = "Continue";
		continueBtn.title =
			"Continue this user run (start the run from the user message)";
		continueBtn.onclick = () => continueRun(nNode.id);
		actions.appendChild(continueBtn);
		nEl.appendChild(actions);
		messagesDiv.appendChild(nEl);
	}

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return nNode.id;
}

window.appendNeutralBox = appendNeutralBox;
