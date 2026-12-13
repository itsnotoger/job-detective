/// <reference path="./global.d.ts" />

/**
 * @param {Message} leaf
 * @returns {Array<{id: string, name: string}>}
 */
function pendingToolUses(leaf) {
	/** @type {Array<{id: string, name: string}>} */
	const pending = [];
	if (leaf.role === "tool_use") {
		for (const block of leaf.content) {
			if (block.type === "tool_use") {
				pending.push({ id: block.id, name: block.name });
			}
		}
	} else if (leaf.role === "tool_result") {
		const parentC = leaf.parent_id
			? JD.state.messageById[leaf.parent_id]
			: null;
		const answered = new Set();
		for (const block of leaf.content) {
			if (block.type === "tool_result") answered.add(block.tool_use_id);
		}
		if (parentC) {
			for (const block of parentC.content) {
				if (block.type === "tool_use" && !answered.has(block.id)) {
					pending.push({ id: block.id, name: block.name });
				}
			}
		}
	}
	return pending;
}

/**
 * @param {string} name
 * @returns {boolean}
 */
function isContinuationTool(name) {
	for (const bag of JD.state.toolBags) {
		for (const tool of bag.tools) {
			if (tool.name === name) return tool.continues;
		}
	}
	return false;
}

/**
 * @param {Message} leaf the run's leaf node (a C or R leaf)
 * @param {string} toolUseId the tool_use block id to find
 * @returns {{type: "tool_use", id: string, name: string, input: Record<string, unknown>} | null}
 */
function findToolUseBlockById(leaf, toolUseId) {
	/** @type {Message | null} */
	let host = null;
	if (leaf.role === "tool_use") {
		host = leaf;
	} else if (leaf.role === "tool_result" && leaf.parent_id) {
		host = JD.state.messageById[leaf.parent_id] ?? null;
	}
	if (!host) return null;
	for (const block of host.content) {
		if (block.type === "tool_use" && block.id === toolUseId) return block;
	}
	return null;
}

/**
 * @param {{type: "tool_use", id: string, name: string, input: Record<string, unknown>}} block
 * @returns {{question: string, choices: string[], preamble: string, tab_name: string}}
 */
function extractAskCalibrationInput(block) {
	const question =
		typeof block.input.question === "string" ? block.input.question : "";
	const choices = Array.isArray(block.input.choices)
		? block.input.choices.filter((c) => typeof c === "string")
		: [];
	const preamble =
		typeof block.input.preamble === "string" ? block.input.preamble : "";
	const tab_name =
		typeof block.input.tab_name === "string" ? block.input.tab_name : "";
	return { question, choices, preamble, tab_name };
}

/**
 * @param {Message} leaf the run's leaf node (a C or R leaf)
 * @returns {{id: string, question: string, choices: string[], preamble: string, tab_name: string} | null}
 */
function pendingAskCalibration(leaf) {
	const pending = pendingToolUses(leaf);
	if (pending.length !== 1 || pending[0].name !== "ask_calibration")
		return null;
	const block = findToolUseBlockById(leaf, pending[0].id);
	if (!block) return null;
	const { question, choices, preamble, tab_name } =
		extractAskCalibrationInput(block);
	return { id: block.id, question, choices, preamble, tab_name };
}

/**
 * @param {Message} leaf the run's leaf node (a C or R leaf)
 * @returns {Array<{id: string, question: string, choices: string[], preamble: string, tab_name: string}>}
 */
function pendingAskCalibrations(leaf) {
	const pending = pendingToolUses(leaf);
	/** @type {Array<{id: string, question: string, choices: string[], preamble: string, tab_name: string}>} */
	const infos = [];
	for (const p of pending) {
		if (p.name !== "ask_calibration") continue;
		const block = findToolUseBlockById(leaf, p.id);
		if (!block) continue;
		const { question, choices, preamble, tab_name } =
			extractAskCalibrationInput(block);
		infos.push({ id: block.id, question, choices, preamble, tab_name });
	}
	return infos;
}

