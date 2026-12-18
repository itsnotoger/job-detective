/// <reference path="./global.d.ts" />

function buildTree() {
	JD.state.childrenByParent.clear();
	for (const msg of Object.values(JD.state.messageById)) {
		const pid = msg.parent_id;
		if (pid) {
			if (!JD.state.childrenByParent.has(pid)) {
				JD.state.childrenByParent.set(pid, []);
			}
			const children = JD.state.childrenByParent.get(pid);
			if (children) {
				children.push(msg);
			}
		}
	}
	for (const arr of JD.state.childrenByParent.values()) {
		arr.sort((a, b) => a.variant - b.variant);
	}
}

/** Descent mirrors the testkit's `derive_active_path` (backend/tests/testkit/tree_model.rs). */
/** @param {Array<[string, number]>} path */
function extendToLeaf(path) {
	if (path.length === 0) return path;
	let current = path[path.length - 1][0];
	const extended = path.slice();
	const seen = /** @type {Set<string>} */ (new Set(extended.map((p) => p[0])));
	while (true) {
		const children = JD.state.childrenByParent.get(current);
		if (!children || children.length === 0) break;
		const node = JD.state.messageById[current];
		if (!node) {
			throw new Error(
				`extendToLeaf: node ${current} not found in messageById — every path node must be resolvable`,
			);
		}
		let child;
		if (isBranchingPoint(node)) {
			const v = JD.state.bvcv[current];
			if (v === undefined) {
				const variants = children.map((c) => c.variant).join(", ");
				throw new Error(
					`extendToLeaf: U node ${current} has children (variants: ${variants}) but no bvcv entry. The bvcv is dense over U nodes — every U node with at least one child carries an entry, wholesale-replaced from each backend response — so a missing entry is a bvcv contract violation.`,
				);
			}
			const found = children.find((c) => c.variant === v);
			if (!found) {
				const available = children.map((c) => c.variant).join(", ");
				throw new Error(
					`extendToLeaf: bvcv[${current}] = ${v} matches no child (available variants: ${available}). Stale navigation — a prior delete removed the run beneath ${current}.`,
				);
			}
			child = found;
		} else {
			if (children.length !== 1) {
				const variants = children.map((c) => c.variant).join(", ");
				throw new Error(
					`extendToLeaf: non-U node ${current} has ${children.length} children (variants: ${variants}); a run-internal node must have exactly one child (linear run).`,
				);
			}
			child = children[0];
		}
		if (seen.has(child.id)) {
			throw new Error(
				`extendToLeaf: revisit of node ${child.id} (path: ${extended.map((p) => p[0]).join(" -> ")} -> ${child.id}) — a parent cycle in the message graph; the descent would loop forever`,
			);
		}
		seen.add(child.id);
		extended.push([child.id, child.variant]);
		current = child.id;
	}
	return extended;
}

/**
 * @param {Array<Message>} pathNodes
 * @returns {Array<[number, number]>}
 */
function partitionRuns(pathNodes) {
	/** @type {Array<[number, number]>} */
	const runs = [];
	for (let start = 0; start < pathNodes.length; ) {
		const first = pathNodes[start];
		if (first.role !== "user") {
			throw new Error(
				`partitionRuns: path node ${start} (id=${first.id}) is not a user (U) node — a turn run must start at the U node (role=${first.role})`,
			);
		}
		let end = start + 1;
		while (end < pathNodes.length && pathNodes[end].role !== "user") {
			end++;
		}
		runs.push([start, end]);
		start = end;
	}
	return runs;
}

/**
 * @param {Array<Message>} runNodes
 * @returns {boolean}
 */
function isKeepableRun(runNodes) {
	if (runNodes.length === 0) return false;
	for (const n of runNodes) if (n.role === "synthetic") return false;
	if (runNodes[0].role !== "user") return false;
	if (runNodes.length === 1) return true;
	const last = runNodes[runNodes.length - 1];
	if (last.role !== "assistant") return false;
	for (let i = 1; i < runNodes.length - 1; i++) {
		if (runNodes[i].role !== "tool_use" && runNodes[i].role !== "tool_result")
			return false;
	}
	return true;
}

/**
 * @param {Array<Message>} pathNodes
 * @param {number} firstRun
 */
