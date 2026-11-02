/// <reference path="./global.d.ts" />

/**
 * DOM rendering (core): the `#messages` container, the missing-#messages
 * guard stubs, clear / in-progress-ellipsis, plain-text blocks, the shared
 * entry builders (activity / reasoning), and the per-message chrome
 * (attachMessageChrome). The synthetic staleness-notice renderers, the error
 * bubble, the render-failure diagnostic, and the per-message error section
 * (show/hide) live in render_notices.js (loaded after this file — it shares
 * this file's `messagesDiv`).
 *
 * Content model (plan 0041 keystone): every node carries a `content` block
 * array + a `content_type` discriminator. Roles are SPECIFIC (plan 0050):
 * `user` / `assistant` / `tool_use` / `tool_result` / `synthetic` — the
 * role alone identifies the node kind, so predicates are single-field:
 * - `user` → the user card
 * - `assistant` → the assistant card (run badge, stale indicator,
 *   Edit/Branch/Fork/Delete actions)
 * - `synthetic` → a backend-injected staleness notice, with two placements
 *   (both at run span index 1 — child of the run's U node, parent of the
 *   head): a CHAT-flow notice (0081 follow-up) — NOT a run member (run_id
 *   NULL), a standalone amber block BETWEEN the user and assistant cards,
 *   rendered by `appendNotice` — or a BRANCH-flow notice (plan 0078 B) — a
 *   RUN MEMBER (it carries the run's run_id, plan 0078 F4), rendered INSIDE
 *   the assistant card as its first member by `appendTurn` (plan 0078 F2).
 *   Both are fully visible (preamble + raw `@@jd-app` marker lines) in
 *   developer mode, hidden in normal mode — never a card, no chrome.
 * - `tool_use` / `tool_result` → NEVER a standalone card: a collapsible
 *   activity entry inside the turn's assistant card (see `appendTurn`).
 *   A tool node carries the provider's block array VERBATIM (the transcript
 *   keystone): an assistant tool_use node may ALSO carry a text block (the
 *   model's preamble — real providers like Anthropic often emit an empty
 *   one). `appendTurn` renders per block: tool blocks → activity entries,
 *   non-empty text blocks → plain text lines, empty text blocks → nothing.
 *
 * Critical invariant: `childrenByParent` must be current before calling
 * `appendMessage` / `appendTurn` — the caller must call `buildTree()` first.
 *
 * Loaded first of the render family: render_turn.js, render_cards.js,
 * render_ladder.js (all after this file), then render_notices.js. This file
 * owns `messagesDiv` — the other render files reference it as a bare global.
 */

const messagesDiv = /** @type {HTMLDivElement} */ (
	document.getElementById("messages")
);

// Guard: if #messages is missing, skip rendering entirely.
if (!messagesDiv) {
	console.error("Missing #messages element — rendering disabled.");
	window.appendMessage = () => "";
	window.appendTurn = () => "";
	window.appendTurnRobust = () => {};
	window.splitTrailingSynthetics = () => null;
	window.appendNeutralBox = () => {};
	window.markFallbackMessages = () => {};
	window.clearMessages = () => {};
	window.clearMessagesExcept = () => {};
	window.appendInProgressEllipsis = () => {};
	window.removeInProgressEllipsis = () => {};
}

/**
 * Clear the messages container.
 */
function clearMessages() {
	messagesDiv.innerHTML = "";
}

/**
 * Remove every top-level child of the messages container whose
 * `data-msg-id` is NOT in keptIds — the partial-rebuild counterpart of
 * clearMessages (plan 0064 inc 2). Kept cards stay in place with their
 * DOM-resident state (`<details>` open/closed) and their listeners. Children
 * without a `data-msg-id` (error bubbles, the validation panel) are removed
 * too — this deliberately preserves today's wipe-of-strays behavior.
 * @param {Set<string>} keptIds
 */
function clearMessagesExcept(keptIds) {
	for (const child of Array.from(messagesDiv.children)) {
		const id = child.getAttribute("data-msg-id");
		if (id === null || !keptIds.has(id)) {
			child.remove();
		}
	}
}

