/**
 * render_ladder.d.ts — robustness ladder (render_ladder.js).
 *
 * The robustness ladder: appendTurnRobust (the entry point),
 * splitTrailingSynthetics (the old-shape split), and markFallbackMessages
 * (the dev-only per-message fallback mark). Pulled into the program by
 * `global.d.ts` via a triple-slash reference.
 */

// Render (render_ladder.js)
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
 * chrome) or a C/R terminal (a run in progress: sibling switcher + Branch as
 * the start-over path, Edit/Fork suppressed — see appendRunCard,
 * render_cards.js); a degenerate region (no leading U) falls back to
 * per-node neutral boxes (`appendNeutralBox`). Whenever a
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
 * Mark every message rendered via the ladder's tier 2/3 (DEVELOPER-MODE ONLY
 * — no DOM in normal mode) with a subtle floating icon in its bottom-right
 * corner: the per-message "rendered via fallback" signal. `startCount` is the
 * `#messages` child count captured before the fallback tier rendered; the
 * newly-appended `.message` children (from `startCount`) are tagged. The
 * thrown error is preserved verbatim in each icon's `title` tooltip. In
 * normal (user) mode the region shows only its content.
 */
declare function markFallbackMessages(startCount: number, err: unknown): void;

// --- Window augmentation (render ladder) ---
declare interface Window {
	// Render (render_ladder.js)
	appendTurnRobust(run: Array<Message>, onPath: boolean): void;
	splitTrailingSynthetics(run: Array<Message>): {
		proper: Array<Message>;
		trailing: Array<Message>;
	} | null;
	markFallbackMessages(startCount: number, err: unknown): void;
}
