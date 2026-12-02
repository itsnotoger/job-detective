declare function buildTree(): void;
declare function renderTree(): void;
declare function renderNavigation(
	oldPath: Array<[string, number]>,
	newPath: Array<[string, number]>,
): void;
declare function isKeepableRun(runNodes: Array<Message>): boolean;

declare function extendToLeaf(
	path: Array<[string, number]>,
): Array<[string, number]>;
/**
 * Re-apply the in-pane in-progress "…". A render-derived, location-aware
 * gate: a no-op unless the currently open conversation is generating (the
 * server's active-generation set, which survives a reload). When the
 * generating run's identity is known (activeGenerationRun), the ellipsis is
 * (re)applied only where the visible tail belongs to that run. When no run
 * identity is known yet - a send (chat) learns none before the first real
 * message, and the attach-replay after a reload never seeds one - the
 * ellipsis is derived from reload-surviving data by PURE NODE IDENTITY: the
 * poll's anchor_node (activeGenerationAnchor) carries the generation's
 * anchor node id, and the ellipsis shows iff the visible tail IS that anchor
 * (tail.id === activeGenerationAnchor[convId]). A sibling branch whose tail
 * is merely a childless U (run_id NULL) is a DIFFERENT node, not the anchor,
 * so it gets no ellipsis (the shape the D4 heuristic mistook for the anchor).
 * A missing anchor (the conversation dropped off the poll) means no ellipsis:
 * strict identity, no shape fallback. A completed path ends at an assistant
 * node (not the anchor), a sibling navigation ends at the viewed sibling (not
 * the anchor), and a terminal clears the generating flag - none of them
 * re-derives. Called from the render chokepoints (renderTree /
 * renderNavigation), so a re-render cannot lose it, and from generations.js's
 * attach-replay `status` path (a node-carrying status line seeds the run
 * identity first, then the gate re-derives).
 */
declare function reapplyInProgressEllipsis(): void;
/**
 * Does the subtree rooted at `nodeId` contain ANY unseen node? A rendering
 * projection over the per-node `unseen` flags + the tree structure (no
 * client-side seen-state bookkeeping) — the compass: the branch badge's ◀/▶
 * arrows take the unseen blue iff the siblings in that direction root such a
 * subtree.
 * @param nodeId the subtree root (a sibling of the viewed run)
 */
declare function subtreeHasUnseen(nodeId: string): boolean;
/**
 * The DOM card ids the just-revealed border belongs on — NEW ASSISTANT CONTENT
 * only: a just-seen U node and a user-RUN member yield NO card; an
 * assistant-RUN member yields ONLY the run's terminal card on the active path
 * (the anchor U card is not bordered).
 *
 * LIVE-RUN guard: just-seen nodes of a still-live run yield NO card — the
 * suppression is CHROME, not data (the wire stays raw DB truth).
 *
 * Ordering property (no separate terminal-cycle flag needed): the border is
 * computed while the run still counts as live — generations.js clears the
 * generation bits only AFTER the terminal persistViewNow/syncConversation
 * awaits, so the terminal render still sees the run as generating (the next
 * bits-cleared view flush re-derives the border, if due).
 * @returns the card ids (node ids) to border
 */
declare function justSeenCardIds(): Set<string>;
/**
 * (Re)apply the just-revealed border — render-derived from
 * `JD.state.justSeenNodeIds` (the last view call's `just_seen`) via
 * `justSeenCardIds` (NEW ASSISTANT CONTENT only), lasting for the current view
 * only. Called from the render chokepoints (renderTree / renderNavigation) and
 * from the navigation flush's response (branching.js). Non-membership in
 * `justSeenCardIds` clears the border (the per-card `classList.toggle`
 * semantics), so the same call both applies and clears.
 */
declare function applyJustSeenBorders(): void;
/**
 * Resolve a run's BRANCH ANCHOR (the U node the run branches from) plus the
 * run's TOPMOST node. Run membership is keyed on run_id, never on structural
 * inference: walk up from the head while the parent is a same-run member
 * (run_id === the head's) OR a synthetic notice — a branch-flow notice carries
 * the run's run_id, a chat-flow notice carries no run_id but still hangs
 * between the head and U, so the walk passes through it by ROLE (synthetic).
 * The walk ends at the anchor, which MUST be a user node (anything else, or a
 * missing node, throws — corruption, no fallbacks). The run's current variant
 * at the anchor is the TOPMOST node's variant (N for a noticed run — branch-
 * or chat-flow — the head for a plain run); the siblings at the branch point
 * are the anchor's children (heads and notices alike); navigation writes bvcv
 * under the anchor.
 * @param head — the run head (variant 1, run_id = 'r_' + head id)
 * @returns the U node the run branches from, and the run's topmost node.
 */
declare function resolveRunAnchor(head: Message): {
	anchor: Message;
	topmost: Message;
};
declare function branchPointOf(anchor: Message, topmost: Message): Message;
declare function variantCarrierOf(head: Message, branchPoint: Message): Message;

declare interface Window {
	buildTree(): void;
	renderTree(): void;
	renderNavigation(
		oldPath: Array<[string, number]>,
		newPath: Array<[string, number]>,
	): void;
	isKeepableRun(runNodes: Array<Message>): boolean;
	extendToLeaf(path: Array<[string, number]>): Array<[string, number]>;
	resolveRunAnchor(head: Message): {
		anchor: Message;
		topmost: Message;
	};
	branchPointOf(anchor: Message, topmost: Message): Message;
	variantCarrierOf(head: Message, branchPoint: Message): Message;
	reapplyInProgressEllipsis(): void;
	subtreeHasUnseen(nodeId: string): boolean;
	applyJustSeenBorders(): void;
}
