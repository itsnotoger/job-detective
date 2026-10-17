/// <reference path="./global.d.ts" />

/**
 * DOM rendering (core): append messages, render turns (render-as-assy),
 * clear. The synthetic staleness-notice renderers, the error bubble, the
 * render-failure diagnostic, and the per-message error section (show/hide)
 * live in render_notices.js (loaded after this file — it shares this file's
 * `messagesDiv`).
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
 * SPAWNED to hold the "…" (N3) — the assistant-run look (card border + the
 * inner bordered block, N5) is carried by `.message.assistant` +
 * `.ellipsis-placeholder`. The SPAWNED shell carries the SAME on-path blue
 * left-border accent a real assistant run card does (`appendRunCard`'s
 * `borderLeft`) — the in-progress run is always on the active path (this is
 * the current stream), so the shell reads as an on-path assistant block, not a
 * detached plain box (review pass 2: "the outer border is wrong"). It carries
 * NO data-msg-id (the flat card-identity convention is preserved — it is not a
 * message, and it must not collide with the real U / user-run card's id).
 * Called after each live
 * wholesale re-render (placeRelayedRow) so it re-shows after each relayed row;
 * it is REMOVED by the final syncConversation re-render (clearMessages)
 * exactly when the run reaches its terminal leaf (the stream's final line; not
 * re-appended), and by removeInProgressEllipsis on a mid-run failure.
 */