/**
 * Append the in-progress "…" ellipsis placeholder (plan 0099 inc 7, N2/N3/N5 —
 * IN-CARD): the "…" lives as a bordered inner block INSIDE the current run's
 * assistant card, not as a sibling appended after it. The host card is the
 * assistant-styled run card keyed on the run's current committed leaf (the last
 * node of the active path — the relayed row placeRelayedRow just placed): its
 * `data-msg-id` is that leaf's id, and the "…" is inserted as a child of the
 * card (above the card's action bar, when present) so it reads as part of the
 * same assistant run. When no assistant run card exists yet (the childless-U
 * start, the `[U, N]` user run, or an empty path — the leaf's card is the
 * user-styled card, not an assistant one), a chrome-less assistant card is
 * SPAWNED to hold the "…" (N3) — the assistant-run look (the gray-50 card
 * fill + the inner bordered block, N5) is carried by `.message.assistant` +
 * `.ellipsis-placeholder`. The SPAWNED shell carries the SAME on-path bold-blue
 * left-border accent a real assistant run card does (the `.assistant.on-path`
 * rule, added in appendRunCard) — the in-progress run is always on the
 * active path (this is the current stream), so the shell reads as an
 * on-path assistant block, not a detached plain box (review pass 2: "the
 * outer border is wrong"). It carries
 * NO data-msg-id (the flat card-identity convention is preserved — it is not a
 * message, and it must not collide with the real U / user-run card's id).
 * Called after each live
 * wholesale re-render (placeRelayedRow) so it re-shows after each relayed row;
 * it is REMOVED by the final syncConversation re-render (clearMessages)
 * exactly when the run reaches its terminal leaf (the stream's final line; not
 * re-appended), and by removeInProgressEllipsis on a mid-run failure.
 */