function renderPathRuns(pathNodes, firstRun) {
	let runs;
	try {
		runs = partitionRuns(pathNodes);
	} catch (err) {
		appendTurnDiagnostic(pathNodes, err);
		return;
	}
	for (let i = firstRun; i < runs.length; i++) {
		const [start, end] = runs[i];
		appendTurnRobust(pathNodes.slice(start, end), true);
	}
}

function renderTree() {
	clearMessages();

	window.hideMultiInputBar();

	if (Object.keys(JD.state.messageById).length === 0) {
		return;
	}

	/** @type {Array<Message>} */
	const pathNodes = [];
	try {
		for (let i = 0; i < JD.state.activePath.length; i++) {
			const msgId = JD.state.activePath[i][0];
			const msg = JD.state.messageById[msgId];
			if (!msg) {
				throw new Error(
					`renderTree: active path node ${i} (id=${msgId}) not found in messageById`,
				);
			}
			pathNodes.push(msg);
		}
	} catch (err) {
		appendTurnDiagnostic(JD.state.activePath, err);
		return;
	}

	renderPathRuns(pathNodes, 0);

	if (JD.state.activePath.length === 0) {
		showTransientError("This conversation has no messages on the active path.");
	}

	reapplyInProgressEllipsis();

	applyJustSeenBorders();
}

/**
 * @param {Array<[string, number]>} oldPath
 * @param {Array<[string, number]>} newPath
 */
function renderNavigation(oldPath, newPath) {
	window.hideMultiInputBar();

	if (Object.keys(JD.state.messageById).length === 0) {
		clearMessages();
		return;
	}

	try {
		/** @type {Array<Message>} */
		const pathNodes = [];
		for (let i = 0; i < newPath.length; i++) {
			const msgId = newPath[i][0];
			const msg = JD.state.messageById[msgId];
			if (!msg) {
				throw new Error(
					`renderNavigation: new path node ${i} (id=${msgId}) not found in messageById`,
				);
			}
			pathNodes.push(msg);
		}

		let L = 0;
		while (
			L < oldPath.length &&
			L < newPath.length &&
			oldPath[L][0] === newPath[L][0] &&
			oldPath[L][1] === newPath[L][1]
		) {
			L++;
		}

		const runs = partitionRuns(pathNodes);
		let firstRun = runs.length;
		/** @type {Set<string>} */
		const keptIds = new Set();
		for (let i = 0; i < runs.length; i++) {
			const [start, end] = runs[i];
			if (end <= L && isKeepableRun(pathNodes.slice(start, end))) {
				keptIds.add(pathNodes[start].id);
				const cardIdx = end - 1;
				if (cardIdx > start) {
					keptIds.add(pathNodes[cardIdx].id);
				}
			} else {
				firstRun = i;
				break;
			}
		}

		clearMessagesExcept(keptIds);

		const messagesEl = document.getElementById("messages");
		let keptInDom = 0;
		if (messagesEl) {
			for (const child of Array.from(messagesEl.children)) {
				const id = child.getAttribute("data-msg-id");
				if (id !== null && keptIds.has(id)) {
					keptInDom++;
				}
			}
		}
		if (keptInDom !== keptIds.size) {
			throw new Error(
				`renderNavigation: ${keptInDom} of ${keptIds.size} kept cards are missing from #messages after removal (kept ids: ${[...keptIds].join(", ")}) — a contract violation`,
			);
		}

		renderPathRuns(pathNodes, firstRun);

		if (newPath.length === 0) {
			showTransientError(
				"This conversation has no messages on the active path.",
			);
		}

		reapplyInProgressEllipsis();

		applyJustSeenBorders();
	} catch (err) {
		console.error(
			"[renderNavigation] partial rebuild failed; falling back to full rebuild:",
			err,
		);
		renderTree();
	}
}