function appendInProgressEllipsis() {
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
		// Inside the run card: insert ABOVE the card's action bar (when
		// present) so the "…" sits with the card's content, not after its
		// chrome (the action bar is the card's last child).
		const actions = hostCard.querySelector(".msg-actions");
		if (actions) {
			hostCard.insertBefore(el, actions);
		} else {
			hostCard.appendChild(el);
		}
	} else {
		// No assistant run card yet (childless U / `[U, N]` / empty path):
		// SPAWN a chrome-less assistant card to hold the "…" (N3). No
		// data-msg-id — the spawned shell is not a message and must not
		// collide with the real U / user-run card's id. It carries the SAME
		// on-path blue left-border accent a real assistant run card does
		// (`appendRunCard`'s `borderLeft`): the in-progress run is ALWAYS on
		// the active path (this is the current stream — see `placeRelayedRow`),
		// so the shell must read as an on-path assistant block, not a detached
		// plain box (review pass 2: "the outer border is wrong").
		const card = document.createElement("div");
		card.className = "message assistant";
		card.style.borderLeft = "3px solid #007bff";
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
 * (non-assistant) role, which suppresses the assistant-only variant switcher /
 * Branch / stale chrome, plus `hideEdit`/`hideFork` so the card offers only
 * Continue + Delete (the Continue affordance is driven by continueLeafForNode,
 * which returns {runId} for a C/R leaf; the Delete is a run-delete, see
 * deleteMessage). So is the auto-continue truncation-notice terminal (plan
 * 0099 review pass 3, N7): a run MID auto-continue commits up to the
 * truncation NOTICE N (the tier-1 shape `[U, …, A_trunc, N]`) — it passes
 * `role` "synthetic" with `showSiblings` (the badge / variant switcher,
 * resolved role-agnostically from N's run_id) plus `hideEdit`/`hideFork`/
 * `hideDelete` (the run is in flight — no Edit/Branch/Fork; deleteMessage has
 * no route for a synthetic run member; Continue is absent, continueLeafForNode
 * returns null for N).
 * @param {HTMLElement} messageEl — the card element to attach to.
 * @param {JDRole} role — 'user' | 'assistant' for a real assistant/user card;
 *   a C/R run terminal (or the auto-continue truncation-notice terminal, N7)
 *   passes its actual non-assistant role to suppress the assistant chrome.
 * @param {string} messageId — the final-leaf node id the chrome's actions navigate by.
 * @param {{hideEdit?: boolean, hideFork?: boolean, hideDelete?: boolean, hideContinue?: boolean, showSiblings?: boolean}} [options]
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
 *   role; it deliberately does NOT enable the Branch button, which stays
 *   assistant-only).
 */
function attachMessageChrome(messageEl, role, messageId, options = {}) {
	const {
		hideEdit = false,
		hideFork = false,
		hideDelete = false,
		hideContinue = false,
		showSiblings = false,
	} = options;
	// Variant switcher + stale indicator for assistant messages — and, via
	// showSiblings, a C/R run terminal (plan 0099 inc 7, N1): the switcher
	// resolves up to the run's anchor U (role-agnostic), so sibling navigation
	// appears at the end of a run no matter which node is its terminal.
	if (role === "assistant" || showSiblings) {
		// The card's run, resolved (no walk): leaf → run_id → head → ANCHOR
		// U (plan 0078 F1: the anchor is resolved through the run's
		// same-run members — a branch-flow notice N carries the run's
		// run_id and hangs between the head and U). NOTE:
		// childrenByParent must be current — caller must call buildTree()
		// first (the BRANCH POINT's children are exactly the sibling runs —
		// heads and branch-flow notices alike at the anchor U, the assistant
		// heads under the user-run N for a first-class user run, plan 0102
		// DD3).
		const leaf = JD.state.messageById[messageId];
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
		const { anchor, topmost } = resolveRunAnchor(head);
		// Plan 0102 DD3: the BRANCH POINT — the node whose children are the
		// run's sibling runs — is the anchor U for most runs, but the
		// USER-RUN N for the first-class user run (the sibling assistant
		// runs hang under the N, not the U). The run's dense-variant carrier
		// AT the branch point (the current sibling) is the branch point's
		// child that roots the run's span (variantCarrierOf): `topmost` for
		// most runs, the HEAD for a user run, the STALENESS NOTICE for a DD5
		// run (plan 0103).
		const branchPoint = branchPointOf(anchor, topmost);
		const variantNode = variantCarrierOf(head, branchPoint);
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
		// — plan 0102 DD3 / 0103).
		const staleThreshold = JD.state.staleChildren[anchor.id];
		if (staleThreshold !== undefined && variantNode.variant <= staleThreshold) {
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
			branchHereBtn.onclick = (e) => {
				e.stopPropagation();
				branchMessage(messageId);
			};
			stale.appendChild(branchHereBtn);

			messageEl.appendChild(stale);
		}
	}

	// One coherent on-hover action set for every message (Edit any, Branch
	// assistant, Fork any, Delete any).
	{
		const actions = document.createElement("div");
		actions.className = "msg-actions";

		// Edit is suppressed on a C/R run terminal (a run in progress has no
		// editable leaf — the run resumes via Continue, not by editing text).
		if (!hideEdit) {
			const editBtn = document.createElement("button");
			editBtn.className = "msg-action-btn edit-action";
			editBtn.innerText = "Edit";
			editBtn.title = "Edit this message";
			editBtn.onclick = () => editMessage(messageId);
			actions.appendChild(editBtn);
		}

		if (role === "assistant") {
			const branchBtn = document.createElement("button");
			branchBtn.className = "msg-action-btn branch-action";
			branchBtn.innerText = "Branch";
			branchBtn.title = "Explore an alternative here";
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
		// D2) takes the continuation point instead.
		if (!hideContinue) {
			const continueInfo = continueLeafForNode(messageId);
			if (continueInfo !== null) {
				const continueBtn = document.createElement("button");
				continueBtn.className = "msg-action-btn continue-action";
				continueBtn.innerText = "Continue";
				continueBtn.title =
					continueInfo.runId === null
						? "This run has not started — continue it"
						: "This run is in progress — continue it";
				continueBtn.onclick = () => continueRun(messageId);
				actions.appendChild(continueBtn);
			}
		}

		// Fork is suppressed on a C/R run terminal (a run in progress has no
		// stable path to clone — the run is not yet a complete leaf).
		if (!hideFork) {
			const forkBtn = document.createElement("button");
			forkBtn.className = "msg-action-btn fork-action";
			forkBtn.innerText = "Fork";
			forkBtn.title = "Clone the viewed path from here into a new conversation";
			forkBtn.onclick = () => forkConversation(messageId);
			actions.appendChild(forkBtn);
		}

		// Delete is suppressed when the caller renders its OWN delete (the
		// neutral fallback box, Fix 3, decouples its always-working node-delete
		// from the rest of the chrome).
		if (!hideDelete) {
			const deleteBtn = document.createElement("button");
			deleteBtn.className = "msg-action-btn delete-action";
			deleteBtn.innerText = "Delete";
			deleteBtn.title = "Delete this message";
			deleteBtn.onclick = () => deleteMessage(messageId);
			actions.appendChild(deleteBtn);
		}

		messageEl.appendChild(actions);
	}
}

/**
 * Append ONE message node as a card to the messages container.
 *
 * Roles are specific (plan 0050): `user` → the user card; `assistant` → the
 * assistant card. A `tool_use`/`tool_result` node is never a standalone card
 * — it throws (render it via `appendTurn`, which places it as an activity
 * entry inside the turn's assistant card).
 * @param {JDRole} role — 'user' | 'assistant' (cards only — C/R members render as activity entries)
 * @param {string} contentType — 'text' | 'tool_use' | 'tool_result'
 * @param {Array<JDContentBlock>} blocks — the node's decoded content blocks
 * @param {string} messageId — unique message ID
 * @param {boolean} onPath — whether this message is on the active path
 * @returns {string} the rendered node's id
 */
function appendMessage(role, contentType, blocks, messageId, onPath = false) {
	if (contentType === "tool_use" || contentType === "tool_result") {
		throw new Error(
			`appendMessage: node ${messageId} (content_type=${contentType}) must render as an activity entry inside its turn's assistant card (appendTurn) — never as a standalone card`,
		);
	}
	console.log(
		"[appendMessage] called for messageId:",
		messageId,
		"role:",
		role,
		"content_type:",
		contentType,
		"onPath:",
		onPath,
	);
	const messageEl = document.createElement("div");
	messageEl.className = `message ${role}`;
	messageEl.setAttribute("data-msg-id", messageId);
	if (onPath) {
		messageEl.style.borderLeft = "3px solid #007bff";
	}

	const content = document.createElement("div");
	content.innerText = plainTextBlocks(blocks);
	messageEl.appendChild(content);

	attachMessageChrome(messageEl, role, messageId);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return messageId;
}

/**
 * Render ONE turn (render-as-assy, plan 0041 Phase 3).
 *
 * A turn's run is either `[U]` — a childless U (user) node: the turn's final
 * assistant state was deleted (all runs under it), so the U node is a leaf
 * and the viewed path ends there — or `[U, …, A]`: the U (user) node, then
 * zero or more C (tool_use) → R (tool_result) pairs, ending with the final A
 * (assistant) node. The `[U, …, A]` form renders the U node as a user card,
 * then EVERYTHING after it as ONE assistant card: a collapsible activity
 * section (the tool nodes' blocks in order — tool blocks as name + pretty
 * JSON args / result content entries, any text block as plain text) + the
 * final text. The card's chrome (badge, stale indicator, actions) is keyed
 * on the FINAL assistant(text) node's id — the branchable leaf. The `[U]`
 * form renders just the user card (a question with no answer).
 *
 * 0043 / 0081 follow-up (staleness notice): a run span carries its synthetic
 * staleness notice at span index 1 — the child of the U node, before the head
 * (`[U, N, …, A]`). The placement is decided by the notice's run_id: a CHAT-
 * flow notice (run_id NULL — a separate run-boundary node, NOT a run member)
 * renders as a standalone amber block BETWEEN the user and assistant cards
 * (via `appendNotice`, hidden entirely in normal mode); a BRANCH-flow notice
 * (run_id set — a RUN MEMBER, plan 0078 F4) renders INSIDE the assistant card
 * as the card's FIRST member (plan 0078 F2 — the same atomic branching step
 * as the run, hidden in normal mode). A missing/mismatching run_id on a
 * branch-flow notice (or its child head) is a thrown contract violation, no
 * fallback. There are no trailing synthetics (the 0081 follow-up moved the
 * notice before the head).
 *
 * plan 0099 auto-continue: when the run hit the token limit, the backend
 * re-invokes the LLM in the SAME run, injecting a synthetic truncation notice
 * (a RUN MEMBER, run_id set) under the truncated assistant and re-invoking.
 * The interior is therefore `[U, C/R …, A_trunc, N, …, A]` where each
 * `A_trunc` is a token-limit-truncated assistant (text) node
 * (`isTruncatedStopReason`) IMMEDIATELY followed by its synthetic notice `N`
 * (both run members, same run_id, parent-chained). `appendTurn` renders that
 * whole run as ONE assistant card: the tool nodes as activity entries, each
 * truncated A's text as a plain paragraph (identical to the final A's text),
 * each truncation notice as an in-card notice (dev-gated) — so the
 * auto-continue turn reads as ONE continuous assistant message. A truncated
 * A not immediately followed by its synthetic notice (or a non-truncated
 * assistant mid-run) is a thrown contract violation, no fallback.
 *
 * NOTE: childrenByParent must be current — caller must call buildTree() first.
 * @param {Array<Message>} run — the turn's nodes in path order (`[U]`,
 * `[U, …, A]`, `[U, N, …, A]` with a synthetic staleness notice at span
 * index 1 (chat-flow: run_id NULL, standalone; branch-flow: run_id set,
 * in-card), the continued user-run form `[U, N, …, A]` where the span-1
 * notice is the user-run N (run_id `'r_' + U.id` — plan 0102: the unit
 * renders via `appendUserRun`, the run proper as a normal assistant card),
 * or the auto-continue form `[U, C/R …, A_trunc, N, …, A]`).
 * @param {boolean} onPath — whether this turn is on the active path.
 * @returns {string} the run's terminal node's id — the final assistant node
 * (the branchable leaf) for `[U, …, A]`, the U node itself for `[U]`.
 */
function appendTurn(run, onPath) {
	if (!Array.isArray(run) || run.length < 1) {
		throw new Error(
			`appendTurn: a turn needs at least the user(text) node; got ${run?.length ?? run} node(s)`,
		);
	}
	// Roles are specific (plan 0050): role alone identifies the node — the
	// compound content_type checks are redundant.
	const userNode = run[0];
	if (userNode.role !== "user") {
		throw new Error(
			`appendTurn: the turn's first node must be the U (user) node; got role=${userNode.role} content_type=${userNode.content_type} id=${userNode.id}`,
		);
	}
	// 0043 / 0081 follow-up: the staleness notice sits at span index 1 — the
	// child of the U node, before the head (U → N → head). Two placements by
	// run_id: a CHAT-flow notice (run_id NULL, a separate run-boundary node)
	// renders as a standalone block BETWEEN the user and assistant cards; a
	// BRANCH-flow notice (run_id set, a RUN MEMBER — plan 0078 F4) renders
	// INSIDE the assistant card as its first member. There are no trailing
	// synthetics (the 0081 follow-up moved the notice before the head), so the
	// run proper is simply the nodes after the U (and, when present, the
	// notice).
	const notice = run.length >= 3 && run[1].role === "synthetic" ? run[1] : null;
	// Plan 0102: the user-run N (the first-class user run's insight notice)
	// is a RUN MEMBER of the USER RUN — its run_id is the head-reference
	// token `'r_' + U.id` pointing at the U, NOT the assistant head's
	// run_id. The continued user run `[U, N, A...]` is a WELL-FORMED tier-1
	// shape: the user-run unit renders as the 2-node `[U, N]` shape (via
	// `appendUserRun`: the chrome-LESS U card + the dev-gated user-run N
	// block), and the assistant run `[A...]` renders as a normal assistant
	// card (the rest of this function). It is NOT a branch-flow notice — the
	// 0078 F4 run-membership contract does not apply to it (its run_id
	// points at the U by design).
	const isUserRunNotice =
		notice !== null && notice.run_id === `r_${userNode.id}`;
	const isBranchNotice =
		notice !== null && notice.run_id !== null && !isUserRunNotice;
	// Plan 0103 DD5: a staleness run has TWO leading synthetics — the
	// user-run N at span index 1 and the staleness notice at span index 2
	// (U → N_user → N_stal → head): the staleness notice is a run member
	// of the NEW assistant run (its run_id is the new head's run_id, not
	// the user-run token), so the run proper starts at the head (index 3).
	const stalenessNotice =
		isUserRunNotice &&
		run.length >= 4 &&
		run[2].role === "synthetic" &&
		run[2].run_id !== null &&
		run[2].run_id !== `r_${userNode.id}`
			? run[2]
			: null;
	// First index of the run proper (the head): after the U, or after the
	// notice when present (after BOTH leading synthetics for a DD5 run).
	const runStart = stalenessNotice ? 3 : notice ? 2 : 1;

	// A childless U node: all runs under it were deleted, so it is a leaf and
	// the viewed path ends at the question. Render the user card alone — no
	// assistant card, no chrome beyond the card's own action set. A notice
	// only follows a COMPLETED assistant turn, so a childless U (run.length
	// === 1) has no notice.
	if (run.length === 1) {
		appendMessage(
			userNode.role,
			userNode.content_type,
			userNode.content,
			userNode.id,
			onPath,
		);
		return userNode.id;
	}

	// The run proper ends at the final A node — the branchable leaf.
	// Exception (plan 0099 auto-continue, review pass 3 N7): a run MID
	// auto-continue has committed up to the truncation NOTICE — the leaf is
	// N, the synthetic run member under the token-limit-truncated A (the
	// continuation A has not committed yet; it arrives as the next relayed
	// row). The in-progress shape `[U, …, A_trunc, N]` is WELL-FORMED tier 1:
	// ONE card, with N as an in-card member. The interior validation below
	// enforces the A_trunc → N pairing (N synthetic, a run member with
	// non-null run_id) — a truncated A whose "notice" has a NULL run_id
	// (pre-0099 old shape) still throws and falls to the tier-2 split.
	const finalNode = run[run.length - 1];
	const isTruncationNoticeLeaf =
		finalNode.role === "synthetic" &&
		run[run.length - 2].role === "assistant" &&
		isTruncatedStopReason(run[run.length - 2].stop_reason);
	if (finalNode.role !== "assistant" && !isTruncationNoticeLeaf) {
		throw new Error(
			`appendTurn: the turn's last node must be the final assistant (A) node (or the synthetic truncation notice of a run mid auto-continue, plan 0099 N7); got role=${finalNode.role} content_type=${finalNode.content_type} id=${finalNode.id}`,
		);
	}

	// Plan 0078 F4: a branch-flow notice is a RUN MEMBER — it carries the run's
	// run_id (its child head's run_id). A missing or mismatching run_id is a
	// thrown contract violation, no fallback (legacy NULL-run_id data fails
	// loudly, by design).
	if (isBranchNotice) {
		const headNode = run[2];
		if (
			notice.run_id === null ||
			headNode.run_id === null ||
			notice.run_id !== headNode.run_id
		) {
			throw new Error(
				`appendTurn: branch-flow notice ${notice.id} (span after ${userNode.id}) is not a run member — notice run_id=${notice.run_id}, head run_id=${headNode.run_id}. A branch-flow notice carries the run's run_id (plan 0078 F4); a missing/mismatching run_id is corruption`,
			);
		}
	}

	// Plan 0103 DD5 / plan 0078 F4: the DD5 staleness notice is a RUN
	// MEMBER of the new assistant run (it carries the new head's run_id) —
	// the same contract as the branch-flow notice above; a missing or
	// mismatching run_id is a thrown contract violation, no fallback.
	if (stalenessNotice) {
		const headNode = run[3];
		if (
			headNode.run_id === null ||
			stalenessNotice.run_id !== headNode.run_id
		) {
			throw new Error(
				`appendTurn: staleness notice ${stalenessNotice.id} is not a run member — notice run_id=${stalenessNotice.run_id}, head run_id=${headNode.run_id} (plan 0078 F4); a missing/mismatching run_id is corruption`,
			);
		}
	}

	// Interior validation (plan 0099 auto-continue): every node between the
	// head and the final A is either a tool_use/tool_result node, or a
	// token-limit-truncated assistant (text) node IMMEDIATELY followed by its
	// synthetic truncation notice (a run member). The auto-continue re-invokes
	// the LLM in the SAME run after a truncation (D13), so the interior is
	// `[C/R …, A_trunc, N, …]`. Anything else is structural corruption —
	// thrown, no fallback.
	for (let i = runStart; i < run.length - 1; i++) {
		const node = run[i];
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			continue;
		}
		if (node.role === "assistant" && isTruncatedStopReason(node.stop_reason)) {
			const next = run[i + 1];
			if (next?.role !== "synthetic" || next?.run_id === null) {
				throw new Error(
					`appendTurn: truncated assistant ${node.id} (stop_reason=${node.stop_reason}) must be immediately followed by its synthetic truncation notice (a run member, plan 0099 auto-continue); got ${next ? `role=${next.role} id=${next.id} run_id=${next.run_id}` : "end of run"}`,
				);
			}
			// The synthetic notice is the second half of the truncated-A pair.
			i++;
			continue;
		}
		throw new Error(
			`appendTurn: node ${i} of the turn (id=${node.id}) must be a tool_use/tool_result node or a token-limit-truncated assistant with its truncation notice (plan 0099 auto-continue); got role=${node.role} content_type=${node.content_type} stop_reason=${node.stop_reason}`,
		);
	}

	if (isUserRunNotice) {
		// Plan 0102 (Increment 5, Issue 1): the continued user run
		// `[U, N, A...]` — the user-run unit renders EXACTLY as the 2-node
		// `[U, N]` shape: the chrome-LESS U card + the dev-gated user-run N
		// block (indented under the U, carrying the leaf chrome), via the
		// same `appendUserRun` the ladder's tier-0 recognizer uses. The
		// assistant run `[A...]` renders below it as the normal assistant
		// card (the rest of this function).
		appendUserRun(userNode, notice, onPath);
	} else {
		// The user(text) node — the user card, as today.
		appendMessage(
			userNode.role,
			userNode.content_type,
			userNode.content,
			userNode.id,
			onPath,
		);

		// 0081 follow-up: the chat-flow notice (run_id NULL, span index 1)
		// is a STANDALONE amber block BETWEEN the user card and the
		// assistant card. `appendNotice` emits no DOM at all in normal mode.
		if (notice && !isBranchNotice) {
			appendNotice(notice);
		}
	}

	// The rest of the turn — ONE assistant card.
	const messageEl = document.createElement("div");
	messageEl.className = "message assistant";
	messageEl.setAttribute("data-msg-id", finalNode.id);
	if (onPath) {
		messageEl.style.borderLeft = "3px solid #007bff";
	}

	// Plan 0078 F2 / 0103 DD5: a leading in-card synthetic (the branch-flow
	// notice, or the DD5 staleness notice) is a RUN MEMBER (it carries the
	// run's run_id, plan 0078 F4), so it renders INSIDE the assistant card as
	// the card's FIRST member (the same atomic branching step as the run) —
	// no standalone box. Same developer-mode gating as the standalone box: in
	// normal mode NO DOM is emitted for the notice.
	const inCardNotice = stalenessNotice
		? stalenessNotice
		: isBranchNotice
			? notice
			: null;
	if (inCardNotice && JD.state.developerMode) {
		const noticeBody = buildNoticeBody(splitNoticeContent(inCardNotice));
		if (noticeBody) {
			noticeBody.className = "notice";
			noticeBody.setAttribute("data-msg-id", inCardNotice.id);
			messageEl.appendChild(noticeBody);
		}
	}

	// Interior walk (plan 0099 auto-continue): render the nodes between the
	// head and the final A IN PATH ORDER as ONE continuous assistant body:
	//   - tool_use/tool_result nodes → collapsible activity entries, grouped
	//     into a `.turn-activity` div (consecutive tool nodes share one div —
	//     a pure-tools run yields exactly the single activity section as
	//     before);
	//   - a token-limit-truncated assistant (text) node (A_trunc) → its text
	//     as a plain paragraph, rendered identically to the final A's text, so
	//     the auto-continue turn reads as ONE continuous assistant message;
	//   - its synthetic truncation notice (a run member) → an in-card notice,
	//     dev-gated exactly like the branch-flow notice above (no DOM in normal
	//     mode).
	// A tool node carries the provider's block array VERBATIM (the transcript
	// keystone): an assistant tool_use message may include a text block
	// alongside its tool blocks (the model's preamble — often an empty string).
	// Per tool block: tool blocks → collapsible entries; non-empty text blocks
	// → plain text lines; empty text blocks → nothing.
	const interior = run.slice(runStart, -1);
	// 0046 D7: tool_use block id → tool name across the turn's C nodes, so a
	// tool_result (R) entry renders by the tool that produced it (query_sql →
	// table). A tool_use_id with no matching block resolves to undefined (plain
	// rendering).
	const toolNameById = /** @type {Record<string, string>} */ ({});
	for (const node of interior) {
		for (const block of node.content) {
			if (block.type === "tool_use") toolNameById[block.id] = block.name;
		}
	}
	/** @type {HTMLElement | null} */
	let activity = null;
	for (const node of interior) {
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			if (!activity) {
				activity = document.createElement("div");
				activity.className = "turn-activity";
				messageEl.appendChild(activity);
			}
			for (const block of node.content) {
				if (block.type === "text") {
					if (block.text) {
						const text = document.createElement("div");
						text.className = "activity-text";
						text.innerText = block.text;
						activity.appendChild(text);
					}
				} else if (block.type === "reasoning") {
					// 0052: the model's reasoning, a collapsible entry with the
					// same treatment as the tool entries (array order preserved —
					// the backend emits reasoning first).
					activity.appendChild(buildReasoningEntry(block));
				} else {
					activity.appendChild(
						buildActivityEntry(
							block,
							node.id,
							block.type === "tool_result"
								? toolNameById[block.tool_use_id]
								: undefined,
						),
					);
				}
			}
		} else if (node.role === "assistant") {
			// A token-limit-truncated assistant (A_trunc, plan 0099 auto-continue):
			// rendered exactly like the final A — its reasoning blocks (if any)
			// as collapsible entries above its text, its text as a plain
			// paragraph — so the auto-continue turn reads as ONE continuous
			// assistant message. (The interior validation above guarantees the
			// truncated stop_reason; an assistant node in the interior can only
			// be a truncated A — a terminal A would end the run.)
			activity = null;
			for (const block of node.content) {
				if (block.type === "reasoning") {
					messageEl.appendChild(buildReasoningEntry(block));
				}
			}
			const trunc = document.createElement("div");
			trunc.className = "auto-continue-text";
			trunc.setAttribute("data-msg-id", node.id);
			trunc.innerText = plainTextBlocks(node.content);
			messageEl.appendChild(trunc);
		} else {
			// A synthetic truncation notice (a run member, plan 0099 auto-continue):
			// an in-card notice, dev-gated exactly like the branch-flow notice
			// above (no DOM emitted in normal mode).
			activity = null;
			if (JD.state.developerMode) {
				const noticeBody = buildNoticeBody(splitNoticeContent(node));
				if (noticeBody) {
					noticeBody.className = "notice";
					noticeBody.setAttribute("data-msg-id", node.id);
					messageEl.appendChild(noticeBody);
				}
			}
		}
	}

	if (isTruncationNoticeLeaf) {
		// The run is MID auto-continue (plan 0099 N7): the leaf is the
		// truncation NOTICE itself — an in-card notice, dev-gated exactly
		// like the interior one above (no DOM in normal mode). The card stays
		// keyed on the leaf's id, so the in-progress ellipsis
		// (appendInProgressEllipsis) finds it and nests inside THIS card;
		// when the continuation A commits, the wholesale re-render re-keys
		// the card on A (the final render is one card for the whole run).
		if (JD.state.developerMode) {
			const noticeBody = buildNoticeBody(splitNoticeContent(finalNode));
			if (noticeBody) {
				noticeBody.className = "notice";
				noticeBody.setAttribute("data-msg-id", finalNode.id);
				messageEl.appendChild(noticeBody);
			}
		}
		// Chrome: the run is in progress — the card offers the badge /
		// variant switcher (showSiblings, resolved role-agnostically from the
		// N's run_id, exactly like the C/R run terminal in appendRunCard) but
		// no Edit / Branch / Fork (the run is not a stable leaf yet) and no
		// Delete (deleteMessage has no route for a synthetic run member — it
		// throws; and the stream is in flight). Continue is absent by the
		// existing rule: continueLeafForNode returns null for N (a synthetic
		// whose parent is not the anchor U).
		attachMessageChrome(messageEl, "synthetic", finalNode.id, {
			hideEdit: true,
			hideFork: true,
			hideDelete: true,
			showSiblings: true,
		});
	} else {
		// The final A's reasoning blocks (plan 0052, the no-tool case — there
		// is no C node, so the blocks ride on the final node itself): rendered
		// as collapsible entries ABOVE the text, matching the backend's block
		// order (reasoning first). Always rendered when present — no gating;
		// the signature is null on this path and deliberately not rendered.
		for (const block of finalNode.content) {
			if (block.type === "reasoning") {
				messageEl.appendChild(buildReasoningEntry(block));
			}
		}

		// The final text.
		const content = document.createElement("div");
		content.innerText = plainTextBlocks(finalNode.content);
		messageEl.appendChild(content);

		// Chrome keyed on the final assistant(text) node — the branchable leaf
		// (the card's run is resolved from it inside attachMessageChrome).
		attachMessageChrome(messageEl, "assistant", finalNode.id);
	}

	messagesDiv.appendChild(messageEl);

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return finalNode.id;
}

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
 * Render ONE node as a NEUTRAL FULL-CONTENT box — the ladder's ultimate
 * fallback (plan 0082 Stage 1b, tier 3) for a node the normal card/notice
 * paths don't know how to place (an assistant head/final-A whose run chain
 * is broken, a tool node, any unknown shape). The box shows the node's FULL
 * content — the UI always shows what's there, nothing is hidden: `text`
 * blocks as paragraphs, `reasoning` blocks via `buildReasoningEntry`,
 * `tool_use`/`tool_result` blocks via `buildActivityEntry` (reusing the
 * turn-activity entry styling), and ANY other block type as pretty-printed
 * JSON (so a new block type can never be swallowed).
 *
 * The chrome (variant badge + switch-sibling affordance + Edit/Branch/
 * Continue/Fork) is attempted INSIDE a `try/catch`: when the node resolves a
 * full run chain the badge + switch surface — the guarantee that BRANCHING
 * POINTS ARE NEVER LOST; when it doesn't (a broken run chain throws), the box
 * still renders, just without the badge. The chrome error is NOT swallowed
 * silently — it is `console.warn`'d (the box + the `markFallbackMessages`
 * corner icon are the signals; this is the diagnostic detail).
 *
 * The DELETE is DECOUPLED from that attempt (plan 0099 inc 7, point 3): a
 * neutral box ALWAYS renders a working delete button, even when the rest of
 * the chrome fails to attach. The delete is a NODE-DELETE by the box's node id
 * (DELETE /conversations/:id/messages/:id — role-AGNOSTIC at the backend), so
 * it works for ANY node the fallback tier surfaced (including a C/R member that
 * deleteMessage would otherwise reject).
 * @param {Message} node — the node to render (its full content).
 * @param {boolean} onPath — whether the node is on the active path.
 */