function appendInProgressEllipsis() {
	// Idempotent (plan 0114 Inc 1, D3): at most one in-progress block. The
	// content-row relay (placeRelayedRow) AND the provider-activity signal
	// (the `status` line's handlers) both target the same run, so a second call
	// while one is already present is a no-op — the ellipsis is shown iff a
	// relayed content row OR the provider is confirmed active.
	if (messagesDiv.querySelector(".in-progress")) return;
	// The run's current committed leaf — the last node of the active path. Its
	// id is the host run card's data-msg-id (the run card is keyed on the leaf).
	const leafId =
		JD.state.activePath.length > 0
			? JD.state.activePath[JD.state.activePath.length - 1][0]
			: null;
	let hostCard = null;
	if (leafId !== null) {
		hostCard = messagesDiv.querySelector(`[data-msg-id="${leafId}"]`);
		// The run card is the ASSISTANT-styled card keyed on the leaf. A
		// non-assistant card (the childless-U / `[U, N]` user-run card) is not
		// an assistant run card — the "…" gets its own spawned assistant card
		// (N2/N3: it must read as "the assistant is in progress", assistant-
		// styled, never nested inside the user's card).
		if (hostCard && !hostCard.classList.contains("assistant")) {
			hostCard = null;
		}
	}
	// The inner "…" block. `.in-progress` is the removal marker (N5):
	// removeInProgressEllipsis finds the block by it and decides — from the
	// block's parent card — whether to drop just the block or the whole
	// (spawned) shell.
	const el = document.createElement("div");
	el.className = "ellipsis-placeholder in-progress";
	el.innerText = "…";
	if (hostCard) {
		// Inside the run card: insert ABOVE the variant nav bar (the
		// .branch-badge sibling bar — falling back to the action bar when
		// absent) so the "…" sits with the card's content, not after its
		// chrome (the nav bar and action bar are the card's trailing children).
		const anchor =
			hostCard.querySelector(".branch-badge") ||
			hostCard.querySelector(".msg-actions");
		if (anchor) {
			hostCard.insertBefore(el, anchor);
		} else {
			hostCard.appendChild(el);
		}
	} else {
		// No assistant run card yet (childless U / `[U, N]` / empty path):
		// SPAWN a chrome-less assistant card to hold the "…" (N3). No
		// data-msg-id — the spawned shell is not a message and must not
		// collide with the real U / user-run card's id. It carries the SAME
		// on-path bold-blue left-border accent a real assistant run card does
		// (the `.assistant.on-path` rule): the in-progress run is ALWAYS on
		// the active path (this is the current stream — see `placeRelayedRow`),
		// so the shell must read as an on-path assistant block, not a detached
		// plain box (review pass 2: "the outer border is wrong").
		const card = document.createElement("div");
		card.className = "message assistant";
		card.classList.add("on-path");
		card.appendChild(el);
		messagesDiv.appendChild(card);
	}
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * Remove the in-progress "…" ellipsis placeholder if present (plan 0099 inc 7):
 * the inner `.in-progress` block. Its parent decides what to drop: a RUN card
 * (`data-msg-id` set) keeps its content — remove just the block (the mid-run
 * failure path, where syncConversation/clearMessages never runs); a SPAWNED
 * shell (no data-msg-id) holds ONLY the block — remove the whole card so no
 * empty assistant card shell is left behind (N2/N3/N5). A no-op when there is
 * none — the success path's syncConversation already wiped it via clearMessages.
 */
function removeInProgressEllipsis() {
	const block = messagesDiv.querySelector(".in-progress");
	if (!block) return;
	const card = block.parentElement;
	if (
		card?.classList.contains("message") &&
		!card.hasAttribute("data-msg-id")
	) {
		// A spawned shell (chrome-less assistant card) — drop the whole card.
		card.remove();
	} else {
		// A run card (or an unexpected parent) — drop just the "…" block.
		block.remove();
	}
}

/**
 * Plain-text view of a content-block array: the concatenation of the `text`
 * blocks' text in order (mirrors the backend's `plain_text`; tool blocks
 * carry no display text).
 * @param {Array<JDContentBlock>} blocks
 * @returns {string}
 */
function plainTextBlocks(blocks) {
	let out = "";
	for (const block of blocks) {
		if (block.type === "text") {
			out += block.text;
		}
	}
	return out;
}

/**
 * Build the collapsible activity entry for ONE tool block — the inspectable
 * unit inside a turn's assistant card. `tool_use` shows the tool name +
 * pretty-printed JSON `input`; `tool_result` shows the result content. An
 * `query_sql` `tool_result` that parses as a JSON array of row objects
 * (0046 D7) renders as a table (the shared renderer + truncation banner);
 * any other result (guard rejections, errors) renders as raw text — no
 * fallback, never hidden. A `text` block is not an activity entry — a clear
 * error, never a guess.
 * @param {JDContentBlock} block — a tool_use or tool_result block.
 * @param {string} nodeId — owning node id (for the error message).
 * @param {string | undefined} toolName — for a tool_result, the name of the
 * tool that produced it (resolved from the matching tool_use's id); undefined
 * when unresolvable (the neutral fallback box). Drives the query_sql table.
 * @returns {HTMLDetailsElement}
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call — render_turn.js / render_cards.js
function buildActivityEntry(block, nodeId, toolName) {
	if (block.type !== "tool_use" && block.type !== "tool_result") {
		throw new Error(
			`buildActivityEntry: node ${nodeId} carries a ${block.type} block, which is not an activity entry (expected tool_use/tool_result)`,
		);
	}
	const details = document.createElement("details");
	details.className = "activity-entry";

	const summary = document.createElement("summary");
	summary.className = "activity-summary";
	details.appendChild(summary);

	if (block.type === "tool_use") {
		summary.innerText = `tool call: ${block.name}`;
		const body = document.createElement("pre");
		body.className = "activity-json";
		body.innerText = JSON.stringify(block.input, null, 2);
		details.appendChild(body);
		return details;
	}

	// tool_result
	summary.innerText = block.is_error ? "tool result (error)" : "tool result";
	// 0046 D7: a query_sql result that parses as a JSON array of row objects
	// renders as a table (shared renderer + truncation banner); anything else
	// (guard rejections, errors) is the raw text — no fallback, never hidden.
	const sql =
		toolName === "query_sql" ? parseQuerySqlResult(block.content) : null;
	if (sql) {
		const body = document.createElement("div");
		body.className = "activity-table";
		body.appendChild(buildDataTable(sql.rows, sql.total));
		details.appendChild(body);
		return details;
	}
	const body = document.createElement("pre");
	body.className = "activity-result";
	body.innerText = block.content;
	details.appendChild(body);
	return details;
}

/**
 * Build the collapsible reasoning entry — the same entry shape as the tool
 * entries, for the model's reasoning (plan 0052). Shared by the C nodes'
 * activity entries (a tool turn) and the reasoning blocks riding on the
 * FINAL A node (the no-tool case). The signature is null on this path and
 * deliberately not rendered.
 * @param {JDContentBlock} block — a reasoning block.
 * @returns {HTMLDetailsElement}
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call — render_turn.js / render_cards.js
function buildReasoningEntry(block) {
	if (block.type !== "reasoning") {
		throw new Error(
			`buildReasoningEntry: carries a ${block.type} block, which is not a reasoning entry (expected reasoning)`,
		);
	}
	const details = document.createElement("details");
	details.className = "activity-entry";

	const summary = document.createElement("summary");
	summary.className = "activity-summary";
	summary.innerText = "reasoning";
	const body = document.createElement("pre");
	body.className = "activity-result";
	body.innerText = block.text;
	details.appendChild(summary);
	details.appendChild(body);
	return details;
}

/**
 * Attach the per-message chrome (variant badge + stale indicator for
 * assistant cards; the unified Edit/Branch/Fork/Delete action set) to a
 * message card element. Shared by `appendMessage` (single-node cards) and
 * `appendTurn` (the turn's assistant card — chrome is keyed on the FINAL
 * assistant(text) node's id, the branchable leaf).
 *
 * The card IS a run (plan 0050): the badge, the ◀▶ arrows, and the stale
 * indicator are all keyed on the RUN, resolved from the card's final leaf
 * (leaf → run_id → head → ANCHOR U — the anchor is resolved through the
 * run's same-run members, plan 0078 F1: a branch-flow notice N carries the
 * run's run_id and hangs between the head and U). In a tool turn the final
 * A's own variant is the 0 sentinel (run-internal) — only the anchor's
 * children (the run's TOPMOST node: N for a noticed run, the head for a
 * plain run) carry a dense variant at the anchor — so the chrome can never
 * be keyed on the leaf's variant.
 * A missing run_id / head / anchor on an assistant card is a contract
 * violation: throw, never a fallback.
 * A C/R run terminal (a run in progress — plan 0099 inc 7, point 1) is a card
 * in the run-aware fallback, so it is ALSO passed here — with its ACTUAL
 * (non-assistant) role (which keeps the assistant-DEFAULT Branch button
 * suppressed — the terminal opts back in with `showBranch: true`, the "start
 * over" path, 0112 item 2), `showSiblings` (the variant switcher), and
 * `hideEdit`/`hideFork` so the card offers the switcher + Branch + Continue +
 * Delete (the Continue affordance is driven by continueLeafForNode, which
 * returns {runId} for a C/R leaf; the Delete is a run-delete, see
 * deleteMessage). So is the auto-continue truncation-notice terminal (plan
 * 0099 review pass 3, N7): a run MID auto-continue commits up to the
 * truncation NOTICE N (the tier-1 shape `[U, …, A_trunc, N]`) — it passes
 * `role` "synthetic" with `showSiblings` (the badge / variant switcher,
 * resolved role-agnostically from N's run_id) and `showBranch` (the same
 * "start over" path) plus `hideEdit`/`hideFork`/`hideDelete` (the run is in
 * flight — no Edit/Fork; deleteMessage has no route for a synthetic run
 * member; Continue is absent, continueLeafForNode returns null for N).
 * A PROVISIONAL node (plan 0123 Inc 4, Option B, re-review fix) keeps the
 * variant switcher (resolved via the construction fact — its parent IS the
 * branch point, no run-resolution) and the Delete action (the escape hatch —
 * deleting a provisional row is backend-legal; mid-flight 409 mirrored by
 * the disabled state), but hides edit/fork/continue/branch and the stale
 * indicator (always the max variant at its branch point — never stale).
 * @param {HTMLElement} messageEl — the card element to attach to.
 * @param {JDRole} role — 'user' | 'assistant' for a real assistant/user card;
 *   a C/R run terminal (or the auto-continue truncation-notice terminal, N7)
 *   passes its actual non-assistant role (Branch stays suppressed by default —
 *   `showBranch` opts back in).
 * @param {string} messageId — the final-leaf node id the chrome's actions navigate by.
 * @param {{hideEdit?: boolean, hideFork?: boolean, hideDelete?: boolean, hideContinue?: boolean, showSiblings?: boolean, showBranch?: boolean}} [options]
 *   — action-visibility overrides: `hideEdit`/`hideFork` suppress those buttons
 *   (used for a C/R run terminal, which offers only Continue + Delete);
 *   `hideContinue` suppresses the Continue button (plan 0048 inc 3b, D2: a run
 *   paused on a SINGLE ask_calibration tool_use renders the inline answer FORM
 *   at the continuation point instead of the generic Continue button);
 *   `hideDelete` suppresses the Delete button (used by the neutral fallback box,
 *   which renders its OWN always-working node-delete decoupled from the rest of
 *   the chrome, Fix 3); `showSiblings` runs the variant switcher + stale
 *   indicator block on a non-assistant terminal (used for a C/R run terminal —
 *   the switcher resolves up to the run's anchor U and is role-agnostic, so
 *   sibling navigation belongs at the end of a run regardless of the terminal's
 *   role; it does NOT by itself enable the Branch button — that is
 *   `showBranch`'s job); `showBranch` enables the Branch button — it DEFAULTS
 *   to `role === "assistant"` (the historical behavior: Branch is
 *   assistant-only) and a non-assistant terminal passes it explicitly
 *   (`showBranch: true`) to offer the "start over" path (0112 item 2): a new
 *   sibling variant that re-runs the run, from a non-terminal run, without
 *   finalizing or navigating (the in-flight gate in branchMessage still
 *   protects an actively streaming run).
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call — render_turn.js / render_cards.js
function attachMessageChrome(messageEl, role, messageId, options = {}) {
	const {
		hideEdit = false,
		hideFork = false,
		hideDelete = false,
		hideContinue = false,
		showSiblings = false,
		showBranch = role === "assistant",
	} = options;
	// Plan 0123 Inc 4 (Option B, re-review fix): a PROVISIONAL node (an in-
	// flight branch generation's backend-persisted run-start placeholder)
	// KEEPS the variant switcher (sibling navigation must work during the
	// provisional window) and the Delete action (the escape hatch: deleting a
	// provisional row is backend-legal — no provisional guard — and mid-flight
	// the generation guard 409s it, mirrored by the `busy` disable
	// below), but HIDES the rest of the mutating chrome (edit/fork/continue/
	// branch — 400-guarded, or semantically corrupt in edit's case) and the
	// stale indicator (a provisional node is always the max variant at its
	// branch point — never stale). Plan 0123 Inc 5 (S7): the flag is a pure
	// chrome-VISIBILITY signal — there is NO provisional resolution
	// shortcut. The regular leaf → run_id → head chain resolves the
	// provisional node like any other leaf, because the backend keeps the
	// uniform invariant that a provisional node's run_id always names an
	// EXISTING row — itself — so `head` is the node itself and the chain
	// (resolveRunAnchor / branchPointOf / variantCarrierOf) resolves its
	// branch point and dense-variant carrier through the regular path in
	// BOTH shapes (quiet: the provisional head under the anchor U; stale:
	// the provisional notice under the user-run N).
	const provisional = JD.state.messageById[messageId]?.provisional === true;
	// Plan 0113 R0 (the unified chrome language): the card write buttons
	// (edit / delete / branch / continue + the stale "Branch here") are
	// disabled while the OPEN conversation is `busy` — a generation in flight
	// (the backend 409s every write op against it: update_message /
	// delete_message / delete_run / branch / continue) OR a local write op in
	// flight (one writer at a time, plan 0126) — so the chrome is disabled to
	// match at creation (sibling navigation, switching conversations, viewing,
	// and Fork stay allowed — read-only, or a write to a NEW conversation).
	// The pane only ever renders the OPEN conversation's cards.
	// refreshCardActionChrome re-applies this on state changes without a
	// re-render.
	const openConvId = window.openConversationId();
	const busy =
		openConvId !== null &&
		(window.isConversationGenerating(openConvId) ||
			JD.state.inflightOps[openConvId] === true);
	// Variant switcher + stale indicator for assistant messages — and, via
	// showSiblings, a C/R run terminal (plan 0099 inc 7, N1): the switcher
	// resolves up to the run's anchor U (role-agnostic), so sibling navigation
	// appears at the end of a run no matter which node is its terminal.
	if (role === "assistant" || showSiblings) {
		// The card's run, resolved (no walk): leaf → run_id → head → ANCHOR
		// U (plan 0078 F1: the anchor is resolved through the run's
		// same-run members — a branch-flow notice N carries the run's
		// run_id and hangs between the head and U). A PROVISIONAL node
		// resolves through the SAME chain: its run_id is self-referencing
		// (plan 0123 Inc 5, S7), so `head` is the node itself. NOTE:
		// childrenByParent must be current — caller must call buildTree()
		// first (the BRANCH POINT's children are exactly the sibling runs —
		// heads and branch-flow notices alike at the anchor U, the
		// assistant heads under the user-run N for a first-class user run,
		// plan 0102 DD3).
		const leaf = JD.state.messageById[messageId];
		/** @type {Message | undefined} */
		let anchor;
		let branchPoint;
		let variantNode;
		if (!leaf?.run_id) {
			throw new Error(
				`attachMessageChrome: card ${messageId} has no run_id — contract violation (the run is the card's identity)`,
			);
		}
		const head = JD.state.messageById[leaf.run_id.slice(2)];
		if (!head) {
			throw new Error(
				`attachMessageChrome: run ${leaf.run_id} has no head (id=${leaf.run_id.slice(2)}) — contract violation`,
			);
		}
		const { anchor: runAnchor, topmost } = resolveRunAnchor(head);
		anchor = runAnchor;
		// Plan 0102 DD3: the BRANCH POINT — the node whose children are
		// the run's sibling runs — is the anchor U for most runs, but the
		// USER-RUN N for the first-class user run (the sibling assistant
		// runs hang under the N, not the U). The run's dense-variant
		// carrier AT the branch point (the current sibling) is the branch
		// point's child that roots the run's span (variantCarrierOf):
		// `topmost` for most runs, the HEAD for a user run, the STALENESS
		// NOTICE for a DD5 run (plan 0103).
		branchPoint = branchPointOf(runAnchor, topmost);
		variantNode = variantCarrierOf(head, branchPoint);
		const siblings = JD.state.childrenByParent.get(branchPoint.id);
		if (!siblings) {
			throw new Error(
				`attachMessageChrome: branch point ${branchPoint.id} of run ${leaf.run_id} has no children in the tree — contract violation`,
			);
		}
		const totalBranches = siblings.length;
		const hasSiblings = totalBranches > 1;

		const branchBadge = document.createElement("span");
		branchBadge.className = "branch-badge";

		if (hasSiblings) {
			// "vN/M" format with left/right arrows: N = the run's
			// dense-variant carrier's variant at the branch point (the
			// branch point's child that roots the run's span —
			// variantCarrierOf: topmost for most runs, the head for a user
			// run, the staleness notice for a DD5 run — plan 0102 DD3 /
			// 0103), M = the sibling count (the branch point's children).
			const leftArrow = document.createElement("span");
			leftArrow.className = "v-arrow";
			leftArrow.innerText = "◀";
			leftArrow.title = "Previous branch";
			leftArrow.onclick = (e) => {
				e.stopPropagation();
				navigateBranch(messageId, -1);
			};

			const vLabel = document.createElement("span");
			vLabel.className = "v-label";
			vLabel.innerText = `v${variantNode.variant}/${totalBranches}`;
			vLabel.title = `Branch ${variantNode.variant} of ${totalBranches}`;

			const rightArrow = document.createElement("span");
			rightArrow.className = "v-arrow";
			rightArrow.innerText = "▶";
			rightArrow.title = "Next branch";
			rightArrow.onclick = (e) => {
				e.stopPropagation();
				navigateBranch(messageId, 1);
			};

			// Plan 0124 Inc 2 (S2): the compass — an arrow takes the unseen
			// dot's blue (`.v-arrow-unseen`, --jd-blue) iff ANY sibling
			// subtree in that direction carries an unseen node (a rendering
			// projection over the per-node `unseen` flags + tree structure —
			// no new backend field, no client-side seen-state bookkeeping).
			const leftUnseen = siblings.some(
				(s) => s.variant < variantNode.variant && subtreeHasUnseen(s.id),
			);
			const rightUnseen = siblings.some(
				(s) => s.variant > variantNode.variant && subtreeHasUnseen(s.id),
			);
			if (leftUnseen) leftArrow.classList.add("v-arrow-unseen");
			if (rightUnseen) rightArrow.classList.add("v-arrow-unseen");

			branchBadge.appendChild(leftArrow);
			branchBadge.appendChild(vLabel);
			branchBadge.appendChild(rightArrow);
		} else {
			branchBadge.className += " v-label";
			branchBadge.innerText = `v${variantNode.variant}`;
			branchBadge.title = "Single branch";
		}
		messageEl.appendChild(branchBadge);

		// Stale indicator, keyed on the anchor U: the U node was edited
		// after this run was written, so the run was generated against the
		// OLD text. Never silently regenerated — nudge toward Branch (a new
		// variant is fresh). The comparison uses the run's dense-variant
		// carrier's variant at the branch point (the branch point's child
		// that roots the run's span — variantCarrierOf: topmost for most
		// runs, the head for a user run, the staleness notice for a DD5 run
		// — plan 0102 DD3 / 0103). A PROVISIONAL node is always the max
		// variant at its branch point — never stale — so the block is
		// skipped.
		if (!provisional) {
			if (!anchor) {
				throw new Error(
					`attachMessageChrome: card ${messageId} is not provisional but has no resolved anchor — contract violation`,
				);
			}
			const staleThreshold = JD.state.staleChildren[anchor.id];
			if (
				staleThreshold !== undefined &&
				variantNode.variant <= staleThreshold
			) {
				const stale = document.createElement("div");
				stale.className = "stale-indicator";

				const note = document.createElement("span");
				note.className = "stale-note";
				note.innerText = "This answer was written to the old text";
				stale.appendChild(note);

				const branchHereBtn = document.createElement("button");
				branchHereBtn.className = "stale-branch-btn";
				branchHereBtn.innerText = "Branch here";
				branchHereBtn.title =
					"Explore a fresh alternative written to the edited text";
				// Plan 0113 R0: a branch 409s while the conversation is busy
				// (a generation or a local write op in flight) — disabled to
				// match.
				branchHereBtn.disabled = busy;
				branchHereBtn.onclick = (e) => {
					e.stopPropagation();
					branchMessage(messageId);
				};
				stale.appendChild(branchHereBtn);

				messageEl.appendChild(stale);
			}
		}
	}

	// One coherent on-hover action set for every message (Edit any, Branch
	// assistant by default — a non-assistant terminal opts in via `showBranch`,
	// 0112 item 2 —, Fork any, Delete any). A PROVISIONAL node keeps only the
	// Delete (the escape hatch — see the `provisional` comment above): edit/
	// fork/continue/branch are hidden (400-guarded on the backend, and edit
	// would write content into a flagged row no generation will ever promote).
	{
		const actions = document.createElement("div");
		actions.className = "msg-actions";

		// Edit is suppressed on a C/R run terminal (a run in progress has no
		// editable leaf — the run resumes via Continue, not by editing text)
		// and on a PROVISIONAL node (the backend does not guard it, but the
		// write is semantically corrupt — the re-review matrix keeps it
		// hidden; a 400 guard is the open follow-up, plan 0123 status).
		if (!provisional && !hideEdit) {
			const editBtn = document.createElement("button");
			editBtn.className = "msg-action-btn edit-action";
			editBtn.innerText = "Edit";
			editBtn.title = "Edit this message";
			// Plan 0113 R0: the backend 409s edits while the conversation is
			// busy (a generation or a local write op in flight) — disabled to
			// match.
			editBtn.disabled = busy;
			editBtn.onclick = () => editMessage(messageId);
			actions.appendChild(editBtn);
		}

		// Branch: assistant cards by default; a non-assistant terminal (a C/R
		// run terminal, the truncation-notice terminal) opts in via showBranch
		// for the "start over" path (0112 item 2) — the button is otherwise
		// identical (same handler; the in-flight gate in branchMessage is the
		// safety net for a run that is actively streaming). Suppressed on a
		// PROVISIONAL node (the backend 400s a branch from one — and the
		// orphan state would leave a permanently-flagged empty node; Delete
		// is the remedy, plan 0123 status).
		if (!provisional && showBranch) {
			const branchBtn = document.createElement("button");
			branchBtn.className = "msg-action-btn branch-action";
			branchBtn.innerText = "Branch";
			branchBtn.title = "Explore an alternative here";
			// Plan 0113 R0: a branch 409s while the conversation is busy (a
			// generation or a local write op in flight) — disabled to match.
			branchBtn.disabled = busy;
			branchBtn.onclick = () => branchMessage(messageId);
			actions.appendChild(branchBtn);
		}

		// Continuation-point slot (plan 0099 increment 4): a "Continue" control
		// on a NON-TERMINAL run leaf — a childless U (the run never started →
		// continue STARTS it) or an in-progress run's C/R leaf (resumable).
		// continueLeafForNode returns null for a terminal assistant A (the run
		// is complete) and for any non-leaf, so this is the exact visibility
		// rule (the backend stays authoritative on legality). Suppressed by
		// hideContinue when the inline ask_calibration form (plan 0048 inc 3b,
		// D2) takes the continuation point instead. Suppressed on a
		// PROVISIONAL node (the backend 400s a continue from one — plan 0123
		// status).
		if (!provisional && !hideContinue) {
			const continueInfo = continueLeafForNode(messageId);
			if (continueInfo !== null) {
				const continueBtn = document.createElement("button");
				continueBtn.className = "msg-action-btn continue-action";
				continueBtn.innerText = "Continue";
				continueBtn.title =
					continueInfo.runId === null
						? "This run has not started — continue it"
						: "This run is in progress — continue it";
				// Plan 0113 R0: a continue 409s while the conversation is busy
				// (a generation or a local write op in flight) — disabled to
				// match.
				continueBtn.disabled = busy;
				continueBtn.onclick = () => continueRun(messageId);
				actions.appendChild(continueBtn);
			}
		}

		// Fork is suppressed on a C/R run terminal (a run in progress has no
		// stable path to clone — the run is not yet a complete leaf) and on a
		// PROVISIONAL node (the backend 400s a fork from one — plan 0123
		// status).
		if (!provisional && !hideFork) {
			const forkBtn = document.createElement("button");
			forkBtn.className = "msg-action-btn fork-action";
			forkBtn.innerText = "Fork";
			forkBtn.title = "Clone the viewed path from here into a new conversation";
			forkBtn.onclick = () => forkConversation(messageId);
			actions.appendChild(forkBtn);
		}

		// Delete is suppressed when the caller renders its OWN delete (the
		// neutral fallback box, Fix 3, decouples its always-working node-delete
		// from the rest of the chrome). It is the ONE mutating action KEPT on
		// a PROVISIONAL node (the escape hatch): deleting a provisional row is
		// backend-legal (no provisional guard) — mid-flight the generation
		// guard 409s it, mirrored by the `busy` disable below, and in
		// the orphan (no live generation) state it is the clean remedy for a
		// faulty-sweep leftover (plan 0123 status).
		if (!hideDelete) {
			const deleteBtn = document.createElement("button");
			deleteBtn.className = "msg-action-btn delete-action";
			deleteBtn.innerText = "Delete";
			deleteBtn.title = "Delete this message";
			// Plan 0113 R0: the backend 409s deletes while the conversation is
			// busy (a generation or a local write op in flight) — disabled to
			// match.
			deleteBtn.disabled = busy;
			deleteBtn.onclick = () => deleteMessage(messageId);
			actions.appendChild(deleteBtn);
		}

		messageEl.appendChild(actions);
	}
}

