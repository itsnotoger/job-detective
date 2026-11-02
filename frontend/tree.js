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
 *
 * Descent is bvcv-driven at BRANCHING-POINT nodes (a U node, or a user-run
 * N), mirroring the testkit's derive_active_path
 * (backend/tests/testkit/tree_model.rs): at a branching-point node the child
 * whose variant equals JD.state.bvcv[uId] is the viewed run head. The bvcv is
 * dense over branching points — every branching point with ≥1 child carries
 * an entry, wholesale-replaced from each backend response — so a branching
 * point with children but no entry (missing) or an entry matching no child
 * (stale, e.g. after a delete) is a thrown contract violation, never a
 * first-child fallback. A non-branching-point node (run internals) has
 * exactly one child (the forced linear successor) and descends to it; more
 * than one child is an ill-formed run shape and throws.
 */
/** @param {Array<[string, number]>} path */
function extendToLeaf(path) {
	if (path.length === 0) return path;
	let current = path[path.length - 1][0];
	const extended = path.slice();
	while (true) {
		const children = JD.state.childrenByParent.get(current);
		if (!children || children.length === 0) break;
		const node = JD.state.messageById[current];
		if (!node) {
			throw new Error(
				`extendToLeaf: node ${current} not found in messageById — every path node must be resolvable`,
			);
		}
		if (isBranchingPoint(node)) {
			// Branching-point key: the bvcv value names the viewed run's
			// variant.
			const v = JD.state.bvcv[current];
			if (v === undefined) {
				const variants = children.map((c) => c.variant).join(", ");
				throw new Error(
					`extendToLeaf: U node ${current} has children (variants: ${variants}) but no bvcv entry. The bvcv is dense over U nodes — every U node with at least one child carries an entry, wholesale-replaced from each backend response — so a missing entry is a bvcv contract violation.`,
				);
			}
			const child = children.find((c) => c.variant === v);
			if (!child) {
				const available = children.map((c) => c.variant).join(", ");
				throw new Error(
					`extendToLeaf: bvcv[${current}] = ${v} matches no child (available variants: ${available}). Stale navigation — a prior delete removed the run beneath ${current}.`,
				);
			}
			extended.push([child.id, child.variant]);
			current = child.id;
		} else {
			// Non-U non-leaf: a run-internal node has exactly one child.
			if (children.length !== 1) {
				const variants = children.map((c) => c.variant).join(", ");
				throw new Error(
					`extendToLeaf: non-U node ${current} has ${children.length} children (variants: ${variants}); a run-internal node must have exactly one child (linear run).`,
				);
			}
			const child = children[0];
			extended.push([child.id, child.variant]);
			current = child.id;
		}
	}
	return extended;
}

/**
 * Partition a resolved path into turn runs: a run starts at each user(U)
 * node and ends before the next one. Returns [start, end) index pairs into
 * pathNodes. A malformed path (a run not starting at the U node) throws a
 * clear error — never a silent recovery.
 *
 * Plan 0043 / 0081 follow-up: a synthetic staleness-notice node sits at span
 * index 1 — the child of the run's U node, before the head (U → N → head) —
 * so a noticed run span [start, end) is [U, N, head, …]. `appendTurn` renders
 * the notice per its run_id (render.js): a chat-flow notice (run_id NULL) as
 * a standalone block between the user and assistant cards; a branch-flow
 * notice (run_id set) in-card.
 * @param {Array<Message>} pathNodes
 * @returns {Array<[number, number]>}
 */
function partitionRuns(pathNodes) {
	/** @type {Array<[number, number]>} */
	const runs = [];
	for (let start = 0; start < pathNodes.length; ) {
		const first = pathNodes[start];
		// Roles are specific (plan 0050): role alone identifies the U node.
		if (first.role !== "user") {
			throw new Error(
				`partitionRuns: path node ${start} (id=${first.id}) is not a user (U) node — a turn run must start at the U node (role=${first.role}, content_type=${first.content_type})`,
			);
		}
		let end = start + 1;
		while (end < pathNodes.length && pathNodes[end].role !== "user") {
			end++;
		}
		runs.push([start, end]);
		start = end;
	}
	return runs;
}