function appendNeutralBox(node, onPath) {
	const el = document.createElement("div");
	el.className = "message render-fallback assistant";
	el.setAttribute("data-msg-id", node.id);
	if (onPath) {
		el.style.borderLeft = "3px solid #007bff";
	}

	// Small muted header: which node this is (role / content_type / id).
	const header = document.createElement("div");
	header.className = "render-fallback-header";
	header.innerText = `fallback render: ${node.role} (${node.content_type}) id=${node.id}`;
	el.appendChild(header);

	// The FULL content — walk the node's content blocks, per type.
	for (const block of node.content) {
		if (block.type === "text") {
			if (!block.text) continue; // an empty text block carries nothing
			const text = document.createElement("div");
			text.className = "render-fallback-text";
			text.innerText = block.text;
			el.appendChild(text);
		} else if (block.type === "reasoning") {
			el.appendChild(buildReasoningEntry(block));
		} else if (block.type === "tool_use" || block.type === "tool_result") {
			// Neutral fallback box: the owning node isn't a resolved run, so no
			// tool name is resolvable — tool results render as raw text (never
			// a table).
			el.appendChild(buildActivityEntry(block, node.id, undefined));
		} else {
			// Unknown block type — pretty-printed JSON, so nothing is ever
			// hidden (the box is the "ultimate fallback").
			const pre = document.createElement("pre");
			pre.className = "render-fallback-raw";
			pre.innerText = JSON.stringify(block, null, 2);
			el.appendChild(pre);
		}
	}

	// Chrome, attempted (see the JSDoc): the badge + switch-sibling affordance
	// + Edit/Branch/Continue/Fork surface when the node resolves a full run
	// chain. The DELETE is DECOUPLED (Fix 3): it is suppressed here (hideDelete)
	// and rendered unconditionally BELOW, so a neutral box ALWAYS carries a
	// working delete even when the rest of the chrome fails to attach.
	let actions = null;
	try {
		attachMessageChrome(el, "assistant", node.id, { hideDelete: true });
		actions = el.querySelector(".msg-actions");
	} catch (err) {
		console.warn(
			"[appendNeutralBox] chrome not attached for node",
			node.id,
			"— the node does not resolve a full run chain; the box renders without the badge:",
			err,
		);
	}

	// ALWAYS render a working delete (Fix 3): node-delete by the box's node id.
	// The node-delete endpoint (DELETE /conversations/:id/messages/:id) is
	// role-AGNOSTIC at the backend, so it works for ANY node the fallback tier
	// surfaced — including a C/R member that deleteMessage would otherwise
	// reject. It is placed in the chrome's action bar when that attached, else
	// a fresh action bar is created — so the button is present either way.
	const deleteBtn = document.createElement("button");
	deleteBtn.className = "msg-action-btn delete-action";
	deleteBtn.innerText = "Delete";
	deleteBtn.title = "Delete this message";
	deleteBtn.onclick = () => deleteNode(node.id);
	if (!actions) {
		actions = document.createElement("div");
		actions.className = "msg-actions";
		el.appendChild(actions);
	}
	actions.appendChild(deleteBtn);

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * Build the inline ask_calibration answer form (plan 0048 inc 3b, D2) and
 * render it at the continuation point (the 0099 D7 slot) of the assistant card
 * whose run paused on a SINGLE `ask_calibration` tool_use. Three input methods
 * (D2):
 *   (a) the model-composed CHOICES as buttons (one per entry in `choices`);
 *   (b) a free-form text input;
 *   (c) a Skip option.
 * Every submission path calls `continueRun(nodeId, {tool_use_id, content})`:
 *   - a choice button → that choice's label (sent verbatim);
 *   - the free-form input (Send answer) → its trimmed text;
 *   - Skip → the literal string `[skipped]`.
 * The free-form answer-input surface (a stacked `.calibration-field` label +
 * textarea) deliberately reuses the SAME structure + classes as the questions
 * subpage's manual-add answer (index.html `#questions-add-form`), so it
 * inherits the identical chrome from shared.css (D7 stacked label, D22 input
 * chrome, D1 focus ring) and page-calibration.css (padding/resize) — genuine
 * reuse of the answer-input surface/styling (plan 0048 inc 3b, item 2). The
 * two surfaces are otherwise SEPARATE components: the manual add has no model,
 * so it has no model-composed question/choices/skip — it is the user's own Q +
 * A that POSTs to `/calibration/questions`, whereas this form resumes a
 * model-paused run via `/continue`.
 * @param {string} nodeId — the paused run's leaf node id (the card's data-msg-id)
 * @param {{id: string, question: string, choices: string[]}} info — the pending
 *   ask_calibration block (id + model-composed question + choices).
 * @returns {HTMLElement} the form element.
 */
