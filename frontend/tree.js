/// <reference path="./global.d.ts" />

/**
 * Tree operations: build the message tree, walk paths, render.
 *
 * Critical invariant: `childrenByParent` is stale after `messageById` mutation
 * until `buildTree()` is called. Every caller that mutates `messageById` must
 * call `buildTree()` before any code reads `childrenByParent`.
 */

/**
 * Rebuild childrenByParent from messageById.
 * Must be called after any mutation to messageById.
 */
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
	// Sort each sibling group by variant.
	for (const arr of JD.state.childrenByParent.values()) {
		arr.sort((a, b) => a.variant - b.variant);
	}
}

/**
 * Walk down from the last message in path following children until no child exists.
 * Returns the extended path (does not mutate the original array).
 * Follows the first child at each level, which corresponds to the lowest variant.
 */
/** @param {Array<[string, number]>} path */
function extendToLeaf(path) {
	if (path.length === 0) return path;
	let current = path[path.length - 1][0];
	const extended = path.slice();
	while (true) {
		const children = JD.state.childrenByParent.get(current);
		if (!children || children.length === 0) break;
		// Pick the first child (lowest variant).
		const child = children[0];
		extended.push([child.id, child.variant]);
		current = child.id;
	}
	return extended;
}

/**
 * Render the visible path as turns (render-as-assy, plan 0041 Phase 3).
 *
 * The path is partitioned into turn runs: a run starts at each user(text)
 * node and ends before the next one. Everything after the user node in a run
 * (the assistant(tool_use) → user(tool_result) pairs + the final
 * assistant(text) node) renders as ONE assistant card with a collapsible
 * activity section. A malformed path (a run not starting at user(text), or a
 * missing node) throws a clear error — never a silent recovery.
 */
function renderTree() {
	// Log state before rendering
	console.log("[renderTree] called with activePath:", JD.state.activePath);
	console.log(
		"[renderTree] messageById keys:",
		Object.keys(JD.state.messageById),
	);

	// DOM op — delegated to render.js at import time
	clearMessages();

	// If no messages at all, show empty state
	if (Object.keys(JD.state.messageById).length === 0) {
		return;
	}

	// Resolve the visible path to nodes (dense — a missing node is a
	// state bug, surfaced as a clear error).
	/** @type {Array<Message>} */
	const pathNodes = [];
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

	// Partition into turn runs and render each. A run starts at each
	// user(text) node and ends before the next.
	for (let start = 0; start < pathNodes.length; ) {
		const first = pathNodes[start];
		if (first.role !== "user" || first.content_type !== "text") {
			throw new Error(
				`renderTree: active path node ${start} (id=${first.id}) is not a user(text) node — a turn run must start at the user's text node (role=${first.role}, content_type=${first.content_type})`,
			);
		}
		let end = start + 1;
		while (
			end < pathNodes.length &&
			!(
				pathNodes[end].role === "user" && pathNodes[end].content_type === "text"
			)
		) {
			end++;
		}
		appendTurn(pathNodes.slice(start, end), start, true);
		start = end;
	}

	// If no messages were rendered, show error.
	if (JD.state.activePath.length === 0) {
		appendError("This conversation has no messages on the active path.");
	}
}

window.buildTree = buildTree;
window.extendToLeaf = extendToLeaf;
window.renderTree = renderTree;
