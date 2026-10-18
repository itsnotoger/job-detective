/// <reference path="./global.d.ts" />

/**
 * DOM rendering (ladder): the robustness ladder — `appendTurnRobust` (the
 * entry point: recognized user run → well-formed appendTurn → old-shape
 * split → run-aware decomposition), `splitTrailingSynthetics` (tier 2), and
 * `markFallbackMessages` (the dev-only per-message fallback mark). Loaded
 * after render_core.js (messagesDiv, plainTextBlocks), render_turn.js
 * (appendMessage, appendTurn) and render_cards.js (appendNeutralBox,
 * appendRunCard, appendUserRun); render_notices.js loads after this file
 * (appendNotice is called at runtime, inside function bodies).
 */

/**
 * Split a run into `{ proper, trailing }` where `trailing` is the run's
 * trailing synthetic node(s) — the OLD-SHAPE staleness notice (pre-0081
 * data: run_id NULL, parented under the assistant, sitting AFTER the final
 * A) — and `proper` is everything before them. The run proper of an
 * old-shape run is itself a well-formed run (`[U, …, A]`), so it renders via
 * `appendTurn` as a proper assistant card (plan 0082 Stage 1b, ladder tier 2).
 * Returns null when there is nothing to split (no trailing synthetic, an
 * all-synthetic degenerate run) or the run proper is not an assistant-ending
 * candidate for `appendTurn` (it needs at least `[U, …, A]`).
 * @param {Array<Message>} run — the region's nodes in path order.
 * @returns {{ proper: Array<Message>, trailing: Array<Message> } | null}
 */
function splitTrailingSynthetics(run) {
	let k = run.length - 1;
	while (k >= 0 && run[k].role === "synthetic") k--;
	if (k === run.length - 1) return null; // no trailing synthetic
	if (k < 0) return null; // all synthetic (degenerate)
	const proper = run.slice(0, k + 1);
	if (proper.length < 2) return null; // needs at least [U, A]
	if (proper[0].role !== "user") return null;
	if (proper[proper.length - 1].role !== "assistant") return null;
	return { proper, trailing: run.slice(k + 1) };
}

/**
 * Mark every message rendered via the ladder's tier 2/3 (plan 0082 Stage 1b)
 * with a subtle floating icon in its bottom-right corner (DEVELOPER-MODE ONLY,
 * user decision 2026-09-23): the "rendered via fallback" signal is a
 * per-message mark, not a whole-region bar — whatever amount of messages the
 * fallback tier produced each carry the icon. The thrown error is preserved
 * VERBATIM in each icon's `title` tooltip (subtle, hover, dev-only) — never
 * obfuscated, but no longer a loud bar.
 *
 * `startCount` is `messagesDiv.children.length` captured BEFORE the fallback
 * tier rendered; the newly-appended `.message` children (from `startCount` to
 * the current end) are exactly the affected ones. In normal (user) mode it
 * emits no DOM at all — never confuse the user. Each icon is a child of its
 * message card, not a top-level child of `#messages`, so the flat
 * `data-msg-id` model (which `clearMessagesExcept` and the kept-card verify
 * depend on) is untouched.
 * @param {number} startCount — child count before the fallback tier rendered.
 * @param {unknown} err — the thrown value, shown verbatim in each icon's title.
 */
function markFallbackMessages(startCount, err) {
	// Developer-mode gate: no DOM in normal mode (never confuse the user).
	if (!JD.state.developerMode) return;
	const errorText = `rendered via fallback: ${
		err instanceof Error ? err.message : String(err)
	}`;
	const children = messagesDiv.children;
	for (let i = startCount; i < children.length; i++) {
		const el = children[i];
		if (!el.classList.contains("message")) continue;
		const icon = document.createElement("span");
		icon.className = "render-fallback-icon";
		icon.title = errorText;
		el.appendChild(icon);
	}
}

