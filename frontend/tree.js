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
 * Find position of messageId within its sibling group.
 * Returns {index, total} — never silently 0 for root messages.
 */
/** @param {string} messageId */
// biome-ignore lint/correctness/noUnusedVariables: exported via window assignment below
function findSiblingIndex(messageId) {
	const msg = JD.state.messageById[messageId];
	if (!msg || !msg.parent_id) {
		return { index: 0, total: 0 };
	}
	const siblings = JD.state.childrenByParent.get(msg.parent_id);
	if (!siblings) {
		return { index: 0, total: 0 };
	}
	return {
		index: siblings.findIndex((m) => m.id === messageId),
		total: siblings.length,
	};
}

/** @param {string} msgId */
function isOnActivePath(msgId) {
	return JD.state.activePath.includes(msgId);
}

/**
 * Walk down from messageId following children at each level until no child exists.
 * Returns the extended path (does not mutate the original array).
 */
/** @param {Array<string>} path */
// biome-ignore lint/correctness/noUnusedVariables: exported via window assignment below
function extendToLeaf(path) {
	if (path.length === 0) return path;
	let current = path[path.length - 1];
	const extended = path.slice();
	while (true) {
		const children = JD.state.childrenByParent.get(current);
		if (!children || children.length === 0) break;
		// Find which variant slot `current` occupies among its siblings.
		let variantIdx = -1;
		if (current && current in JD.state.messageById) {
			const msg = JD.state.messageById[current];
			if (msg?.parent_id) {
				const siblings = JD.state.childrenByParent.get(msg.parent_id);
				if (siblings) {
					variantIdx = siblings.findIndex((m) => m.id === current);
				}
			}
		}
		if (variantIdx < 0 || variantIdx >= children.length) break;
		const child = children[variantIdx];
		extended.push(child.id);
		current = child.id;
	}
	return extended;
}

/**
 * Render all messages on activePath as a flat list.
 */
function renderTree() {
	// DOM op — delegated to render.js at import time
	clearMessages();

	// If no messages at all, show empty state
	if (Object.keys(JD.state.messageById).length === 0) {
		return;
	}

	// Render each message on activePath with depth-based indentation.
	for (let i = 0; i < JD.state.activePath.length; i++) {
		const msgId = JD.state.activePath[i];
		const msg = JD.state.messageById[msgId];
		if (!msg) continue;

		appendMessage(msg.role, msg.content, msgId, msg.variant, i, true);
	}

	// If no messages were rendered, show error.
	if (JD.state.activePath.length === 0) {
		appendError("This conversation has no messages on the active path.");
	}
}

window.buildTree = buildTree;
window.isOnActivePath = isOnActivePath;
window.renderTree = renderTree;