/**
 * A run is "keepable" for the partial-rebuild path (renderNavigation) only
 * if it is a shape the kept-id logic is known-correct for: a single `[U]`,
 * or `[U, (tool_use|tool_result)*, A(text)]` with NO synthetic nodes.
 * Anything with a synthetic (a notice, old- or new-shape) or any other
 * shape is NOT keepable and is rebuilt via the ladder (`appendTurnRobust`)
 * instead — this is what makes the kept ids (the U card + the final A
 * card) always match the DOM (plan 0082 Stage 1b).
 * @param {Array<Message>} runNodes — the run's nodes in path order.
 * @returns {boolean}
 */
function isKeepableRun(runNodes) {
	if (runNodes.length === 0) return false;
	for (const n of runNodes) if (n.role === "synthetic") return false;
	if (runNodes[0].role !== "user") return false;
	if (runNodes.length === 1) return true;
	const last = runNodes[runNodes.length - 1];
	if (last.role !== "assistant" || last.content_type !== "text") return false;
	for (let i = 1; i < runNodes.length - 1; i++) {
		if (
			runNodes[i].content_type !== "tool_use" &&
			runNodes[i].content_type !== "tool_result"
		)
			return false;
	}
	return true;
}

/**
 * Append the turn runs of a resolved path, starting at the run with index
 * `firstRun`, as top-level cards. No clearing — the caller owns the
 * container's prior contents. `start` is the ABSOLUTE index of the run's
 * head in pathNodes.
 * @param {Array<Message>} pathNodes
 * @param {number} firstRun
 */
function renderPathRuns(pathNodes, firstRun) {
	// Plan 0082 Stage 1b: a malformed region is NON-FATAL — appendTurnRobust
	// (render.js) is the robustness ladder: proper cards when well-formed,
	// an old-shape split (the run proper + the trailing notices) or a per-
	// node decomposition (full-content neutral boxes) otherwise, plus a thin
	// always-visible "rendered via fallback: <verbatim error>" annotation
	// whenever a fallback fired. The per-turn fallback lives INSIDE
	// appendTurnRobust (it never throws). A PARTITION failure cannot be
	// isolated further (no run boundaries — the ladder needs them), so it
	// keeps the Stage-1a whole-path diagnostic and returns.
	let runs;
	try {
		runs = partitionRuns(pathNodes);
	} catch (err) {
		appendTurnDiagnostic(pathNodes, err);
		return;
	}
	for (let i = firstRun; i < runs.length; i++) {
		const [start, end] = runs[i];
		appendTurnRobust(pathNodes.slice(start, end), true);
	}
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
 *
 * The sync path (edit ops / conversation switch) is a full rebuild from the
 * authoritative GET: clear + re-append every turn.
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

	// Plan 0115: the multi input bar is (re)derived per render pass — clear
	// it here; appendRunCard's C/R terminal branch re-shows it during this
	// pass iff the visible leaf is paused on ask_calibration call(s). This
	// is what makes the swap-out work for a resume to A (a resumed run
	// renders via tier 1 — appendTurn — which has NO C/R terminal signal).
	window.hideMultiInputBar();

	// If no messages at all, show empty state
	if (Object.keys(JD.state.messageById).length === 0) {
		return;
	}

	// Resolve the visible path to nodes (dense — a missing node is a
	// state bug). Plan 0082 Stage 1: non-fatal — it renders a loud inline
	// diagnostic (the active-path [id, variant] pairs — the node objects are
	// not fully available — plus the verbatim error) and returns; the primary
	// per-turn case is handled inside renderPathRuns.
	/** @type {Array<Message>} */
	const pathNodes = [];
	try {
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
	} catch (err) {
		appendTurnDiagnostic(JD.state.activePath, err);
		return;
	}

	renderPathRuns(pathNodes, 0);

	// If no messages were rendered, show error.
	if (JD.state.activePath.length === 0) {
		appendError("This conversation has no messages on the active path.");
	}

	// Plan 0123 Inc 3 (item A): the in-progress "…" is render-derived —
	// re-apply it iff a generation is in progress AND the visible tail is the
	// generating tail (a no-op otherwise; the append is idempotent).
	reapplyInProgressEllipsis();

	// Plan 0124 Inc 2 (S3): re-apply the just-revealed run border (render-
	// derived from JD.state.justSeenNodeIds; a no-op when nothing was just
	// marked seen).
	applyJustSeenBorders();
}

