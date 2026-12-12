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
 * Re-apply the in-pane in-progress "…". Two modes: with a known generating
 * run (activeGenerationRun) the ellipsis applies only where the visible tail
 * belongs to that run; with no run identity yet, by PURE NODE IDENTITY - the
 * ellipsis shows iff the visible tail IS the poll's anchor node (tail.id ===
 * activeGenerationAnchor[convId]); a sibling branch whose tail is merely a
 * childless U (run_id NULL) is a different node, not the anchor: strict
 * identity, no shape fallback. Called from the render chokepoints (renderTree
 * / renderNavigation) and from generations.js's attach-replay `status` path
 * (a node-carrying status line seeds the run identity first).
 */
declare function reapplyInProgressEllipsis(): void;
/**
 * Rendering projection over server-supplied per-node `unseen` flags; no
 * client-side seen-state bookkeeping.
 * @param nodeId the subtree root (a sibling of the viewed run)
 */
declare function subtreeHasUnseen(nodeId: string): boolean;
/**
 * Card-selection rule: NEW ASSISTANT CONTENT only - a just-seen U node and a
 * user-RUN member yield NO card; an assistant-RUN member yields ONLY the
 * run's terminal card on the active path (the anchor U card is not bordered).
 * LIVE-RUN guard: just-seen nodes of a still-live run yield NO card - the
 * suppression is CHROME, not data (the wire stays raw DB truth).
 * Ordering property (no separate terminal-cycle flag needed): the border is
 * computed while the run still counts as live - generations.js clears the
 * generation bits only AFTER the terminal persistViewNow/syncConversation
 * awaits, so the terminal render still sees the run as generating (the next
 * bits-cleared view flush re-derives the border, if due).
 * @returns the card ids (node ids) to border
 */
declare function justSeenCardIds(): Set<string>;
declare function applyJustSeenBorders(): void;
/**
 * Run membership is keyed on run_id, never on structural inference (variant/
 * branch ambiguity defeats the latter). The walk passes synthetic notices by
 * ROLE: a branch-flow notice carries the run's run_id, a chat-flow notice
 * carries none but still hangs between the head and U.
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