function reapplyInProgressEllipsis() {
	const openConvId = window.openConversationId();
	if (openConvId === null || !window.isConversationGenerating(openConvId)) {
		return;
	}
	const record = JD.state.activeGenerationRun[openConvId];
	if (!record) {
		const tailPair = JD.state.activePath[JD.state.activePath.length - 1];
		if (!tailPair) return;
		const tail = JD.state.messageById[tailPair[0]];
		if (!tail) return;
		if (tail.id === JD.state.activeGenerationAnchor[openConvId]) {
			window.appendInProgressEllipsis();
		}
		return;
	}
	const tailPair = JD.state.activePath[JD.state.activePath.length - 1];
	if (!tailPair) return;
	const tail = JD.state.messageById[tailPair[0]];
	if (!tail) return;
	if (isBranchingPoint(tail)) {
		const runHead = JD.state.messageById[record.runId.slice(2)];
		if (!runHead) return;
		// gated kinds: the run head is the root U row itself until promotion (see state.js)
		if (runHead.parent_id === null && runHead.run_id === record.runId) {
			if (tail.run_id === record.runId) {
				window.appendInProgressEllipsis();
			}
			return;
		}
		try {
			const { anchor, topmost } = resolveRunAnchor(runHead);
			const branchPoint = branchPointOf(anchor, topmost);
			if (branchPoint.id === tail.id) {
				window.appendInProgressEllipsis();
			}
		} catch (err) {
			console.error(
				"[reapplyInProgressEllipsis] run-anchor resolution failed (skipped):",
				err,
			);
		}
		return;
	}
	if (tail.run_id && tail.run_id === record.runId) {
		window.appendInProgressEllipsis();
	}
}

/**
 * @param {Message} head
 * @returns {{ anchor: Message, topmost: Message }}
 */
function resolveRunAnchor(head) {
	const runId = head.run_id;
	if (!runId) {
		throw new Error(
			`resolveRunAnchor: head ${head.id} has no run_id — a run head is the run's identity (contract violation)`,
		);
	}
	const firstParentId = head.parent_id;
	if (!firstParentId) {
		throw new Error(
			`resolveRunAnchor: run head ${head.id} (run ${runId}) has no parent — a run must hang from a U node (corruption)`,
		);
	}
	let anchor = JD.state.messageById[firstParentId];
	if (!anchor) {
		throw new Error(
			`resolveRunAnchor: run head ${head.id} (run ${runId})'s parent ${firstParentId} is not in messageById (corruption)`,
		);
	}
	let topmost = head;
	while (anchor.run_id === runId || anchor.role === "synthetic") {
		topmost = anchor;
		const nextId = anchor.parent_id;
		if (!nextId) {
			throw new Error(
				`resolveRunAnchor: run member ${anchor.id} (run ${runId}) has no parent — the run's span has no U node above it (corruption)`,
			);
		}
		const next = JD.state.messageById[nextId];
		if (!next) {
			throw new Error(
				`resolveRunAnchor: run member ${anchor.id} (run ${runId})'s parent ${nextId} is not in messageById (corruption)`,
			);
		}
		anchor = next;
	}
	if (anchor.role !== "user") {
		throw new Error(
			`resolveRunAnchor: run ${runId}'s branch anchor ${anchor.id} has role=${anchor.role} — must be a user (U) node (corruption)`,
		);
	}
	return { anchor, topmost };
}

/**
 * Mirror of the backend's `is_branching_point` (handlers/bvcv.rs, handlers/conversations.rs, testkit forest.rs, testkit tree_model.rs); keep all in sync.
 * @param {Message} node
 * @returns {boolean}
 */
function isBranchingPoint(node) {
	if (node.role === "user") return true;
	if (node.role !== "synthetic") return false;
	const parent = node.parent_id
		? JD.state.messageById[node.parent_id]
		: undefined;
	return (
		parent !== undefined &&
		parent.role === "user" &&
		node.run_id === `r_${parent.id}`
	);
}

/**
 * Canonical remap: run-granular actions act on the run, not the message. A U
 * target walks the viewed chain while nodes are members of its run (the
 * membership invariant isBranchingPoint enforces) and resolves to the last
 * member; every other case is identity.
 * @param {string} messageId - the action-target message id
 * @returns {string} the id run-granular actions should act on
 */
function resolveRunTarget(messageId) {
	const target = JD.state.messageById[messageId];
	if (target?.role === "user") {
		let cursor = messageId;
		const seen = new Set();
		while (true) {
			if (seen.has(cursor)) {
				throw new Error(
					`resolveRunTarget: cycle in the parent chain at ${cursor} — the message graph is not a tree (corruption)`,
				);
			}
			seen.add(cursor);
			const children = JD.state.childrenByParent.get(cursor);
			if (!children || children.length === 0) break;
			const v = JD.state.bvcv[cursor];
			if (v === undefined) {
				throw new Error(
					"The bvcv is dense over branching points - every branching point with at least one child carries an entry - so a missing entry is a bvcv contract violation.",
				);
			}
			const next = children.find((c) => c.variant === v);
			if (!next) {
				throw new Error(
					`Stale navigation - the bvcv entry for ${cursor} points at variant ${v}, but no child of ${cursor} carries that variant.`,
				);
			}
			if (next.run_id !== `r_${messageId}`) break;
			cursor = next.id;
		}
		return cursor;
	}
	return messageId;
}