/**
 * Partial re-render for pure navigation (plan 0064 inc 2).
 *
 * On a switch-sibling navigation, node CONTENT is never stale (no fetch;
 * messageById is unchanged) — only the visible path and the badges change.
 * So: keep the DOM cards of the leading turns whose entire run is common to
 * the old and new paths (turn granularity — the reuse boundary is the end of
 * the last fully-common run), and rebuild only the diverging suffix. Kept
 * cards stay in place with their DOM-resident state (`<details>` open/closed)
 * and their listeners; the suffix is appended fresh by the same
 * appendTurnRobust path as renderTree. A missing kept card after removal is
 * a thrown contract violation — never a silent recovery.
 *
 * Plan 0082 Stage 1b (hybrid): keeping is CONSERVATIVE — a run is kept only
 * if `isKeepableRun` (no synthetic nodes), so the kept ids (the U card + the
 * final A card) always match the DOM. And the ENTIRE partial attempt
 * (resolve + partition + kept-ids + clear + verify + rebuild) is best-
 * effort: on the FIRST difficulty (any throw) it falls back to a FULL
 * renderTree rebuild — activePath is already updated by the caller, so
 * renderTree renders the correct new sibling, and it starts with
 * clearMessages(), wiping the half-cleared DOM of the failed attempt. The
 * fallback is LOUD (console.error with the error), never silent.
 * Well-formed conversations never reach the catch.
 * @param {Array<[string, number]>} oldPath
 * @param {Array<[string, number]>} newPath
 */