function buildAskCalibrationForm(nodeId, info) {
	/** @param {string} content */
	const submit = (content) =>
		continueRun(nodeId, { tool_use_id: info.id, content });

	const form = document.createElement("form");
	form.className = "ask-calibration-form";
	form.noValidate = true;

	// The model-composed question (display-only — read from the tool_use input).
	if (info.question) {
		const question = document.createElement("div");
		question.className = "ask-calibration-question";
		question.innerText = info.question;
		form.appendChild(question);
	}

	// (a) The model-composed choices, one button each (the label is sent
	// verbatim).
	if (info.choices.length > 0) {
		const choices = document.createElement("div");
		choices.className = "ask-calibration-choices";
		for (const choice of info.choices) {
			const btn = document.createElement("button");
			btn.type = "button";
			btn.className = "ask-calibration-choice";
			btn.innerText = choice;
			btn.onclick = () => submit(choice);
			choices.appendChild(btn);
		}
		form.appendChild(choices);
	}

	// (b) The free-form answer — the shared answer-input surface (a stacked
	// `.calibration-field` label + textarea, identical to the questions
	// subpage's manual-add answer).
	const answerField = document.createElement("label");
	answerField.className = "calibration-field";
	answerField.textContent = "Or answer in your own words";
	const answerInput = document.createElement("textarea");
	answerInput.rows = 2;
	answerInput.placeholder = "Type your answer…";
	answerField.appendChild(answerInput);
	form.appendChild(answerField);

	const actions = document.createElement("div");
	actions.className = "ask-calibration-actions";

	const sendBtn = document.createElement("button");
	sendBtn.type = "submit";
	sendBtn.className = "ask-calibration-send";
	sendBtn.innerText = "Send answer";
	actions.appendChild(sendBtn);

	// (c) Skip → the literal "[skipped]".
	const skipBtn = document.createElement("button");
	skipBtn.type = "button";
	skipBtn.className = "ask-calibration-skip";
	skipBtn.innerText = "Skip";
	skipBtn.onclick = () => submit("[skipped]");
	actions.appendChild(skipBtn);

	form.appendChild(actions);

	// (b) submit: the free-form text, trimmed. Empty → no-op (no invented
	// default; the backend never receives an empty answer from here).
	form.onsubmit = (e) => {
		e.preventDefault();
		const text = answerInput.value.trim();
		if (!text) return;
		submit(text);
	};

	return form;
}