/**
 * Robustness ladder entry point (plan 0082 Stage 1b) — render ONE turn run,
 * never throwing, always showing what's there:
 *
 * 0. USER RUN (RECOGNIZED, not a fallback — plan 0102; origin 0099 inc 7
 *    N4/B): a `[U, N]` region — a U node whose only child is the user-run
 *    notice, whose `run_id` is either `'r_' || U.id` (the first-class run
 *    member, plan 0102 DD1 Option B) or NULL (the legacy chat-flow user turn,
 *    pre-0102 data) — renders via `appendUserRun`: a chrome-LESS user card (the
 *    U, every mode) + the user-run N block (DEVELOPER-MODE ONLY, indented under
 *    the U, carrying the LEAF chrome: Delete + Continue) — with NO fallback
 *    icon. It is handled BEFORE the tiers below (appendTurn throws for it, so
 *    it is not a tier-1 shape). A `[U, N]` with ANY OTHER `run_id` (e.g. the
 *    0016-backfill `'r_' || N.id` artifact) is NOT claimed here — it falls
 *    through to the ladder, where the fallback tier fires and marks it (the
 *    last line of defense, plan 0082 — Bug D).
 * 1. WELL-FORMED — `appendTurn` (proper cards: badge + switch +
 *    tool-activity folding). Includes the continued user run `[U, N, A...]`
 *    (plan 0102 Increment 5): the user-run unit via `appendUserRun`, the
 *    assistant run as a normal card.
 * 2. OLD-SHAPE SPLIT — the run ends on trailing misplaced synthetic(s)
 *    (pre-0081 data: run_id NULL, assistant-parented) with a valid
 *    assistant before them: `splitTrailingSynthetics` yields the run proper
 *    `[U, …, A]`, which is itself a valid run — render it via `appendTurn`
 *    (a proper assistant card), then each trailing synthetic via
 *    `appendNotice` (a standalone notice, dev-gated as normal notices).
 * 3. RUN-AWARE DECOMPOSITION (the ultimate fallback, plan 0099 inc 6) — a
 *    region that starts on a U node renders the U as a user card
 *    (`appendMessage`) and the rest of the run as ONE assistant card
 *    (`appendRunCard` — a mirror of `appendTurn`: mid-run C/R nodes as
 *    chrome-LESS activity entries, an intermediate (truncated) A as a plain
 *    paragraph, the card chrome attached ONLY to the run's real terminal
 *    leaf — an assistant (full chrome) or a C/R terminal (a run in progress:
 *    Continue + Delete, Edit/Fork suppressed). A chat-flow notice renders
 *    standalone (`appendNotice`); a region with no
 *    leading U (degenerate) falls back to per-node neutral boxes
 *    (`appendNeutralBox`).
 *
 * Whenever a fallback (tier 2 or 3) was used, `markFallbackMessages` tags each
 * message the fallback tier rendered with a subtle corner icon (the thrown
 * error verbatim in the `title` tooltip) — the "repair path fired" signal.
 * DEVELOPER-MODE ONLY (see markFallbackMessages): in normal mode the region
 * shows only its content, in developer mode the per-message icons stay.
 * @param {Array<Message>} run — the region's nodes in path order.
 * @param {boolean} onPath — whether this run is on the active path.
 */