function renderNavigation(oldPath, newPath) {
	console.log("[renderNavigation] old path:", oldPath);
	console.log("[renderNavigation] new path:", newPath);

	// Plan 0115: the multi input bar is (re)derived per render pass — clear
	// it here; appendRunCard's C/R terminal branch re-shows it in the rebuilt
	// suffix iff the newly-visible leaf is paused on ask_calibration call(s)
	// (the paused run's card can never sit in the KEPT prefix — a variant
	// switch diverges at or before the C, so the C/R card is always rebuilt).
	window.hideMultiInputBar();

	// Nothing to keep or build.
	if (Object.keys(JD.state.messageById).length === 0) {
		clearMessages();
		return;
	}

	try {
		// Resolve the new path to nodes (same throw-on-missing contract as
		// renderTree — a missing node is a state bug).
		/** @type {Array<Message>} */
		const pathNodes = [];
		for (let i = 0; i < newPath.length; i++) {
			const msgId = newPath[i][0];
			const msg = JD.state.messageById[msgId];
			if (!msg) {
				throw new Error(
					`renderNavigation: new path node ${i} (id=${msgId}) not found in messageById`,
				);
			}
			pathNodes.push(msg);
		}

		// L = length of the common [id, variant] prefix of old and new path.
		let L = 0;
		while (
			L < oldPath.length &&
			L < newPath.length &&
			oldPath[L][0] === newPath[L][0] &&
			oldPath[L][1] === newPath[L][1]
		) {
			L++;
		}
		console.log("[renderNavigation] common prefix length L:", L);

		// A run [s, e) is KEPT iff its entire run lies within the common
		// prefix (e <= L) AND it is a shape the kept-id logic is known-
		// correct for (isKeepableRun — no synthetic nodes). Kept runs are a
		// leading prefix of the runs array; firstRun is the index of the
		// first non-kept run (runs.length when all are kept).
		const runs = partitionRuns(pathNodes);
		let firstRun = runs.length;
		/** @type {Set<string>} */
		const keptIds = new Set();
		for (let i = 0; i < runs.length; i++) {
			const [start, end] = runs[i];
			if (end <= L && isKeepableRun(pathNodes.slice(start, end))) {
				keptIds.add(pathNodes[start].id); // the user card
				// The assistant card (when the run has more than the U
				// node) carries its final A node's id as data-msg-id. A
				// kept run is guaranteed synthetic-free (isKeepableRun),
				// so `end - 1` is ALWAYS the final A (never a trailing
				// synthetic).
				const cardIdx = end - 1;
				if (cardIdx > start) {
					keptIds.add(pathNodes[cardIdx].id);
				}
			} else {
				firstRun = i;
				break;
			}
		}

		// Remove every top-level child whose data-msg-id is not a kept card
		// (strays — error bubbles, the validation panel — are removed too,
		// preserving today's wipe-of-strays behavior).
		clearMessagesExcept(keptIds);

		// Verify, don't assume: every kept card must still be a top-level
		// child of #messages — a missing kept card is a contract violation.
		const messagesEl = document.getElementById("messages");
		let keptInDom = 0;
		if (messagesEl) {
			for (const child of Array.from(messagesEl.children)) {
				const id = child.getAttribute("data-msg-id");
				if (id !== null && keptIds.has(id)) {
					keptInDom++;
				}
			}
		}
		if (keptInDom !== keptIds.size) {
			throw new Error(
				`renderNavigation: ${keptInDom} of ${keptIds.size} kept cards are missing from #messages after removal (kept ids: ${[...keptIds].join(", ")}) — a contract violation`,
			);
		}

		// Rebuild only the diverging suffix (via the ladder —
		// renderPathRuns' appendTurnRobust).
		renderPathRuns(pathNodes, firstRun);

		// If no messages were rendered, show error.
		if (newPath.length === 0) {
			appendError("This conversation has no messages on the active path.");
		}

		// Plan 0123 Inc 3 (item A): re-apply the render-derived in-progress
		// "…" (the catch fallback lands in renderTree, which re-applies too).
		reapplyInProgressEllipsis();

		// Plan 0124 Inc 2 (S3): re-apply the just-revealed run border (same
		// render-derived pattern; the catch fallback re-applies it via
		// renderTree).
		applyJustSeenBorders();
	} catch (err) {
		// Plan 0082 Stage 1b (hybrid): the first difficulty — any throw —
		// aborts the partial attempt and rebuilds the whole path. LOUD,
		// never silent.
		console.error(
			"[renderNavigation] partial rebuild failed; falling back to full rebuild:",
			err,
		);
		renderTree();
	}
}

/**
 * Plan 0123 Inc 3 (item A): re-apply the in-pane "…" after a re-render.
 *
 * The in-progress ellipsis is a RENDER-DERIVED indicator: a function of
 * (generation in progress) AND (the visible tail is the generating tail) —
 * not of events. The event-driven paths (the provider-activity signal moment,
 * placeRelayedRow's per-row append) cover the streaming case, but a
 * NAVIGATION re-render during generation (a ◀/▶ switch-sibling) rebuilds the
 * pane and drops the block; this re-applies it at the render chokepoints —
 * the success paths of renderTree and renderNavigation (the catch fallback
 * lands in renderTree, so it is covered).
 *
 * Gated on RUN IDENTITY (plan 0131 DD1/DD2): the visible tail must belong
 * to the run the conversation is generating —
 * `JD.state.activeGenerationRun[convId].runId` (set at the op's adoption;
 * stable across promotion). The pre-0131 max-variant proxy (the tail is the
 * max, and only, sibling under ITS OWN branch point) was trivially true for
 * any single-variant tail — the reported ghost (an unrelated branch's leaf
 * got a "…" after a sibling switch at an ANCESTOR run). No record (the
 * pre-adoption window) → no re-apply: the event-driven status append owns
 * that window.
 *
 * Window-exported (plan 0123 Inc 6, X6): in addition to the render chokepoints
 * above, the attach-replay `status` path in generations.js routes through it
 * (instead of the unconditional appendInProgressEllipsis) so a re-attach that
 * replays a provider-activity signal re-derives the ellipsis from the current
 * render + location rather than appending blindly.
 */