/**
 * @param {string | null} stopReason
 * @returns {boolean}
 */
function isTruncatedStopReason(stopReason) {
	return stopReason === "max_tokens" || stopReason === "length";
}

/**
 * @param {Message} message
 * @returns {boolean}
 */
function isTruncatedALeaf(message) {
	if (message.role !== "assistant") return false;
	const children = JD.state.childrenByParent.get(message.id);
	if (children && children.length > 0) return false;
	return isTruncatedStopReason(message.stop_reason);
}

/**
 * @param {string} nodeId
 * @returns {{runId: string | null} | null}
 */
function continueLeafForNode(nodeId) {
	const node = JD.state.messageById[nodeId];
	if (!node) return null;
	const children = JD.state.childrenByParent.get(nodeId) ?? [];
	if (node.role === "user") {
		if (children.some((c) => c.run_id !== null)) return null;
		return { runId: null };
	}
	if (children.length > 0) return null;
	if (node.role === "synthetic") {
		const parent = node.parent_id ? JD.state.messageById[node.parent_id] : null;
		if (
			parent?.role === "user" &&
			(node.run_id === null || node.run_id === `r_${parent.id}`)
		) {
			return { runId: null };
		}
	}
	if (node.role === "tool_use" || node.role === "tool_result") {
		if (!node.run_id) return null;
		return { runId: node.run_id };
	}
	if (isTruncatedALeaf(node)) {
		if (!node.run_id) return null;
		return { runId: node.run_id };
	}
	return null;
}

/**
 * @param {string} nodeId
 * @param {Array<JDContinuationAnswer>} [preAnswers]
 * @returns {Promise<boolean>}
 */