function appendTurnRobust(run, onPath) {
	// USER RUN (plan 0102 — a first-class run type; origin plan 0099 inc 7
	// N4/B): a `[U, N]` region — a U node whose only child is the user-run
	// notice — is a RECOGNIZED shape (not a fallback): it renders via
	// `appendUserRun` — a chrome-LESS user card (the U) + the user-run N block
	// (dev-gated AS A WHOLE, indented under the U) carrying the LEAF chrome
	// (Delete + Continue) — with NO fallback icon. `appendTurn` throws for it
	// (the final node is the synthetic N, not an assistant), so handle it
	// BEFORE the tier-1 attempt. The N's `run_id` discriminates the two shapes
	// of the user run:
	//   - `run_id === 'r_' || U.id` — the FIRST-CLASS user run (plan 0102 DD1
	//     Option B): N is the run MEMBER, carrying the head-reference token
	//     that points at the U node (the run's head / branch point).
	//   - `run_id === null` — the LEGACY chat-flow user turn (pre-0102 data):
	//     the same logical `[U, N]` unit, with N as a run-boundary node.
	// Both are the user run and render identically via `appendUserRun` (the
	// unit's chrome keys on the N leaf). A 2-node `[U, N]` with ANY OTHER
	// `run_id` (e.g. the 0016-backfill `'r_' || N.id` artifact, or a branch-
	// flow notice with no head) is a shape the user-run recognizer does NOT
	// claim — it falls through to the ladder below, where the fallback tier
	// fires and marks it (the last line of defense, plan 0082 — Bug D).
	if (
		run.length === 2 &&
		run[0].role === "user" &&
		run[1].role === "synthetic" &&
		(run[1].run_id === null || run[1].run_id === `r_${run[0].id}`)
	) {
		appendUserRun(run[0], run[1], onPath);
		return;
	}
	// Tier 1: well-formed → proper cards (unchanged behavior).
	try {
		appendTurn(run, onPath);
		return;
	} catch (err) {
		// Tier 2: old-shape split — trailing misplaced synthetic(s) with a
		// valid assistant before them.
		const split = splitTrailingSynthetics(run);
		if (split) {
			const startCount = messagesDiv.children.length;
			try {
				appendTurn(split.proper, onPath);
				for (const s of split.trailing) appendNotice(s);
				markFallbackMessages(startCount, err);
				return;
			} catch (_err2) {
				// The run proper is ALSO malformed (and may have appended the
				// user card before throwing) → fall through to tier 3.
			}
		}
		// Tier 3: run-aware decomposition (the ultimate fallback).
		// Re-capture right before rendering: if tier 2's appendTurn threw
		// after appending its user card, that orphan is already in the DOM —
		// the icons go on the tier-3 cards (the ones that actually render),
		// not the orphan.
		//
		// Run-aware (plan 0099 inc 6): a region that starts on a U (user) node
		// renders the U as a user card and the REST OF THE RUN as ONE assistant
		// card via `appendRunCard` — a mirror of `appendTurn` (the source of
		// truth): mid-run C/R nodes as chrome-LESS activity entries, an
		// intermediate (truncated) A as a plain paragraph, and the card chrome
		// attached ONLY to the run's real terminal leaf (an assistant — the
		// branchable leaf, full chrome; a C/R terminal is a run in progress —
		// Continue + Delete, Edit/Fork suppressed). A
		// chat-flow notice (run_id NULL, span index 1) renders STANDALONE
		// (`appendNotice`, between the user and assistant cards) and is
		// excluded from the card; a branch-flow notice (run_id set) is the
		// card's first member. A region with NO leading U (degenerate) falls
		// back to per-node neutral boxes (`appendNeutralBox`).
		const startCount = messagesDiv.children.length;
		if (run[0].role === "user") {
			// The user-run notice, at span index 1 (mirrors `appendTurn`).
			const notice =
				run.length >= 3 && run[1].role === "synthetic" ? run[1] : null;
			// Plan 0102: FIRST-CLASS user run — N's run_id points at the U
			// (the head-reference token). Tier-1 renders this shape via
			// `appendUserRun` (render.js:755). This in-progress run threw in
			// tier-1 (its terminal is a C/R tool node, not the final A), so
			// reproduce that split HERE: the U + kind N render as the user-run
			// unit, and the rest of the run renders as its own in-progress
			// assistant card. Without this the kind N (run_id = r_U, non-null)
			// is mis-classified as a branch-flow notice and crammed into the
			// assistant card below.
			const isUserRunNotice =
				notice !== null && notice.run_id === `r_${run[0].id}`;
			const isBranchNotice =
				notice !== null && notice.run_id !== null && !isUserRunNotice;
			let cardMembers;
			if (isUserRunNotice) {
				appendUserRun(run[0], notice, onPath);
				cardMembers = run.slice(2);
			} else {
				appendMessage(
					"user",
					run[0].content_type,
					run[0].content,
					run[0].id,
					onPath,
				);
				if (notice && !isBranchNotice) {
					// Chat-flow notice: a standalone block between the user card
					// and the assistant card — excluded from the card's members.
					appendNotice(notice);
					cardMembers = run.slice(2);
				} else {
					// A branch-flow notice (if present) is the card's first member;
					// otherwise the run members begin right after the U node.
					cardMembers = run.slice(1);
				}
			}
			if (cardMembers.length > 0) {
				appendRunCard(cardMembers, onPath);
			}
		} else {
			// Degenerate (no leading U) — per-node neutral boxes (the ultimate
			// per-node fallback).
			for (const node of run) {
				if (node.role === "user") {
					appendMessage(
						"user",
						node.content_type,
						node.content,
						node.id,
						onPath,
					);
				} else if (node.role === "synthetic") {
					appendNotice(node);
				} else {
					appendNeutralBox(node, onPath);
				}
			}
		}
		markFallbackMessages(startCount, err);
	}
}

window.splitTrailingSynthetics = splitTrailingSynthetics;
window.markFallbackMessages = markFallbackMessages;
window.appendTurnRobust = appendTurnRobust;
