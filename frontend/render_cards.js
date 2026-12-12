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
	header.innerText = `fallback render: ${node.role} id=${node.id}`;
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
 * FORM DOM only - multi_input_bar.js owns the per-choice/per-Skip capture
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
		if (node.role === "tool_use" || node.role === "tool_result") {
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
		// terminal's role - showSiblings re-enables it for non-assistant roles) and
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
 * Render a user run: the head U card carries the run's chrome (DD-1, plan
 * 0105) and the dev-gated notice block hangs under it. The head U's Continue
 * visibility is the DD-3 composition of continueLeafForNode over the U head
 * and over the notice child - computed here and handed to the builder via
 * showContinue; no fresh childrenByParent check.
 * @param {Message} uNode
 * @param {Message} nNode - the user-run notice, the run's leaf (run_id
 *     `'r_' || U.id`, or NULL for legacy data).
 * @param {boolean} onPath
 * @returns {string}
 */
// biome-ignore lint/correctness/noUnusedVariables: used cross-file
function appendUserRun(uNode, nNode, onPath) {
	const uEl = document.createElement("div");
	uEl.className = "message user user-run-head";
	uEl.setAttribute("data-msg-id", uNode.id);
	if (onPath) {
		uEl.classList.add("on-path");
	}
	const uContent = document.createElement("div");
	uContent.className = "message-text";
	uContent.innerText = plainTextBlocks(uNode.content);
	uEl.appendChild(uContent);
	// DD-3 composition: visible iff the U head OR its notice child resolves a
	// continuation point. (Legacy N rows with run_id NULL make the U head gate
	// fire on its own - accepted over-show per plan 0105.)
	const continueVisible =
		continueLeafForNode(uNode.id) !== null ||
		continueLeafForNode(nNode.id) !== null;
	// DD-1/DD-6/DD-7: the run's chrome anchors on the head U in every mode;
	// Branch stays hidden (the builder's showBranch default is
	// role === "assistant"); the mocked set is Edit/Fork/Delete/Continue.
	attachMessageChrome(uEl, "user", uNode.id, {
		showContinue: continueVisible,
	});
	messagesDiv.appendChild(uEl);

	/** @type {HTMLElement | null} */
	let nEl = null;
	if (JD.state.developerMode) {
		nEl = document.createElement("div");
		nEl.className = "message notice user-run-notice";
		nEl.setAttribute("data-msg-id", nNode.id);
		const body = buildNoticeBody(splitNoticeContent(nNode));
		if (body) {
			nEl.appendChild(body);
		}
		const actions = document.createElement("div");
		actions.className = "msg-actions";
		// DD-5 (plan 0105): Delete-only - Continue lives on the head U's
		// chrome (DD-1), not on the notice's manual bar.
		const deleteBtn = document.createElement("button");
		deleteBtn.className = "msg-action-btn delete-action";
		deleteBtn.innerText = "Delete";
		deleteBtn.title = "Delete this message";
		deleteBtn.onclick = () => deleteNode(nNode.id);
		actions.appendChild(deleteBtn);
		nEl.appendChild(actions);
		messagesDiv.appendChild(nEl);
		drawUserRunConnector(uEl, nEl);
	}

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return nNode.id;
}

/**
 * Draw (or redraw) the measured-geometry connector bridging a user-run head's
 * chrome shelf to its centered notice (DD-10, plan 0105). The SVG overlay is
 * a child of the head card (inset: 0, overflow: visible), so every coordinate
 * is card-relative and scroll-invariant; the geometry is read fresh on each
 * call and the overlay's children are reused in place (no churn).
 * @param {HTMLElement} uEl - the user-run head card
 * @param {HTMLElement} nEl - the user-run notice block
 */
function drawUserRunConnector(uEl, nEl) {
	const shelf = uEl.querySelector(".msg-actions");
	if (!shelf) return;
	let svg = uEl.querySelector("svg.user-run-connector");
	if (!svg) {
		svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
		svg.setAttribute("class", "user-run-connector");
		svg.setAttribute("aria-hidden", "true");
		uEl.appendChild(svg);
	}
	const uRect = uEl.getBoundingClientRect();
	const shelfRect = shelf.getBoundingClientRect();
	const nRect = nEl.getBoundingClientRect();
	// The hidden shelf is translated up by its own height
	// (translate3d(0, -100%, 0)) until the card is hovered. Anchor the path
	// at the shelf's REVEALED position (card bottom edge + half its height)
	// so the drawing is hover-state independent; the card has no vertical
	// borders, so its border-box height is the top:100% reference.
	const by = uRect.height + shelfRect.height / 2;
	const bx = shelfRect.left - uRect.left;
	const nx = nRect.left - uRect.left + nRect.width / 2;
	const ny = nRect.top - uRect.top;
	svg.setAttribute("viewBox", `0 0 ${uRect.width} ${uRect.height}`);
	// Elbow: shelf left-center -> horizontal -> vertical -> arrowhead landing
	// on the notice's top-center. Colors ride the amber tokens via CSS.
	let path = svg.querySelector("path");
	if (!path) {
		path = document.createElementNS("http://www.w3.org/2000/svg", "path");
		svg.appendChild(path);
	}
	path.setAttribute("d", `M ${bx} ${by} L ${nx} ${by} L ${nx} ${ny - 7}`);
	let arrow = svg.querySelector("polygon");
	if (!arrow) {
		arrow = document.createElementNS("http://www.w3.org/2000/svg", "polygon");
		svg.appendChild(arrow);
	}
	arrow.setAttribute(
		"points",
		`${nx - 4},${ny - 7} ${nx + 4},${ny - 7} ${nx},${ny}`,
	);
}

/**
 * Redraw every user-run connector after a window resize: card-relative
 * geometry only moves when widths reflow. ONE listener for the page lifetime
 * (no per-card listeners to leak); the notice-before-head adjacency is
 * established synchronously by appendUserRun.
 */
function redrawUserRunConnectors() {
	for (const notice of messagesDiv.querySelectorAll(
		".message.notice.user-run-notice",
	)) {
		const nEl = /** @type {HTMLElement} */ (notice);
		const uEl = /** @type {HTMLElement | null} */ (nEl.previousElementSibling);
		if (uEl?.classList.contains("user-run-head")) {
			drawUserRunConnector(uEl, nEl);
		}
	}
}

window.addEventListener("resize", redrawUserRunConnectors);

window.appendNeutralBox = appendNeutralBox;