function reapplyInProgressEllipsis() {
	const openConvId = window.openConversationId();
	if (openConvId === null || !window.isConversationGenerating(openConvId)) {
		return;
	}
	// Plan 0131 (DD1/DD2): the run identity — WHICH run is generating, not
	// just whether the conversation is. No record (the pre-adoption window)
	// → no re-apply (the event-driven status append owns that window).
	const record = JD.state.activeGenerationRun[openConvId];
	if (!record) return;
	const tailPair = JD.state.activePath[JD.state.activePath.length - 1];
	if (!tailPair) return;
	const tail = JD.state.messageById[tailPair[0]];
	if (!tail) return;
	if (isBranchingPoint(tail)) {
		// Case 1: the childless branching-point tail (the anchor U, or the
		// user-run N) must BE the generating run's branch point.
		const head = JD.state.messageById[record.runId.slice(2)];
		if (!head) return;
		try {
			const { anchor, topmost } = resolveRunAnchor(head);
			const branchPoint = branchPointOf(anchor, topmost);
			if (branchPoint.id === tail.id) {
				window.appendInProgressEllipsis();
			}
		} catch (err) {
			// Cosmetic chrome must never break a render that already
			// succeeded — log loudly, skip the block.
			console.error(
				"[reapplyInProgressEllipsis] run-anchor resolution failed (skipped):",
				err,
			);
		}
		return;
	}
	// Case 2: the tail must be a member of the GENERATING run. A run is a
	// linear chain, so a matching run_id means the visible tail is the run's
	// current committed leaf (pre-promotion: the provisional head — the same
	// id post-promotion, the backend reuses it at persist_head).
	if (tail.run_id && tail.run_id === record.runId) {
		window.appendInProgressEllipsis();
	}
}

/**
 * Resolve a run's BRANCH ANCHOR — the U (user) node the run branches from —
 * plus the run's TOPMOST node (plan 0078 F1: the shared run-anchor
 * resolution).
 *
 * Run membership is keyed on run_id (plan 0078 F4 — the run id is a first-
 * class citizen), never on structural inference (head → parent → assume U):
 * a run is its head (variant 1, run_id = 'r_' + head id), the tool_use/
 * tool_result members, the final text node, AND — for a branch-flow
 * staleness notice (plan 0078 B) — the synthetic notice N between the U
 * node and the head (U → N → head), which carries the run's run_id. A
 * chat-flow staleness notice (0081 follow-up) is NOT a run member (run_id
 * NULL) but still sits between the U node and the head (U → N → head): the
 * walk passes through it by ROLE (synthetic) to reach the U anchor.
 *
 * Resolution: start at the head's parent and walk up while the parent is a
 * run member (parent.run_id === the head's run_id) OR a synthetic notice
 * (the chat-flow case, where the notice carries no run_id) — the last node
 * stepped through is the run's TOPMOST node T (the head itself for a plain
 * run; the notice N for a noticed run, branch- or chat-flow). The walk ends
 * at the anchor, which MUST be a user node — anything else, or a missing
 * node, is corruption: throw loudly, never a fallback.
 *
 * Consequences (the "current" state at the branch point): the run's
 * current variant at the anchor is T.variant (only the anchor's children
 * carry dense variants — run-internal members are the 0 sentinel); the
 * siblings at the branch point are the anchor's children (heads and
 * notices alike — all variants); navigation writes bvcv under the anchor.
 * @param {Message} head — the run head (variant 1, run_id = 'r_' + head id)
 * @returns {{ anchor: Message, topmost: Message }} the U node the run
 * branches from, and the run's topmost node (N for a noticed run — branch-
 * or chat-flow — the head for a plain run).
 */
