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
 * Render all messages on activePath as a flat list.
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

	// Render each message on activePath with depth-based indentation.
	for (let i = 0; i < JD.state.activePath.length; i++) {
		const [msgId] = JD.state.activePath[i];
		const msg = JD.state.messageById[msgId];
		if (!msg) {
			console.warn("[renderTree] message not found for ID:", msgId);
			continue;
		}

		appendMessage(msg.role, msg.content, msgId, msg.variant, i, true);
	}

	// If no messages were rendered, show error.
	if (JD.state.activePath.length === 0) {
		appendError("This conversation has no messages on the active path.");
	}
}

window.buildTree = buildTree;
window.extendToLeaf = extendToLeaf;
window.renderTree = renderTree;
