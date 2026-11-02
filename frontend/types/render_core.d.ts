/**
 * render_core.d.ts — core DOM rendering (render_core.js).
 *
 * The `#messages` container, the clear / in-progress-ellipsis helpers, and
 * plainTextBlocks. Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

// Render (render_core.js)
/**
 * The `#messages` container — looked up once at load in render_core.js and
 * shared by render_notices.js (loaded after render_core.js, which must
 * therefore load first). Declared non-null to match render_core.js's cast;
 * when `#messages` is missing both files' guards log it and stub the window
 * globals (rendering disabled — the const is never dereferenced).
 */
declare const messagesDiv: HTMLDivElement;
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
 * is SPAWNED to hold the "…" (N3) — it carries the SAME on-path bold-blue
 * left-border accent a real assistant run card does (the in-progress run is
 * always on the active path, so the shell reads as an on-path assistant block,
 * not a detached plain box) — and NO data-msg-id (the flat card-identity
 * convention is preserved). Idempotent (plan 0114 Inc 1, D3): a no-op when an
 * in-progress block is already present — the ellipsis is shown iff a relayed
 * content row OR the provider is confirmed active (`status` line, live or
 * replayed), and both paths can target the same run. Called after each live
 * wholesale re-render (placeRelayedRow) so it re-shows after each relayed row,
 * and from the `status` line's handlers (the no-content case — the provider is
 * active but no content has arrived yet; replayed on re-attach, so it
 * re-appears on reconnection); removed by the final syncConversation wholesale
 * wipe (clearMessages) exactly when the run reaches its terminal leaf (the
 * stream's final line; not re-appended), or by removeInProgressEllipsis on a
 * mid-run failure. Not a message — no chrome.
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
/**
 * Refresh the card action chrome against the open conversation's `busy`
 * state (plan 0113 R0 — the unified chrome language): disable/enable every
 * `.edit-action`, `.delete-action`, `.branch-action`, `.continue-action`, and
 * `.stale-branch-btn` button in `#messages` per `busy` —
 * `isConversationGenerating` (the backend 409s every write op against an
 * active generation) OR `inflightOps[conv]` (a local write op in flight — one
 * writer at a time, plan 0126) — so the chrome mirrors it without a re-render
 * (covers the per-card chrome AND the neutral boxes' node-delete). Fork and
 * navigation are untouched (always enabled). Called from setSendEnabled (the
 * central state re-evaluation point); a no-op when `#messages` is not
 * rendered.
 */
declare function refreshCardActionChrome(): void;
/**
 * Build the collapsible activity entry for ONE tool block — the inspectable
 * unit inside a turn's assistant card (see render_core.js). Private helper:
 * shared across the render family (render_turn.js / render_cards.js), not a
 * window export.
 */
declare function buildActivityEntry(
	block: JDContentBlock,
	nodeId: string,
	toolName: string | undefined,
): HTMLDetailsElement;
/**
 * Build the collapsible reasoning entry — the same entry shape as the tool
 * entries, for the model's reasoning (plan 0052) (see render_core.js).
 * Private helper: shared across the render family (render_turn.js /
 * render_cards.js), not a window export.
 */
declare function buildReasoningEntry(block: JDContentBlock): HTMLDetailsElement;
/**
 * Attach the per-message chrome (variant badge + stale indicator + the
 * unified Edit/Branch/Fork/Delete action set) to a message card element
 * (see render_core.js). Private helper: shared across the render family
 * (render_turn.js / render_cards.js), not a window export. The card write
 * buttons (Edit / Delete / Branch / Continue + the stale "Branch here") are
 * created DISABLED while the open conversation is `busy` (a generation or a
 * local write op in flight, plan 0113 R0 — mirroring the backend's 409 set
 * and the one-writer-at-a-time rule, plan 0126); refreshCardActionChrome
 * re-applies it on state changes. A
 * PROVISIONAL node (plan 0123 Inc 4, Option B, re-review fix) keeps the
 * variant switcher (parent-as-branch-point resolution) + Delete, and hides
 * edit/fork/continue/branch + the stale indicator.
 *
 * Declared as a `var` (not a `function`) to model the real runtime: a global
 * function declaration is a WRITABLE global-object property — the DOM test
 * harness (render_cards_dom_test.js) swaps it for a capture-spy.
 */
declare var attachMessageChrome: (
	messageEl: HTMLElement,
	role: JDRole,
	messageId: string,
	options?: {
		hideEdit?: boolean;
		hideFork?: boolean;
		hideDelete?: boolean;
		hideContinue?: boolean;
		showSiblings?: boolean;
		/**
		 * Enables the Branch button. Defaults to `role === "assistant"` (the
		 * historical behavior: Branch is assistant-only); a non-assistant
		 * terminal passes `true` for the "start over" path (0112 item 2).
		 */
		showBranch?: boolean;
	},
) => void;

// --- Window augmentation (render core) ---
declare interface Window {
	// Render (render_core.js)
	plainTextBlocks(blocks: Array<JDContentBlock>): string;
	clearMessages(): void;
	clearMessagesExcept(keptIds: Set<string>): void;
	appendInProgressEllipsis(): void;
	removeInProgressEllipsis(): void;
	refreshCardActionChrome(): void;
}