async function continueRun(nodeId, preAnswers) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdInput?.value;
	if (!convId) {
		showTransientError("Continue: no conversation is open.");
		return false;
	}

	if (JD.state.inflightOps[convId]) {
		showInflightGuard(convId);
		return false;
	}

	const leaf = JD.state.messageById[nodeId];
	if (!leaf) {
		showTransientError(`Continue: unknown node ${nodeId}`);
		return false;
	}

	/** @type {string | null} */
	let runId;
	if (leaf.role === "user") {
		runId = null;
	} else if (leaf.role === "tool_use" || leaf.role === "tool_result") {
		runId = leaf.run_id;
	} else if (isTruncatedALeaf(leaf)) {
		runId = leaf.run_id;
	} else if (leaf.role === "synthetic") {
		const parent = leaf.parent_id ? JD.state.messageById[leaf.parent_id] : null;
		const isUserRunLeaf =
			parent?.role === "user" &&
			(leaf.run_id === null || leaf.run_id === `r_${parent.id}`);
		if (!isUserRunLeaf) {
			showTransientError(
				`Continue: synthetic notice ${nodeId} (run_id=${leaf.run_id}) is not a [U, N] user-run leaf — its parent is ${parent ? `a ${parent.role} node` : "missing"}; only a childless notice parented on a user node (run_id NULL, or the user-run head-reference 'r_' + U.id) is continuable.`,
			);
			return false;
		}
		runId = null;
	} else {
		showTransientError(
			`Continue: node ${nodeId} has role=${leaf.role} (stop_reason=${leaf.stop_reason}) — only a childless user leaf, a tool_use/tool_result leaf, a truncated assistant leaf, or a [U, N] user-run notice leaf is continuable.`,
		);
		return false;
	}

	const pending = pendingToolUses(leaf);
	/** @type {Array<JDContinuationAnswer>} */
	const answers = preAnswers ?? [];
	if (
		pending.length > 0 &&
		pending.every((p) => isContinuationTool(p.name)) &&
		answers.length === 0
	) {
		showTransientError(
			`Continue: node ${nodeId} is a pure continuation pause (pending: ${pending
				.map((p) => `${p.name} (${p.id})`)
				.join(
					", ",
				)}) but no answers were pre-supplied — the multi input bar is the answer UI (the prompt() fallback is gone, plan 0115 OQ3).`,
		);
		return false;
	}

	clearRunFailure(convId);
	clearTransientSurfaces(convId);

	JD.state.inflightOps[convId] = true;
	JD.state.inflightGenerations[convId] = true;
	if (runId) {
		setActiveGenerationRun(convId, runId);
	}
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();

	try {
		const response = await jdFetch(
			window.api(`/conversations/${convId}/continue`),
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify(
					/** @type {JDContinueRequest} */ ({
						run_id: runId,
						tools: JD.state.enabledTools,
						answers,
						generate_reasoning: JD.state.generateReasoning,
						cache_ttl: JD.state.cacheTtl,
						branch_viewed_child_variant: JD.state.bvcv,
					}),
				),
			},
			{ streaming: true },
		);
		if (!response.ok) {
			armHoldExpiry(convId);
			const errMsg = await extractErrorMessage(response);
			showTransientError(`Failed to continue run:\n${errMsg}`);
			return false;
		}
		const data = /** @type {JDContinueResponse} */ (
			await readRunResponse(
				response,
				(row) => {
					if (row.run_id) {
						setActiveGenerationRun(convId, row.run_id);
					}
					if (convIdInput.value === convId) placeRelayedRow(row);
				},
				() => {
					if (convIdInput.value === convId) appendInProgressEllipsis();
				},
			)
		);
		if (convIdInput.value === convId) {
			// Adopt the post-op dense map before the tail persist: the
			// generation can create branching points the pre-op request map
			// had no entries for (a childless continued U becomes one), so
			// the stale map would 400 the PUT /view.
			JD.state.bvcv = data.branch_viewed_child_variant;
			await window.persistViewNow(convId);
		}
		await syncConversation(data.conversation_id);
		// The sync above renders the authoritative tree, and clearMessages
		// wipes any persist-failure bubble a failing PUT /view appended
		// moments earlier. The record stays viewed:true (no sidebar status),
		// so re-emit the bubble while this conversation is still open.
		if (convIdInput.value === convId) rerenderRunFailure(convId);
		return true;
	} catch (err) {
		if (err instanceof RunStoppedError) {
			if (convIdInput.value === convId) {
				// Sync before persisting: the GET adopts the authoritative
				// dense bvcv map and marks the run's rows seen, so the
				// following PUT carries a complete map. Persist-first would
				// send the stale JD.state.bvcv, missing the run's nodes,
				// and the backend 400s it.
				await syncConversation(convId);
				await window.persistViewNow(convId);
				// The sync above renders the authoritative tree, and clearMessages
				// wipes any persist-failure bubble a failing PUT /view appended
				// moments earlier. The record stays viewed:true (no sidebar status),
				// so re-emit the bubble while this conversation is still open.
				rerenderRunFailure(convId);
				showHint(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
			}
			return false;
		}
		if (convIdInput.value === convId) {
			// Sync before persisting: the GET adopts the authoritative
			// dense bvcv map and marks the run's rows seen, so the
			// following PUT carries a complete map. A failed generation
			// can commit units that turn a childless U node into a
			// branching point; without this heal the stale local map
			// 400s the next edit op.
			await syncConversation(convId);
			await window.persistViewNow(convId);
		}
		showRunFailure(convId, `Continue: ${runFailureText(err)}`);
		console.error("continueRun failed:", err);
		return false;
	} finally {
		delete JD.state.inflightOps[convId];
		delete JD.state.inflightGenerations[convId];
		delete JD.state.activeGenerationRun[convId];
		clearInflightGuard(convId);
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(convId);
		if (convIdInput.value === convId) removeInProgressEllipsis();
	}
}

window.pendingToolUses = pendingToolUses;
window.isContinuationTool = isContinuationTool;
window.pendingAskCalibration = pendingAskCalibration;
window.pendingAskCalibrations = pendingAskCalibrations;
window.isTruncatedStopReason = isTruncatedStopReason;
window.isTruncatedALeaf = isTruncatedALeaf;
window.continueLeafForNode = continueLeafForNode;
window.continueRun = continueRun;
