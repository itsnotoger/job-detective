/**
 * render_turn.d.ts — turn rendering (render_turn.js).
 *
 * Single-message cards (appendMessage) and full turn rendering (appendTurn).
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// Render (render_turn.js)
/**
 * Render ONE message node as a card: `user` → the user card; `assistant` →
 * the assistant card (run badge, stale indicator, Edit/Branch/Fork/Delete
 * actions — the run chrome is resolved from `messageId` inside, plan 0050).
 * A `tool_use`/`tool_result` role is NEVER a standalone card — it throws;
 * render it as an activity entry inside its turn's assistant card via
 * `appendTurn`.
 * @returns the rendered node's id.
 */
declare function appendMessage(
	role: JDRole,
	contentType: string,
	blocks: Array<JDContentBlock>,
	messageId: string,
	onPath?: boolean,
): string;
/**
 * Render ONE turn (render-as-assy, plan 0041 Phase 3). The run is either
 * `[U]` — a childless U (user) node whose turn's final assistant state was
 * deleted (it is a leaf; the viewed path ends at the question), rendered as
 * just the user card — or `[U, …, A]`: `run[0]` must be the U (user) node
 * (rendered as the user card) and `run[run.length - 1]` the final A
 * (assistant) node; every node between must be a tool_use (C) or tool_result
 * (R) node, the synthetic staleness notice at span index 1, or a
 * token-limit-truncated assistant (text) node immediately followed by its
 * synthetic truncation notice (plan 0099 auto-continue) (roles are specific —
 * plan 0050). For `[U, …, A]`, everything after the user node renders as ONE
 * assistant card: a collapsible activity section (the tool nodes' blocks in
 * order) + the final text; actions are keyed on the final assistant node's
 * id. A malformed run shape throws a clear error — never a silent recovery.
 *
 * 0043 / 0081 follow-up (staleness notice): a run span carries its synthetic
 * staleness notice at span index 1 — the child of the U node, before the head
 * (`[U, N, …, A]`). The placement is decided by the notice's run_id: a CHAT-
 * flow notice (run_id NULL — a separate run-boundary node, NOT a run member)
 * renders as a standalone amber block BETWEEN the user and assistant cards
 * (via `appendNotice`, hidden entirely in normal mode); a BRANCH-flow notice
 * (run_id set — a RUN MEMBER, plan 0078 F4) renders INSIDE the assistant card
 * as the card's FIRST member (plan 0078 F2, hidden entirely in normal mode).
 * A missing/mismatching run_id on a branch-flow notice (or its child head) is
 * a thrown contract violation, no fallback. Both are excluded from the
 * tool-node validation/pairing. There are no trailing synthetics (the 0081
 * follow-up moved the notice before the head).
 *
 * plan 0099 auto-continue: when the run hit the token limit, the backend
 * re-invokes the LLM in the SAME run, injecting a synthetic truncation notice
 * (a RUN MEMBER, run_id set) under the truncated assistant. The interior is
 * `[U, C/R …, A_trunc, N, …, A]` where each `A_trunc` is a
 * token-limit-truncated assistant (text) node (`isTruncatedStopReason`)
 * immediately followed by its synthetic notice `N` (both run members, same
 * run_id, parent-chained). `appendTurn` renders that whole run as ONE
 * assistant card: the tool nodes as activity entries, each truncated A's text
 * as a plain paragraph (identical to the final A's text), each truncation
 * notice as an in-card notice (dev-gated) — the auto-continue turn reads as
 * ONE continuous assistant message. A truncated A not immediately followed by
 * its notice (or a non-truncated assistant mid-run) is a thrown contract
 * violation, no fallback.
 * @param run — the turn's nodes in path order (`[U]`, `[U, …, A]`, `[U, N,
 * …, A]` with a synthetic staleness notice at span index 1 (chat-flow:
 * run_id NULL, standalone; branch-flow: run_id set, in-card), or the
 * auto-continue form `[U, C/R …, A_trunc, N, …, A]`).
 * @param onPath — whether this turn is on the active path.
 * @returns the run's terminal node's id — the final assistant node (the
 * branchable leaf) for `[U, …, A]`, the U node itself for `[U]`.
 */
declare function appendTurn(run: Array<Message>, onPath: boolean): string;

// --- Window augmentation (render turn) ---
declare interface Window {
	// Render (render_turn.js)
	appendMessage(
		role: JDRole,
		contentType: string,
		blocks: Array<JDContentBlock>,
		messageId: string,
		onPath?: boolean,
	): string;
	appendTurn(run: Array<Message>, onPath: boolean): string;
}
