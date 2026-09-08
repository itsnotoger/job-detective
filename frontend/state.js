/// <reference path="./global.d.ts" />
// Shared mutable state — single exported object imported by all modules.
// Invariant: no module holds a persistent reference to `activePath` across mutations;
// it is always reassigned. `childrenByParent` is stale after `messageById` mutation
// until `buildTree()` is called.

const state = {
	models: [],
	activePath: [], // root → leaf walk through the message tree, as [id, variant] pairs
	messageById: {}, // id → {role, content, variant, parent_id}
	childrenByParent: new Map(), // parent_id → [message objects sorted by variant]
	// Dense branch_viewed_child_variant map: every node with ≥1 child → the
	// viewed child's variant (including =1 entries); leaves carry no entry.
	// Wholesale-replaced from the authoritative GET after load and every edit op.
	bvcv: {},
	sidebarVisible: { value: true },
	isSending: { value: false },
	isFetchingConversation: { value: false },
};

window.state = state;
/** @type {JDNamespace} */
window.JD = { state };