/**
 * Render a run's non-U members as ONE assistant card — the run-aware
 * counterpart of `appendTurn`'s card body, for the ladder's tier 3 (the
 * well-formed `appendTurn` is the source of truth; this MIRRORS it). The
 * members (in path order) render as one continuous assistant body:
 *   - tool_use/tool_result (C/R) nodes → collapsible activity entries,
 *     grouped into a `.turn-activity` div (chrome-LESS — they are run
 *     members, never cards);
 *   - an intermediate assistant (A_trunc) node → its text as a plain
 *     `.auto-continue-text` paragraph (reasoning blocks as entries above it);
 *   - a synthetic notice member → an in-card notice (dev-gated);
 *   - the run's TERMINAL leaf (the last member) → its reasoning + text as the
 *     card's main content (assistant only), and the card chrome. The chrome is
 *     role-aware (plan 0099 inc 7, point 1): an ASSISTANT terminal gets the
 *     full assistant chrome (badge + switch + Edit/Branch/Continue/Delete); a
 *     C/R terminal (a run in progress) passes its actual non-assistant role so
 *     the assistant-only variant switcher / Branch are suppressed, plus
 *     hideEdit/hideFork — so the C/R card shows ONLY Continue (driven by
 *     continueLeafForNode) + Delete (a run-delete).
 *
 * The chrome is attempted in a `try/catch` (like `appendNeutralBox`): the
 * fallback must never throw, so a terminal leaf whose run chain is broken
 * renders the card without the badge (the error is `console.warn`'d, not
 * swallowed). The card's `data-msg-id` is the terminal leaf's id (the C/R
 * leaf's id when the run is in progress) — the flat `data-msg-id` model is
 * preserved (inner entries carry their own ids, not top-level children).
 * @param {Array<Message>} members — the run's non-U nodes in path order
 * (a leading branch-flow synthetic is the card's first member, as in
 * `appendTurn`; a chat-flow notice is NOT included — the caller renders it
 * standalone).
 * @param {boolean} onPath — whether the run is on the active path.
 * @returns {string} the card's data-msg-id (the terminal leaf's id).
 */