function resolveRunAnchor(head) {
	const runId = head.run_id;
	if (!runId) {
		throw new Error(
			`resolveRunAnchor: head ${head.id} has no run_id — a run head is the run's identity (contract violation)`,
		);
	}
	const firstParentId = head.parent_id;
	if (!firstParentId) {
		throw new Error(
			`resolveRunAnchor: run head ${head.id} (run ${runId}) has no parent — a run must hang from a U node (corruption)`,
		);
	}
	let anchor = JD.state.messageById[firstParentId];
	if (!anchor) {
		throw new Error(
			`resolveRunAnchor: run head ${head.id} (run ${runId})'s parent ${firstParentId} is not in messageById (corruption)`,
		);
	}
	// Walk up through run members (same run_id) AND through a synthetic
	// notice (chat-flow, run_id NULL) — the last node stepped through is the
	// run's topmost node (the dense-variant carrier at the anchor).
	let topmost = head;
	while (anchor.run_id === runId || anchor.role === "synthetic") {
		topmost = anchor;
		const nextId = anchor.parent_id;
		if (!nextId) {
			throw new Error(
				`resolveRunAnchor: run member ${anchor.id} (run ${runId}) has no parent — the run's span has no U node above it (corruption)`,
			);
		}
		const next = JD.state.messageById[nextId];
		if (!next) {
			throw new Error(
				`resolveRunAnchor: run member ${anchor.id} (run ${runId})'s parent ${nextId} is not in messageById (corruption)`,
			);
		}
		anchor = next;
	}
	if (anchor.role !== "user") {
		throw new Error(
			`resolveRunAnchor: run ${runId}'s branch anchor ${anchor.id} has role=${anchor.role} — must be a user (U) node (corruption)`,
		);
	}
	return { anchor, topmost };
}

/**
 * Is `node` a BRANCHING POINT — a node whose children are SIBLING RUNS (the
 * dense-variant carriers)? (Internal helper — not window-exported, mirroring
 * `partitionRuns`'s precedent.) Two shapes: a U node, or a USER-RUN N — the
 * synthetic direct child of a U whose run_id is the head-reference token
 * `'r_' + U.id` (the user-run member discriminator, plan 0102 DD3).
 * Frontend mirror of the backend's `is_branching_point` (bvcv.rs).
 * @param {Message} node
 * @returns {boolean}
 */
function isBranchingPoint(node) {
	if (node.role === "user") return true;
	if (node.role !== "synthetic") return false;
	const parent = node.parent_id
		? JD.state.messageById[node.parent_id]
		: undefined;
	return (
		parent !== undefined &&
		parent.role === "user" &&
		node.run_id === `r_${parent.id}`
	);
}

/**
 * The run's BRANCH POINT — the node whose children are the run's SIBLING
 * RUNS (all variants): the ANCHOR U for most runs (plan 0078 F1), EXCEPT the
 * first-class user run (plan 0102 DD3), whose branch point is the USER-RUN N
 * — the synthetic direct child of the anchor U whose run_id is the
 * head-reference token `'r_' + U.id` (the user-run member discriminator, the
 * frontend mirror of the backend's `is_branching_point`). DD3 moved the
 * branch point from the U to that N: the sibling assistant runs hang under
 * the N (the U's only child is the N itself), so the sibling set, the
 * variant badge and the navigation all key on the N's children.
 *
 * `topmost` is always a direct child of `anchor` (the resolveRunAnchor walk
 * terminates there), so the discriminator is well-defined. Non-user-run
 * shapes (plain runs, branch-flow and chat-flow notices) return the anchor U
 * unchanged — the pre-DD3 behavior.
 * @param {Message} anchor — the run's anchor U (resolveRunAnchor's result)
 * @param {Message} topmost — the run's topmost node (resolveRunAnchor's result)
 * @returns {Message} the branch point (the anchor U, or the user-run N)
 */
function branchPointOf(anchor, topmost) {
	return isBranchingPoint(topmost) ? topmost : anchor;
}

/**
 * The run's DENSE-VARIANT CARRIER AT the branch point (plan 0103): the
 * branch point's child that roots the run's span — the node whose
 * `parent_id` is `branchPoint.id`, reached by walking the parent chain up
 * from `head`. Subsumes the old `branchPoint === anchor ? topmost : head`
 * ternary for every shape: `topmost` (the head, or the branch-flow
 * notice) for most runs, the HEAD for a user run (whose topmost is the
 * user-run N, not the carrier), the STALENESS NOTICE for a DD5 run
 * (plan 0103: U → N_user → N_stal → head — the carrier is N_stal, neither
 * the topmost N_user nor the head). Throws on a broken chain or a cycle —
 * no fallbacks (the walk terminates on a well-formed tree).
 * @param {Message} head — the run head (variant 1, run_id = 'r_' + head id)
 * @param {Message} branchPoint — the run's branch point (branchPointOf)
 * @returns {Message} the branch point's child that roots the run's span
 */