/**
 * Refresh the card action chrome against the open conversation's `busy`
 * state (plan 0113 R0 — the unified chrome language): disable/enable every
 * `.edit-action`, `.delete-action`, `.branch-action`, `.continue-action`, and
 * `.stale-branch-btn` button in #messages per `busy` —
 * `isConversationGenerating` (the backend 409s every write op against an
 * active generation: update_message / delete_message / delete_run / branch /
 * continue) OR `inflightOps[conv]` (a local write op in flight — one writer
 * at a time, plan 0126) — so the chrome mirrors it WITHOUT a re-render. Fork
 * and navigation are untouched (always enabled). Covers every delete entry
 * point (the per-card chrome AND the neutral fallback boxes' node-delete —
 * they all carry the same class and hit the 409-guarded endpoints). Called
 * from setSendEnabled (the central state re-evaluation point) after every
 * state change; a no-op when the pane is not rendered.
 */
function refreshCardActionChrome() {
	const messagesDiv = document.getElementById("messages");
	if (!messagesDiv) return;
	const openConvId = window.openConversationId();
	const busy =
		openConvId !== null &&
		(window.isConversationGenerating(openConvId) ||
			JD.state.inflightOps[openConvId] === true);
	for (const btn of messagesDiv.querySelectorAll(
		".edit-action, .delete-action, .branch-action, .continue-action, .stale-branch-btn",
	)) {
		/** @type {HTMLButtonElement} */ (btn).disabled = busy;
	}
}

window.clearMessages = clearMessages;
window.clearMessagesExcept = clearMessagesExcept;
window.appendInProgressEllipsis = appendInProgressEllipsis;
window.removeInProgressEllipsis = removeInProgressEllipsis;
window.plainTextBlocks = plainTextBlocks;
window.refreshCardActionChrome = refreshCardActionChrome;