function appendRunCard(members, onPath) {
	const terminal = members[members.length - 1];
	const isTerminalAssistant = terminal.role === "assistant";

	const el = document.createElement("div");
	el.className = "message assistant";
	el.setAttribute("data-msg-id", terminal.id);
	if (onPath) {
		el.style.borderLeft = "3px solid #007bff";
	}

	// tool_use block id → tool name across the run's C nodes, so a
	// tool_result (R) entry renders by the tool that produced it (query_sql →
	// table) — mirrors `appendTurn`. The terminal A is a text node (no tool
	// blocks), so including it is a no-op.
	const toolNameById = /** @type {Record<string, string>} */ ({});
	for (const node of members) {
		for (const block of node.content) {
			if (block.type === "tool_use") toolNameById[block.id] = block.name;
		}
	}

	// The non-terminal members, in path order, as ONE continuous body.
	/** @type {HTMLElement | null} */
	let activity = null;
	const body = isTerminalAssistant ? members.slice(0, -1) : members;
	for (const node of body) {
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			if (!activity) {
				activity = document.createElement("div");
				activity.className = "turn-activity";
				el.appendChild(activity);
			}
			for (const block of node.content) {
				if (block.type === "text") {
					if (block.text) {
						const text = document.createElement("div");
						text.className = "activity-text";
						text.innerText = block.text;
						activity.appendChild(text);
					}
				} else if (block.type === "reasoning") {
					activity.appendChild(buildReasoningEntry(block));
				} else {
					activity.appendChild(
						buildActivityEntry(
							block,
							node.id,
							block.type === "tool_result"
								? toolNameById[block.tool_use_id]
								: undefined,
						),
					);
				}
			}
		} else if (node.role === "assistant") {
			// An intermediate (truncated) assistant — a plain paragraph,
			// rendered identically to the final A's text (mirrors `appendTurn`).
			activity = null;
			for (const block of node.content) {
				if (block.type === "reasoning") {
					el.appendChild(buildReasoningEntry(block));
				}
			}
			const trunc = document.createElement("div");
			trunc.className = "auto-continue-text";
			trunc.setAttribute("data-msg-id", node.id);
			trunc.innerText = plainTextBlocks(node.content);
			el.appendChild(trunc);
		} else {
			// A synthetic notice member (a branch-flow notice, the card's first
			// member) — an in-card notice, dev-gated exactly like `appendTurn`.
			activity = null;
			if (JD.state.developerMode) {
				const noticeBody = buildNoticeBody(splitNoticeContent(node));
				if (noticeBody) {
					noticeBody.className = "notice";
					noticeBody.setAttribute("data-msg-id", node.id);
					el.appendChild(noticeBody);
				}
			}
		}
	}

	if (isTerminalAssistant) {
		// The terminal A's reasoning + text — the card's main content.
		for (const block of terminal.content) {
			if (block.type === "reasoning") {
				el.appendChild(buildReasoningEntry(block));
			}
		}
		const content = document.createElement("div");
		content.innerText = plainTextBlocks(terminal.content);
		el.appendChild(content);
		// Chrome ONLY on the run's real terminal leaf (an assistant) — the
		// branchable leaf. Attempted (the fallback must never throw): a broken
		// run chain renders the card without the badge.
		try {
			attachMessageChrome(el, "assistant", terminal.id);
		} catch (err) {
			console.warn(
				"[appendRunCard] chrome not attached for terminal leaf",
				terminal.id,
				"— the node does not resolve a full run chain; the card renders without the badge:",
				err,
			);
		}
	} else {
		// A C/R terminal (a run in progress — plan 0099 inc 7, point 1): the run
		// is RESUMABLE, so the card offers a Continue affordance (driven by
		// continueLeafForNode — it returns {runId} for a C/R leaf) and a Delete
		// (a run-delete, see deleteMessage). It passes the terminal's ACTUAL
		// non-assistant role (suppressing the assistant-only Branch button and
		// the Edit/Fork affordances) and hideEdit/hideFork (a run-in-progress
		// leaf has nothing to edit or fork from) — so the card shows Continue +
		// Delete — but showSiblings: true, because sibling navigation (the
		// variant switcher, which resolves up to the run's anchor U and is
		// role-agnostic) belongs at the end of a run regardless of the
		// terminal's role (plan 0099 inc 7, N1). Attempted (the fallback must
		// never throw).
		//
		// Plan 0048 inc 3b (D2): a run paused on a SINGLE ask_calibration
		// tool_use (pendingAskCalibration — exactly one pending continuation
		// tool_use named ask_calibration) takes the inline ANSWER FORM at the
		// continuation point (the 0099 D7 slot) instead of the generic Continue
		// button (hideContinue). A mixed/multi-tool pause or a non-ask
		// continuation pause keeps the Continue button. The form is independent
		// of the chrome try/catch — it renders even if the chrome fails.
		const askInfo = pendingAskCalibration(terminal);
		try {
			attachMessageChrome(el, terminal.role, terminal.id, {
				hideEdit: true,
				hideFork: true,
				hideContinue: askInfo !== null,
				showSiblings: true,
			});
		} catch (err) {
			console.warn(
				"[appendRunCard] chrome not attached for C/R terminal leaf",
				terminal.id,
				"— the node does not resolve a full run chain; the card renders without the badge:",
				err,
			);
		}
		if (askInfo !== null) {
			el.appendChild(buildAskCalibrationForm(terminal.id, askInfo));
		}
	}

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return terminal.id;
}

