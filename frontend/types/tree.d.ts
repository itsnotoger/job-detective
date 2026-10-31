/**
 * tree.d.ts — message tree + navigation (tree.js).
 *
 * Tree build/render, navigation re-render, the keepable-run check, and the
 * run-anchor / extend-to-leaf helpers. Pulled into the program by
 * `global.d.ts` via a triple-slash reference.
 */

// Tree
declare function buildTree(): void;
declare function renderTree(): void;
declare function renderNavigation(
	oldPath: Array<[string, number]>,
	newPath: Array<[string, number]>,
): void;
/**
 * A run is "keepable" for the partial-rebuild path (renderNavigation) only
 * if it is a shape the kept-id logic is known-correct for: a single `[U]`,
 * or `[U, (tool_use|tool_result)*, A(text)]` with NO synthetic nodes.
 * Anything with a synthetic (a notice, old- or new-shape) or any other
 * shape is NOT keepable and is rebuilt via the ladder instead.
 */
declare function isKeepableRun(runNodes: Array<Message>): boolean;

// Tree helpers (used by conversation.js, branching.js and render.js)
declare function extendToLeaf(
	path: Array<[string, number]>,
): Array<[string, number]>;
/**
 * Re-apply the in-pane in-progress "…" (plan 0123 Inc 3 item A; Inc 6 X6).
 * A render-derived, location-aware gate: a no-op unless the currently open
 * conversation is generating AND the visible tail belongs to the generating
 * run — otherwise it (re)applies the ellipsis. Called from the render
 * chokepoints (renderTree / renderNavigation) and from generations.js's
 * attach-replay `status` path.
 */
declare function reapplyInProgressEllipsis(): void;
/**
 * Plan 0124 Inc 2 (S2): does the subtree rooted at `nodeId` contain ANY
 * unseen node? A rendering projection over the per-node `unseen` flags +
 * the tree structure (no client-side seen-state bookkeeping) — the S2
 * compass: the branch badge's ◀/▶ arrows take the unseen blue iff the
 * siblings in that direction root such a subtree.
 * @param nodeId the subtree root (a sibling of the viewed run)
 */
declare function subtreeHasUnseen(nodeId: string): boolean;
/**
 * Plan 0124 Inc 2 (S3), re-scoped by 0124 Inc 4: the DOM card ids the just-
 * revealed border belongs on — NEW ASSISTANT CONTENT only (a user decision,
 * 2026-10-31, that supersedes the plan's "the RUN containing a just-revealed
 * node" wording): a just-seen U node and a user-RUN member yield NO card; an
 * assistant-RUN member yields ONLY the run's terminal card on the active
 * path (the anchor U card is not bordered).
 * @returns the card ids (node ids) to border
 */
declare function justSeenCardIds(): Set<string>;
/**
 * Plan 0124 Inc 2 (S3), re-scoped by 0124 Inc 4: (re)apply the just-revealed
 * border — render-derived from `JD.state.justSeenNodeIds` (the last view
 * call's `just_seen`) via `justSeenCardIds` (NEW ASSISTANT CONTENT only),
 * lasting for the current view only. Called from the render chokepoints
 * (renderTree / renderNavigation) and from the navigation flush's response
 * (branching.js).
 */
declare function applyJustSeenBorders(): void;
/**
 * Resolve a run's BRANCH ANCHOR (the U node the run branches from) plus the
 * run's TOPMOST node (plan 0078 F1). Run membership is keyed on run_id
 * (plan 0078 F4), never on structural inference: walk up from the head while
 * the parent is a same-run member (run_id === the head's) OR a synthetic
 * notice — a branch-flow notice carries the run's run_id, a chat-flow notice
 * (0081 follow-up) carries no run_id but still hangs between the head and U,
 * so the walk passes through it by ROLE (synthetic). The walk ends at the
 * anchor, which MUST be a user node (anything else, or a missing node, throws
 * — corruption, no fallbacks). The run's current variant at the anchor is the
 * TOPMOST node's variant (N for a noticed run — branch- or chat-flow — the
 * head for a plain run); the siblings at the branch point are the anchor's
 * children (heads and notices alike); navigation writes bvcv under the
 * anchor.
 * @param head — the run head (variant 1, run_id = 'r_' + head id)
 * @returns the U node the run branches from, and the run's topmost node.
 */
declare function resolveRunAnchor(head: Message): {
	anchor: Message;
	topmost: Message;
};
/**
 * The run's BRANCH POINT (plan 0078 F1 / plan 0102 DD3) — the node whose
 * children are the run's sibling runs: the anchor U for most runs, the
 * user-run N (the synthetic child of the U whose run_id is the
 * head-reference token `'r_' + U.id`) for the first-class user run.
 */
declare function branchPointOf(anchor: Message, topmost: Message): Message;
/**
 * The run's DENSE-VARIANT CARRIER AT the branch point (plan 0103) — the
 * branch point's child that roots the run's span: `topmost` for most runs,
 * the head for a user run, the staleness notice for a DD5 run. Throws on a
 * broken parent chain or a cycle — no fallbacks.
 */
declare function variantCarrierOf(head: Message, branchPoint: Message): Message;

// --- Window augmentation (tree) ---
declare interface Window {
	// Tree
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
