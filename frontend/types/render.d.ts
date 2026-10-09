/**
 * render.d.ts — message rendering (render.js).
 *
 * Card/turn rendering, the robustness ladder, and the `#messages` container.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// Render
/**
 * The `#messages` container — looked up once at load in render.js and shared
 * by render_notices.js (loaded after render.js, which must therefore load
 * first). Declared non-null to match render.js's cast; when `#messages` is
 * missing both files' guards log it and stub the window globals (rendering
 * disabled — the const is never dereferenced).
 */
declare const messagesDiv: HTMLDivElement;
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
/**
 * Robustness ladder entry point (plan 0082 Stage 1b) — render ONE turn run,
 * never throwing, always showing what's there: a `[U, N]` USER RUN (a U node
 * whose only child is a chat-flow notice, run_id NULL — plan 0099 inc 7,
 * N4/B) → ONE proper user-styled card keyed on the N (the leaf) with leaf-keyed
 * chrome (Delete; Continue dev-gated), NO fallback icon; well-formed →
 * `appendTurn` (proper cards); old-shape (trailing misplaced synthetic(s) with
 * a valid assistant before them) → the run proper via `appendTurn` + each
 * trailing synthetic via `appendNotice`; else RUN-AWARE decomposition (plan
 * 0099 inc 6): a region starting on a U node renders the U as a user card and
 * the rest of the run as ONE assistant card (mid-run C/R as chrome-LESS
 * activity entries, an intermediate (truncated) A as a paragraph, the card
 * chrome attached ONLY to the run's real terminal leaf — an assistant (full
 * chrome) or a C/R terminal (a run in progress: Continue + Delete, Edit/Fork
 * suppressed); a degenerate region (no leading
 * U) falls back to per-node neutral boxes (`appendNeutralBox`). Whenever a
 * fallback was used, `markFallbackMessages` tags each message the fallback
 * tier rendered with a subtle corner icon (the thrown error verbatim in the
 * `title` tooltip, developer-mode only).
 */
declare function appendTurnRobust(run: Array<Message>, onPath: boolean): void;
/**
 * Split a run into its trailing synthetic node(s) (the OLD-SHAPE staleness
 * notice: run_id NULL, parented under the assistant — pre-0081 data) and
 * the run proper before them (`{ proper, trailing }`). null when there is
 * nothing to split (no trailing synthetic, an all-synthetic degenerate run)
 * or the run proper is not an assistant-ending candidate for `appendTurn`
 * (it needs at least `[U, …, A]`).
 */
declare function splitTrailingSynthetics(run: Array<Message>): {
	proper: Array<Message>;
	trailing: Array<Message>;
} | null;
/**
 * Render ONE node as a NEUTRAL FULL-CONTENT box (the ladder's ultimate
 * fallback): the FULL content — `text` blocks as paragraphs, `reasoning`
 * via `buildReasoningEntry`, `tool_use`/`tool_result` via
 * `buildActivityEntry`, any other block type as pretty-printed JSON (nothing
 * is ever hidden) — with the chrome (badge + switch + Edit/Branch/Continue/
 * Fork) attempted in a try/catch so BRANCHING POINTS ARE NEVER LOST (a node
 * that doesn't resolve a full run chain renders without the badge; the chrome
 * error is console.warn'd, never swallowed).
 *
 * The DELETE is DECOUPLED (plan 0099 inc 7, point 3): the box ALWAYS renders a
 * working delete button, even when the rest of the chrome fails to attach. It
 * is a NODE-DELETE by the box's node id (role-AGNOSTIC at the backend — works
 * for any node, including a C/R member deleteMessage would reject).
 */
declare function appendNeutralBox(node: Message, onPath: boolean): void;
/**
 * Mark every message rendered via the ladder's tier 2/3 (DEVELOPER-MODE ONLY
 * — no DOM in normal mode) with a subtle floating icon in its bottom-right
 * corner: the per-message "rendered via fallback" signal. `startCount` is the
 * `#messages` child count captured before the fallback tier rendered; the
 * newly-appended `.message` children (from `startCount`) are tagged. The
 * thrown error is preserved verbatim in each icon's `title` tooltip. In
 * normal (user) mode the region shows only its content.
 */
declare function markFallbackMessages(startCount: number, err: unknown): void;
/**
 * Plain-text view of a content-block array: the concatenation of the `text`
 * blocks' text in order (mirrors the backend's `plain_text`; tool blocks
 * carry no display text).
 */
declare function plainTextBlocks(blocks: Array<JDContentBlock>): string;
declare function clearMessages(): void;
declare function clearMessagesExcept(keptIds: Set<string>): void;
/**
 * Append the in-progress "…" ellipsis placeholder (plan 0099 inc 7, N2/N3/N5 —
 * IN-CARD): the "…" is a bordered inner block living INSIDE the current run's
 * assistant card (a child of the card, not a top-level sibling). The host card
 * is the assistant-styled run card keyed on the run's current committed leaf
 * (the last node of the active path — its `data-msg-id`), and the "…" is
 * inserted above the card's action bar (when present) so it reads as part of
 * the same assistant run. When no assistant run card exists yet (the
 * childless-U start, the `[U, N]` user run, or an empty path — the leaf's card
 * is the user-styled card, not an assistant one), a chrome-less assistant card
 * is SPAWNED to hold the "…" (N3) — it carries the SAME on-path blue
 * left-border accent a real assistant run card does (the in-progress run is
 * always on the active path, so the shell reads as an on-path assistant block,
 * not a detached plain box) — and NO data-msg-id (the flat card-identity
 * convention is preserved). Called after each live
 * wholesale re-render (placeRelayedRow) so it re-shows after each relayed row;
 * removed by the final syncConversation wholesale wipe (clearMessages) exactly
 * when the run reaches its terminal leaf (the stream's final line; not
 * re-appended), or by removeInProgressEllipsis on a mid-run failure. Not a
 * message — no chrome.
 */
declare function appendInProgressEllipsis(): void;
/**
 * Remove the in-progress "…" ellipsis placeholder if present (plan 0099 inc 7):
 * the inner `.in-progress` block. Its parent decides what to drop: a RUN card
 * (`data-msg-id` set) keeps its content — remove just the block (the mid-run
 * FAILURE path, where syncConversation/clearMessages never runs); a SPAWNED
 * shell (no data-msg-id) holds ONLY the block — remove the whole card so no
 * empty assistant card shell is left behind (N2/N3/N5). A no-op when there is
 * none (the success path's syncConversation already wiped it via clearMessages).
 */
declare function removeInProgressEllipsis(): void;

// --- Window augmentation (render) ---
declare interface Window {
	// Render
	appendMessage(
		role: JDRole,
		contentType: string,
		blocks: Array<JDContentBlock>,
		messageId: string,
		onPath?: boolean,
	): string;
	appendTurn(run: Array<Message>, onPath: boolean): string;
	appendTurnRobust(run: Array<Message>, onPath: boolean): void;
	splitTrailingSynthetics(run: Array<Message>): {
		proper: Array<Message>;
		trailing: Array<Message>;
	} | null;
	appendNeutralBox(node: Message, onPath: boolean): void;
	markFallbackMessages(startCount: number, err: unknown): void;
	plainTextBlocks(blocks: Array<JDContentBlock>): string;
	clearMessages(): void;
	clearMessagesExcept(keptIds: Set<string>): void;
	appendInProgressEllipsis(): void;
	removeInProgressEllipsis(): void;
}