/**
 * Render a `[U, N]` USER RUN (a first-class run type, plan 0102; origin plan
 * 0099 inc 7 N4/B). The user run is the `[U, N]` unit: a U node (the run's head
 * / branch point) whose only child is the user-run notice N. It renders as:
 *   - ALWAYS (every mode): a chrome-LESS user card (the U), keyed by
 *     `uNode.id`. The unit's chrome keys on the N leaf, so the U carries NO
 *     run-chrome of its own while an N sits below it (user decision 2).
 *   - DEVELOPER MODE ONLY: the N block — the run's LEAF — as a HYBRID notice:
 *     a top-level `.message.notice.user-run-notice` child of `#messages`,
 *     keyed by the N's id, INDENTED under the U (signals run membership) in a
 *     LIGHTER treatment than the assistant card (no shared background box).
 *
 * Bug A fix (plan 0102): the N block is dev-gated AS A WHOLE (element + body +
 * chrome), not just the body. In NORMAL (user) mode the N is COMPLETELY HIDDEN
 * — no block, no body, no chrome — so the user run reads as a single
 * chrome-LESS user card. (The prior code emitted a bare amber box in normal
 * mode with only the body gated — the "ghost" N block. Now the whole block is
 * developer-only.)
 *
 * In developer mode the N block carries the LEAF chrome (the run tail's action
 * bar, keyed on the N) that a non-terminal notice lacks:
 *   - DELETE — a NODE-DELETE by the N's id (`deleteNode`, role-agnostic at the
 *     backend): removes the notice, leaving the U a childless leaf (a legal
 *     resumable state the user can continue from);
 *   - CONTINUE — a developer affordance: starts the run FROM THE U (`runId`
 *     null — see `continueRun` / `continueLeafForNode`, keyed on the N leaf).
 * No Edit/Branch/Fork: the N is a synthetic leaf (not branchable / editable /
 * forkable). The action bar is built manually (like `appendNeutralBox`'s
 * decoupled delete).
 *   (Gap 1 companion, landed in conversation.js): `continueRun` /
 *   `continueLeafForNode` now recognize BOTH the legacy chat-flow notice
 *   (run_id NULL) and the first-class N (run_id `'r_' || U.id`, parented on a
 *   user node) as a startable user-run leaf, so the dev-mode Continue here
 *   starts the run from the U. The 0016-backfill shape (run_id `'r_' || N.id`,
 *   parented on the N itself) is intentionally NOT recognized — no special case.
 *
 * The N's `run_id` distinguishes the two shapes of the user run (both render
 * identically here): `'r_' || U.id` (the first-class run member, plan 0102
 * DD1 Option B) or NULL (the legacy chat-flow user turn, pre-0102 data). The
 * tier-0 recognizer in `appendTurnRobust` accepts both.
 *
 * The flat card-identity convention is preserved: every emitted child is a
 * top-level `#messages` child keyed by its own node id (U → `uNode.id`, N →
 * `nNode.id`). The run is never keepable (`isKeepableRun` rejects any
 * synthetic-containing run), so cards are re-created on every rebuild and need
 * no `keptIds` / `clearMessagesExcept` changes.
 * @param {Message} uNode — the U (user) node (the run's head / branch point).
 * @param {Message} nNode — the user-run notice, the run's leaf (run_id
 *     `'r_' || U.id`, or NULL for legacy data).
 * @param {boolean} onPath — whether the run is on the active path.
 * @returns {string} the leaf's id (the N's id).
 */