function variantCarrierOf(head, branchPoint) {
	let current = head;
	const seen = new Set();
	while (true) {
		if (seen.has(current.id)) {
			throw new Error(
				`variantCarrierOf: cycle in the parent chain at ${current.id} — the message graph is not a tree (corruption)`,
			);
		}
		seen.add(current.id);
		if (current.parent_id === branchPoint.id) return current;
		const parent = current.parent_id
			? JD.state.messageById[current.parent_id]
			: undefined;
		if (!parent) {
			throw new Error(
				`variantCarrierOf: node ${current.id} has no parent in messageById and the chain never reached the branch point ${branchPoint.id} — contract violation`,
			);
		}
		current = parent;
	}
}

/**
 * Plan 0124 Inc 2 (S2): does the subtree rooted at `nodeId` contain ANY
 * unseen node? A pure rendering projection over the per-node `unseen` flags
 * (mapped from the wire) + the tree structure — no client-side seen-state
 * bookkeeping. The S2 compass (the branch badge's ◀/▶ arrows) takes the
 * unseen dot's blue iff the siblings in that direction root such a subtree.
 * @param {string} nodeId — the subtree root (a sibling of the viewed run)
 * @returns {boolean} true iff any node in the subtree is unseen
 */
function subtreeHasUnseen(nodeId) {
	const start = JD.state.messageById[nodeId];
	if (!start) return false;
	const stack = [start];
	while (stack.length > 0) {
		// pop() types as `JDMessage | undefined` (the lib typing); on a
		// non-empty stack it is always defined — the guard is type-level.
		const node = stack.pop();
		if (!node) continue;
		if (node.unseen) return true;
		const children = JD.state.childrenByParent.get(node.id);
		if (children) {
			for (const child of children) stack.push(child);
		}
	}
	return false;
}

/**
 * Plan 0124 Inc 2 (S3), re-scoped by 0124 Inc 4, live-run-guarded by 0124
 * Inc 6: the DOM card ids the just-revealed border belongs on. The border
 * marks NEW ASSISTANT CONTENT only — a user decision (2026-10-31) that
 * SUPERSEDES the plan's "the RUN containing a just-revealed node" wording
 * (which bordered the user's own card too): each just-seen node maps to the
 * flat `div.message[data-msg-id]` children of `#messages`, each keyed by a
 * NODE id (the assistant card = the run's terminal node on the active path).
 *
 * Per just-seen node:
 * - no run_id (a U node) → NO card (the user's own card is not new assistant
 *   content).
 * - a user-RUN member (plan 0102 DD3): the head is the U node itself (a
 *   user-run N's run_id is `'r_' + U.id`) → NO card (same rule — the user's
 *   own content).
 * - an assistant-RUN member → ONLY the run's terminal card on the active path
 *   (the card that displays the run — its final node), UNLESS the run is
 *   LIVE (the 0124 Inc 6 guard, below). The anchor U card is deliberately NOT
 *   bordered (the 0124 Inc 4 scope).
 *
 * 0124 Inc 6 — the LIVE-RUN guard: S3 is a just-REVEALED signal. A run that
 * is still live is not revealed-yet, so its just-seen nodes get NO card even
 * though the wire's just_seen reports them — the suppression is CHROME, not
 * data (the wire stays the raw DB truth; the backend characterization tests
 * pin that premise). Two clauses:
 * (1) ANY member of the run is provisional (the not-yet-promoted head) → the
 *     run is live — UNCONDITIONAL, the bit alone suffices (a lingering
 *     provisional node means the run never revealed, whatever the bits say).
 * (2) The run's terminal card IS the LEAF of the active path AND the open
 *     conversation is generating (`inflightGenerations` = this session's
 *     ops, OR `activeGenerations` = the server's set, which survives a
 *     reload) — the run's tail is the generating tail (a multi-round run
 *     after its provisional was promoted). A NON-leaf terminal (a completed
 *     intermediate run on the path) is revealed content — it keeps the border.
 * Ordering property (why no separate terminal-cycle flag is needed): at
 * onGenerationTerminal (generations.js) the generation bits are cleared only
 * AFTER the terminal persistViewNow/syncConversation awaits — so during the
 * terminal flush the just-completed run still reads as live and its flash is
 * suppressed by clause (2); the border never flashes at the moment of
 * completion (the next bits-cleared view flush re-derives it, if due).
 * @returns {Set<string>} the card ids (node ids) to border
 */
