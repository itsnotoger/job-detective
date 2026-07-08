/// <reference path="./global.d.ts" />
// Shared mutable state — single exported object imported by all modules.
// Invariant: no module holds a persistent reference to `activePath` across mutations;
// it is always reassigned. `childrenByParent` is stale after `messageById` mutation
// until `buildTree()` is called.

const state = {
	models: [],
	activePath: [], // root → leaf walk through the message tree
	messageById: {}, // id → {role, content, variant, parent_id}
	childrenByParent: new Map(), // parent_id → [message objects sorted by variant]
	sidebarVisible: { value: true },
	isSending: { value: false },
	isFetchingConversation: { value: false },
};

window.state = state;
/** @type {JDNamespace} */
window.JD = { state };

/** @type {JDNamespace} */
// biome-ignore lint/style/noVar: required for safe global-scope redeclaration across <script> tags
// biome-ignore lint/correctness/noUnusedVariables: re-exported to global scope for other scripts
var _JD = window.JD;