function appendUserRun(uNode, nNode, onPath) {
	// (a) The U — a chrome-LESS user card. The unit's chrome keys on the N
	//     leaf, so the U carries NO run-chrome of its own when an N sits below
	//     it (user decision 2). Same card identity / on-path accent as
	//     `appendMessage`'s user card, minus the action bar.
	const uEl = document.createElement("div");
	uEl.className = "message user";
	uEl.setAttribute("data-msg-id", uNode.id);
	if (onPath) {
		uEl.style.borderLeft = "3px solid #007bff";
	}
	const uContent = document.createElement("div");
	uContent.innerText = plainTextBlocks(uNode.content);
	uEl.appendChild(uContent);
	messagesDiv.appendChild(uEl);

	// (b) The N — the user-run notice block, DEV-GATED AS A WHOLE (Bug A, plan
	//     0102): in normal (user) mode the N is COMPLETELY HIDDEN (no block, no
	//     body, no chrome) — the user run reads as a single chrome-LESS user
	//     card. In developer mode it renders as a HYBRID notice: a top-level
	//     `.message.notice.user-run-notice` child of `#messages`, keyed by the
	//     N's id, INDENTED under the U in a lighter treatment than the assistant
	//     card, carrying the LEAF chrome (Delete + Continue).
	if (JD.state.developerMode) {
		const nEl = document.createElement("div");
		nEl.className = "message notice user-run-notice";
		nEl.setAttribute("data-msg-id", nNode.id);
		// The notice body (the preamble + raw marker lines) — developer-only.
		const body = buildNoticeBody(splitNoticeContent(nNode));
		if (body) {
			nEl.appendChild(body);
		}
		// The LEAF action bar (the run tail's set, keyed on the N): Delete +
		// Continue. Built manually (like `appendNeutralBox`'s decoupled
		// delete). No Edit/Branch/Fork.
		const actions = document.createElement("div");
		actions.className = "msg-actions";
		const deleteBtn = document.createElement("button");
		deleteBtn.className = "msg-action-btn delete-action";
		deleteBtn.innerText = "Delete";
		deleteBtn.title = "Delete this message";
		deleteBtn.onclick = () => deleteNode(nNode.id);
		actions.appendChild(deleteBtn);
		const continueBtn = document.createElement("button");
		continueBtn.className = "msg-action-btn continue-action";
		continueBtn.innerText = "Continue";
		continueBtn.title =
			"Continue this user run (start the run from the user message)";
		continueBtn.onclick = () => continueRun(nNode.id);
		actions.appendChild(continueBtn);
		nEl.appendChild(actions);
		messagesDiv.appendChild(nEl);
	}

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return nNode.id;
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

window.appendMessage = appendMessage;
window.appendTurn = appendTurn;
window.plainTextBlocks = plainTextBlocks;
window.appendTurnRobust = appendTurnRobust;
window.splitTrailingSynthetics = splitTrailingSynthetics;
window.appendNeutralBox = appendNeutralBox;
window.markFallbackMessages = markFallbackMessages;
window.clearMessages = clearMessages;
window.clearMessagesExcept = clearMessagesExcept;
window.appendInProgressEllipsis = appendInProgressEllipsis;
window.removeInProgressEllipsis = removeInProgressEllipsis;
