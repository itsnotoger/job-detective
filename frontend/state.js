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
	// Stale-child tracking (per-view session state, NOT synced to the backend):
	// edited non-leaf user message id → the max variant among its children at
	// edit time. Children at or below that variant are stale (written to the
	// old text); later Branch variants (higher) are fresh. Cleared on any
	// conversation (re)fetch — showConversation / createNewConversation.
	staleChildren: {},
	sidebarVisible: { value: true },
	isSending: { value: false },
	isFetchingConversation: { value: false },
	// Per-view request lifecycle slots (0034). Each holds the in-flight or
	// completed result of its view's backend request so a view switch never
	// loses state: a completed result stays, a pending request keeps spinning,
	// and the request itself is NEVER cancelled on switch (the promise
	// resolves and updates the slot; the view re-renders from it on show).
	insights: /** @type {JDInsightsState} */ ({
		status: "idle",
		result: "",
		error: "",
	}),
	dataExplorer: /** @type {JDDataExplorerState} */ ({
		status: "idle",
		rows: [],
		truncated: false,
		error: "",
		query: "",
	}),
};

window.state = state;
/** @type {JDNamespace} */
window.JD = { state };
