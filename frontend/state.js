// Shared mutable state — single exported object imported by all modules.
// Invariant: no module holds a persistent reference to `activePath` across mutations;
// it is always reassigned. `childrenByParent` is stale after `messageById` mutation
// until `buildTree()` is called.

const state = {
    models: [],
    activePath: [],          // root → leaf walk through the message tree
    messageById: {},         // id → {role, content, variant, parent_id}
    childrenByParent: new Map(), // parent_id → [message objects sorted by variant]
    sidebarVisible: true,
    isSending: false,
    isFetchingConversation: false,
};

window.state = state;