function justSeenCardIds() {
	const cardIds = new Set();
	// 0124 Inc 6: the open conversation's generation bits (the clause-(2)
	// gate) + the active path's leaf id, read once for the whole pass.
	const openConvId = window.openConversationId();
	const generating =
		openConvId !== null &&
		(JD.state.inflightGenerations[openConvId] === true ||
			JD.state.activeGenerations[openConvId] === true);
	const leafPair = JD.state.activePath[JD.state.activePath.length - 1];
	const leafId = leafPair ? leafPair[0] : null;
	for (const nodeId of JD.state.justSeenNodeIds) {
		const node = JD.state.messageById[nodeId];
		if (!node) continue;
		if (!node.run_id) {
			// A U node: no card (0124 Inc 4 — new assistant content only).
			continue;
		}
		const head = JD.state.messageById[node.run_id.slice(2)];
		if (!head) continue;
		if (head.role === "user") {
			// A user-RUN member (plan 0102 DD3): no card (0124 Inc 4 — the
			// user's own content, not new assistant content).
			continue;
		}
		// An assistant-RUN member: ONLY the run's terminal card on the active
		// path (the card that shows the run — its final node). The anchor U
		// card is deliberately not bordered (0124 Inc 4).
		/** @type {string | null} */
		let terminalId = null;
		for (const [pathId] of JD.state.activePath) {
			const m = JD.state.messageById[pathId];
			if (m && m.run_id === node.run_id) terminalId = pathId;
		}
		if (!terminalId) continue;
		// 0124 Inc 6: the LIVE-RUN guard — clause (1) unconditional, clause
		// (2) gated on the open conversation generating.
		if (
			Object.values(JD.state.messageById).some(
				(m) => m.run_id === node.run_id && m.provisional,
			) ||
			(generating && terminalId === leafId)
		) {
			continue;
		}
		cardIds.add(terminalId);
	}
	return cardIds;
}

/**
 * Plan 0124 Inc 2 (S3): (re)apply the just-revealed run border. Render-
 * derived (mirrors reapplyInProgressEllipsis): a pure function of
 * JD.state.justSeenNodeIds + the rendered cards — toggled with a FORCE arg,
 * so it also CLEARS the border on cards that no longer qualify (the re-render
 * after an unchanged-path re-sync, whose just_seen is empty, falls it off).
 * Called from the render chokepoints (renderTree / renderNavigation) and
 * from the navigation flush's response (branching.js).
 */
function applyJustSeenBorders() {
	const messagesEl = document.getElementById("messages");
	if (!messagesEl) return;
	const cardIds = justSeenCardIds();
	for (const child of Array.from(messagesEl.children)) {
		const id = child.getAttribute("data-msg-id");
		if (id === null) continue;
		child.classList.toggle("just-seen-run", cardIds.has(id));
	}
}

window.buildTree = buildTree;
window.extendToLeaf = extendToLeaf;
window.renderTree = renderTree;
window.renderNavigation = renderNavigation;
window.resolveRunAnchor = resolveRunAnchor;
window.branchPointOf = branchPointOf;
window.variantCarrierOf = variantCarrierOf;
window.isKeepableRun = isKeepableRun;
window.reapplyInProgressEllipsis = reapplyInProgressEllipsis;
// Plan 0124 Inc 2: the S2 compass projection (render_core.js's branch badge)
// and the S3 just-revealed run border (the render chokepoints + branching.js's
// navigation flush).
window.subtreeHasUnseen = subtreeHasUnseen;
window.applyJustSeenBorders = applyJustSeenBorders;