/**
 * @param {Message} anchor
 * @param {Message} topmost
 * @returns {Message}
 */
function branchPointOf(anchor, topmost) {
	return isBranchingPoint(topmost) ? topmost : anchor;
}

/**
 * @param {Message} head
 * @param {Message} branchPoint
 * @returns {Message}
 */
function variantCarrierOf(head, branchPoint) {
	let current = head;
	const seen = new Set();
	while (true) {
		if (seen.has(current.id)) {
			throw new Error(
				`variantCarrierOf: cycle in the parent chain at ${current.id} — the message graph is not a tree (corruption)`,
			);
		}
		seen.add(current.id);
		if (current.parent_id === branchPoint.id) return current;
		const parent = current.parent_id
			? JD.state.messageById[current.parent_id]
			: undefined;
		if (!parent) {
			throw new Error(
				`variantCarrierOf: node ${current.id} has no parent in messageById and the chain never reached the branch point ${branchPoint.id} — contract violation`,
			);
		}
		current = parent;
	}
}

/**
 * @param {string} nodeId
 * @returns {boolean}
 */
function subtreeHasUnseen(nodeId) {
	const start = JD.state.messageById[nodeId];
	if (!start) return false;
	const stack = [start];
	while (stack.length > 0) {
		const node = stack.pop();
		if (!node) continue;
		if (node.unseen) return true;
		const children = JD.state.childrenByParent.get(node.id);
		if (children) {
			for (const child of children) stack.push(child);
		}
	}
	return false;
}

/**
 * @returns {Set<string>}
 */
function justSeenCardIds() {
	const cardIds = new Set();
	const openConvId = window.openConversationId();
	const generating =
		openConvId !== null &&
		(JD.state.inflightGenerations[openConvId] === true ||
			JD.state.activeGenerations[openConvId] === true);
	const leafPair = JD.state.activePath[JD.state.activePath.length - 1];
	const leafId = leafPair ? leafPair[0] : null;
	for (const nodeId of JD.state.justSeenNodeIds) {
		const node = JD.state.messageById[nodeId];
		if (!node) continue;
		if (!node.run_id) {
			continue;
		}
		const head = JD.state.messageById[node.run_id.slice(2)];
		if (!head) continue;
		if (head.role === "user") {
			continue;
		}
		/** @type {string | null} */
		let terminalId = null;
		for (const [pathId] of JD.state.activePath) {
			const m = JD.state.messageById[pathId];
			if (m && m.run_id === node.run_id) terminalId = pathId;
		}
		if (!terminalId) continue;
		if (
			Object.values(JD.state.messageById).some(
				(m) => m.run_id === node.run_id && m.provisional,
			) ||
			(generating && terminalId === leafId)
		) {
			continue;
		}
		cardIds.add(terminalId);
	}
	return cardIds;
}

function applyJustSeenBorders() {
	const messagesEl = document.getElementById("messages");
	if (!messagesEl) return;
	const cardIds = justSeenCardIds();
	for (const child of Array.from(messagesEl.children)) {
		const id = child.getAttribute("data-msg-id");
		if (id === null) continue;
		child.classList.toggle("just-seen-run", cardIds.has(id));
	}
}

window.buildTree = buildTree;
window.extendToLeaf = extendToLeaf;
window.renderTree = renderTree;
window.renderNavigation = renderNavigation;
window.resolveRunAnchor = resolveRunAnchor;
window.resolveRunTarget = resolveRunTarget;
window.branchPointOf = branchPointOf;
window.variantCarrierOf = variantCarrierOf;
window.isKeepableRun = isKeepableRun;
window.reapplyInProgressEllipsis = reapplyInProgressEllipsis;
window.subtreeHasUnseen = subtreeHasUnseen;
window.applyJustSeenBorders = applyJustSeenBorders;
