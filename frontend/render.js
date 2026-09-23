/// <reference path="./global.d.ts" />

/**
 * DOM rendering: append messages, render turns (render-as-assy), show/hide
 * errors, clear.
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
	window.appendNotice = () => "";
	window.appendError = () => {};
	window.appendTurnDiagnostic = () => {};
	window.appendTurnRobust = () => {};
	window.splitTrailingSynthetics = () => null;
	window.appendNeutralBox = () => {};
	window.markFallbackMessages = () => {};
	window.showError = () => {};
	window.hideError = () => {};
	window.clearMessages = () => {};
	window.clearMessagesExcept = () => {};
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
 * pretty-printed JSON `input`; `tool_result` shows the result content.
 * A `text` block is not an activity entry — a clear error, never a guess.
 * @param {JDContentBlock} block — a tool_use or tool_result block.
 * @param {string} nodeId — owning node id (for the error message).
 * @returns {HTMLDetailsElement}
 */
function buildActivityEntry(block, nodeId) {
	if (block.type !== "tool_use" && block.type !== "tool_result") {
		throw new Error(
			`buildActivityEntry: node ${nodeId} carries a ${block.type} block, which is not an activity entry (expected tool_use/tool_result)`,
		);
	}
	const details = document.createElement("details");
	details.className = "activity-entry";

	const summary = document.createElement("summary");
	const body = document.createElement("pre");
	if (block.type === "tool_use") {
		summary.className = "activity-summary";
		summary.innerText = `tool call: ${block.name}`;
		body.className = "activity-json";
		body.innerText = JSON.stringify(block.input, null, 2);
	} else {
		summary.className = "activity-summary";
		summary.innerText = block.is_error ? "tool result (error)" : "tool result";
		body.className = "activity-result";
		body.innerText = block.content;
	}
	details.appendChild(summary);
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
 * @param {HTMLElement} messageEl — the card element to attach to.
 * @param {JDRole} role — 'user' | 'assistant' (C/R members never render as cards)
 * @param {string} messageId — the final-leaf node id the chrome's actions navigate by.
 */
function attachMessageChrome(messageEl, role, messageId) {
	// Variant switcher + stale indicator for assistant messages.
	if (role === "assistant") {
		// The card's run, resolved (no walk): leaf → run_id → head → ANCHOR
		// U (plan 0078 F1: the anchor is resolved through the run's
		// same-run members — a branch-flow notice N carries the run's
		// run_id and hangs between the head and U). NOTE:
		// childrenByParent must be current — caller must call buildTree()
		// first (the anchor's children are exactly the sibling runs: heads
		// and branch-flow notices alike).
		const leaf = JD.state.messageById[messageId];
		if (!leaf || !leaf.run_id) {
			throw new Error(
				`attachMessageChrome: assistant card ${messageId} has no run_id — contract violation (the run is the card's identity)`,
			);
		}
		const head = JD.state.messageById[leaf.run_id.slice(2)];
		if (!head) {
			throw new Error(
				`attachMessageChrome: run ${leaf.run_id} has no head (id=${leaf.run_id.slice(2)}) — contract violation`,
			);
		}
		const { anchor, topmost } = resolveRunAnchor(head);
		const uId = anchor.id;
		const siblings = JD.state.childrenByParent.get(uId);
		if (!siblings) {
			throw new Error(
				`attachMessageChrome: U node ${uId} of run ${leaf.run_id} has no children in the tree — contract violation`,
			);
		}
		const totalBranches = siblings.length;
		const hasSiblings = totalBranches > 1;

		const branchBadge = document.createElement("span");
		branchBadge.className = "branch-badge";

		if (hasSiblings) {
			// "vN/M" format with left/right arrows: N = the run's TOPMOST
			// node's dense variant at the anchor (the head's for a plain
			// run, the branch-flow notice's for a noticed run), M = the
			// sibling count (the anchor's children).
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
			vLabel.innerText = `v${topmost.variant}/${totalBranches}`;
			vLabel.title = `Branch ${topmost.variant} of ${totalBranches}`;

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
			branchBadge.innerText = `v${topmost.variant}`;
			branchBadge.title = "Single branch";
		}
		messageEl.appendChild(branchBadge);

		// Stale indicator, keyed on the anchor U: the U node was edited
		// after this run was written, so the run was generated against the
		// OLD text. Never silently regenerated — nudge toward Branch (a new
		// variant is fresh). The comparison uses the run's TOPMOST node's
		// variant (the dense variant at the anchor).
		const staleThreshold = JD.state.staleChildren[uId];
		if (staleThreshold !== undefined && topmost.variant <= staleThreshold) {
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

		const editBtn = document.createElement("button");
		editBtn.className = "msg-action-btn edit-action";
		editBtn.innerText = "Edit";
		editBtn.title = "Edit this message";
		editBtn.onclick = () => editMessage(messageId);
		actions.appendChild(editBtn);

		if (role === "assistant") {
			const branchBtn = document.createElement("button");
			branchBtn.className = "msg-action-btn branch-action";
			branchBtn.innerText = "Branch";
			branchBtn.title = "Explore an alternative here";
			branchBtn.onclick = () => branchMessage(messageId);
			actions.appendChild(branchBtn);
		}

		const forkBtn = document.createElement("button");
		forkBtn.className = "msg-action-btn fork-action";
		forkBtn.innerText = "Fork";
		forkBtn.title = "Clone the viewed path from here into a new conversation";
		forkBtn.onclick = () => forkConversation(messageId);
		actions.appendChild(forkBtn);

		const deleteBtn = document.createElement("button");
		deleteBtn.className = "msg-action-btn delete-action";
		deleteBtn.innerText = "Delete";
		deleteBtn.title = "Delete this message";
		deleteBtn.onclick = () => deleteMessage(messageId);
		actions.appendChild(deleteBtn);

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
 * @param {number} depth — rendering depth (for indentation)
 * @param {boolean} onPath — whether this message is on the active path
 * @returns {string} the rendered node's id
 */
function appendMessage(
	role,
	contentType,
	blocks,
	messageId,
	depth = 0,
	onPath = false,
) {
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
	messageEl.style.paddingLeft = `${depth * 24}px`;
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
 * NOTE: childrenByParent must be current — caller must call buildTree() first.
 * @param {Array<Message>} run — the turn's nodes in path order (`[U]`,
 * `[U, …, A]`, or `[U, N, …, A]` with a synthetic staleness notice at span
 * index 1 (chat-flow: run_id NULL, standalone; branch-flow: run_id set,
 * in-card)).
 * @param {number} depth — indentation depth (the user node's index on the path).
 * @param {boolean} onPath — whether this turn is on the active path.
 * @returns {string} the run's terminal node's id — the final assistant node
 * (the branchable leaf) for `[U, …, A]`, the U node itself for `[U]`.
 */
function appendTurn(run, depth, onPath) {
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
	const isBranchNotice = notice !== null && notice.run_id !== null;
	// First index of the run proper (the head): after the U, or after the
	// notice when present.
	const runStart = notice ? 2 : 1;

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
			depth,
			onPath,
		);
		return userNode.id;
	}

	// The run proper ends at the final A node — the branchable leaf.
	const finalNode = run[run.length - 1];
	if (finalNode.role !== "assistant") {
		throw new Error(
			`appendTurn: the turn's last node must be the final assistant (A) node; got role=${finalNode.role} content_type=${finalNode.content_type} id=${finalNode.id}`,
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

	// Interior tool-node validation: every node between the head and the final
	// A must be tool_use/tool_result.
	for (let i = runStart; i < run.length - 1; i++) {
		const node = run[i];
		if (
			node.content_type !== "tool_use" &&
			node.content_type !== "tool_result"
		) {
			throw new Error(
				`appendTurn: node ${i} of the turn (id=${node.id}) must be a tool_use/tool_result node; got role=${node.role} content_type=${node.content_type}`,
			);
		}
	}

	// The user(text) node — the user card, as today.
	appendMessage(
		userNode.role,
		userNode.content_type,
		userNode.content,
		userNode.id,
		depth,
		onPath,
	);

	// 0081 follow-up: the chat-flow notice (run_id NULL, span index 1) is a
	// STANDALONE amber block BETWEEN the user card and the assistant card.
	// `appendNotice` emits no DOM at all in normal mode.
	if (notice && !isBranchNotice) {
		appendNotice(notice, depth + 1);
	}

	// The rest of the turn — ONE assistant card.
	const messageEl = document.createElement("div");
	messageEl.className = "message assistant";
	messageEl.setAttribute("data-msg-id", finalNode.id);
	messageEl.style.paddingLeft = `${(depth + 1) * 24}px`;
	if (onPath) {
		messageEl.style.borderLeft = "3px solid #007bff";
	}

	// Plan 0078 F2: the branch-flow notice is a RUN MEMBER (it carries the
	// run's run_id, plan 0078 F4), so it renders INSIDE the assistant card as
	// the card's FIRST member (the same atomic branching step as the run) — no
	// standalone box. Same developer-mode gating as the standalone box: in
	// normal mode NO DOM is emitted for the notice.
	if (isBranchNotice && JD.state.developerMode) {
		const noticeBody = buildNoticeBody(splitNoticeContent(notice));
		if (noticeBody) {
			noticeBody.className = "notice";
			noticeBody.setAttribute("data-msg-id", notice.id);
			messageEl.appendChild(noticeBody);
		}
	}

	// Activity section: the tool nodes (assistant tool_use / user tool_result)
	// in order. A tool node carries the provider's block array VERBATIM (the
	// transcript keystone): an assistant tool_use message may include a text
	// block alongside its tool blocks (the model's preamble — often an empty
	// string). Per block: tool blocks → collapsible entries; non-empty text
	// blocks → plain text lines; empty text blocks → nothing.
	const toolNodes = run.slice(runStart, -1);
	if (toolNodes.length > 0) {
		const activity = document.createElement("div");
		activity.className = "turn-activity";
		for (const node of toolNodes) {
			for (const block of node.content) {
				if (block.type === "text") {
					if (block.text) {
						const text = document.createElement("div");
						text.className = "activity-text";
						text.innerText = block.text;
						activity.appendChild(text);
					}
				} else if (block.type === "reasoning") {
					// 0052: the model's reasoning, a collapsible entry with
					// the same treatment as the tool entries (array order is
					// preserved — the backend emits reasoning first).
					activity.appendChild(buildReasoningEntry(block));
				} else {
					activity.appendChild(buildActivityEntry(block, node.id));
				}
			}
		}
		messageEl.appendChild(activity);
	}

	// The final A's reasoning blocks (plan 0052, the no-tool case — there is
	// no C node, so the blocks ride on the final node itself): rendered as
	// collapsible entries ABOVE the text, matching the backend's block order
	// (reasoning first). Always rendered when present — no gating; the
	// signature is null on this path and deliberately not rendered.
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

	messagesDiv.appendChild(messageEl);

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return finalNode.id;
}

/**
 * Split a synthetic notice's single text block into the human-readable
 * preamble and the raw marker lines (plan 0078 F2: shared by the chat-flow
 * standalone block (0081 follow-up) and the in-card branch-flow notice). The
 * notice's content
 * is a single `text` block: a human-readable preamble line(s) followed by
 * one marker line per stale/removed app, each of the form `@@jd-app <uuid> …`.
 * Marker lines are exactly the lines whose trimmed form starts with
 * `@@jd-app `.
 * @param {Message} node — the synthetic notice node (one text block).
 * @returns {{ preamble: string, markerLines: string[] }}
 */
function splitNoticeContent(node) {
	const lines = plainTextBlocks(node.content).split("\n");
	/** @type {string[]} */
	const markerLines = [];
	/** @type {string[]} */
	const preambleLines = [];
	for (const line of lines) {
		if (line.trim().startsWith("@@jd-app ")) {
			markerLines.push(line);
		} else {
			preambleLines.push(line);
		}
	}
	return {
		preamble: preambleLines.join("\n").trim(),
		markerLines,
	};
}

/**
 * Build the notice BODY element — the preamble div (`.notice-preamble`) and
 * the raw marker-lines block (`.notice-markers > pre`, kept verbatim) — for
 * a synthetic notice. Returns null when there is nothing to show (empty
 * content — no preamble text, no marker lines): the caller skips the append
 * rather than emit a bare empty box. The caller sets the element's class
 * (standalone `.message.notice` vs in-card `.notice`) and its data-msg-id.
 * @param {{ preamble: string, markerLines: string[] }} parts — the output of
 * splitNoticeContent.
 * @returns {HTMLDivElement | null}
 */
function buildNoticeBody(parts) {
	if (!parts.preamble && parts.markerLines.length === 0) {
		return null;
	}
	const body = document.createElement("div");
	if (parts.preamble) {
		const pre = document.createElement("div");
		pre.className = "notice-preamble";
		pre.innerText = parts.preamble;
		body.appendChild(pre);
	}
	if (parts.markerLines.length > 0) {
		const markers = document.createElement("div");
		markers.className = "notice-markers";
		const pre = document.createElement("pre");
		pre.innerText = parts.markerLines.join("\n");
		markers.appendChild(pre);
		body.appendChild(markers);
	}
	return body;
}

/**
 * Append ONE chat-flow synthetic staleness-notice node (run_id NULL, 0081
 * follow-up) as a STANDALONE amber block between the user card and the
 * assistant card — NOT a card: no chrome, no actions (the backend does not
 * let you edit/branch/delete it), so `attachMessageChrome` is never called
 * here. (The branch-flow interior notice — a run MEMBER that hangs between
 * the U node and the run head — renders INSIDE the assistant card via
 * `appendTurn`, plan 0078 F2, and does NOT come through here.)
 *
 * Developer-mode gating (read from state AT RENDER TIME): when
 * `JD.state.developerMode` is true the notice renders fully (preamble + the
 * raw marker lines verbatim); when false NO DOM is emitted at all — the run
 * model still accounts for the node (the tree renders correctly), only the
 * display is hidden.
 * @param {Message} node — the synthetic notice node (one text block, run_id
 * NULL).
 * @param {number} depth — indentation depth (the run's assistant card depth).
 * @returns {string} the rendered node's id.
 */
function appendNotice(node, depth) {
	if (node.role !== "synthetic") {
		throw new Error(
			`appendNotice: node ${node.id} has role=${node.role} — only synthetic staleness-notice nodes render as notices`,
		);
	}
	// Normal mode: the notice is hidden entirely — no DOM emitted.
	if (!JD.state.developerMode) {
		return node.id;
	}

	const noticeEl = buildNoticeBody(splitNoticeContent(node));
	if (noticeEl) {
		noticeEl.className = "message notice";
		noticeEl.setAttribute("data-msg-id", node.id);
		noticeEl.style.paddingLeft = `${depth * 24}px`;
		messagesDiv.appendChild(noticeEl);
		messagesDiv.scrollTop = messagesDiv.scrollHeight;
	}
	return node.id;
}

/**
 * Append an error message bubble to the messages container.
 * @param {string} text
 */
function appendError(text) {
	const messageEl = document.createElement("div");
	messageEl.className = "message assistant";
	messageEl.setAttribute("data-msg-id", "");

	const content = document.createElement("div");
	content.style.color = "#dc2626";
	content.style.whiteSpace = "pre-wrap";
	content.innerText = text;
	messageEl.appendChild(content);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * Short content snippet for a diagnostic node row (plan 0082 Stage 1): the
 * first 80 chars of the node's plain text (plus a trailing "…" when longer),
 * "(empty)" for a text node with no text.
 * @param {Array<JDContentBlock>} blocks
 * @returns {string}
 */
function diagnosticSnippet(blocks) {
	const text = plainTextBlocks(blocks);
	if (text.length === 0) return "(empty)";
	if (text.length <= 80) return text;
	return `${text.slice(0, 80)}…`;
}

/**
 * Render a loud inline diagnostic for a conversation region that failed to
 * render (plan 0082 Stage 1): the region's nodes — one row each with `id`,
 * `role`, `content_type`, and a short content snippet — plus the thrown error
 * VERBATIM (raw — never obfuscated). It is a repair signal for the REAL
 * USER: always visible, NOT dev-gated.
 *
 * A "stray" like an error bubble (`appendError`): `data-msg-id=""`, so
 * `clearMessagesExcept` removes it on the next navigation and it is
 * re-rendered with the region. No repair — it shows what's there; it does not
 * re-partition, re-render the broken region "correctly", or make it
 * branchable/editable. No validation button (plan 0082 Stage 2).
 * @param {Array<Message | [string, number]>} nodes — the region's nodes in
 * path order, or the active-path [id, variant] pairs when the node objects
 * are not fully available (a path-resolution failure).
 * @param {unknown} err — the thrown value, shown verbatim.
 */
function appendTurnDiagnostic(nodes, err) {
	const messageEl = document.createElement("div");
	messageEl.className = "message render-diagnostic";
	messageEl.setAttribute("data-msg-id", "");

	const heading = document.createElement("div");
	heading.className = "render-diagnostic-heading";
	heading.innerText = "Could not render this region";
	messageEl.appendChild(heading);

	// The region's nodes — one row each (id / role / content_type / snippet).
	// A [id, variant] pair means the node object itself is not available
	// (the path resolution threw).
	const nodeList = document.createElement("div");
	nodeList.className = "render-diagnostic-nodes";
	for (const node of nodes) {
		const row = document.createElement("div");
		row.className = "render-diagnostic-node";
		if (Array.isArray(node)) {
			row.innerText = `id=${node[0]} variant=${node[1]}`;
		} else {
			const snippet =
				node.content_type === "text"
					? diagnosticSnippet(node.content)
					: `[${node.content_type} content: ${node.content.length} block(s)]`;
			row.innerText = `id=${node.id} role=${node.role} content_type=${node.content_type} — ${snippet}`;
		}
		nodeList.appendChild(row);
	}
	messageEl.appendChild(nodeList);

	// The thrown error, verbatim (raw detail — never obfuscated).
	const errorText = err instanceof Error ? err.message : String(err);
	const errorEl = document.createElement("pre");
	errorEl.className = "render-diagnostic-error";
	errorEl.innerText = errorText;
	messageEl.appendChild(errorEl);

	messagesDiv.appendChild(messageEl);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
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
 * The chrome (variant badge + switch-sibling affordance + actions) is
 * attempted INSIDE a `try/catch`: when the node resolves a full run chain
 * the badge + switch surface — the guarantee that BRANCHING POINTS ARE
 * NEVER LOST; when it doesn't (a broken run chain throws), the box still
 * renders, just without the badge. The chrome error is NOT swallowed
 * silently — it is `console.warn`'d (the box + the `markFallbackMessages`
 * corner icon are the signals; this is the diagnostic detail).
 * @param {Message} node — the node to render (its full content).
 * @param {number} depth — indentation depth (depth * 24px, as
 * appendMessage/appendTurn).
 * @param {boolean} onPath — whether the node is on the active path.
 */
function appendNeutralBox(node, depth, onPath) {
	const el = document.createElement("div");
	el.className = "message render-fallback assistant";
	el.setAttribute("data-msg-id", node.id);
	el.style.paddingLeft = `${depth * 24}px`;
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
			el.appendChild(buildActivityEntry(block, node.id));
		} else {
			// Unknown block type — pretty-printed JSON, so nothing is ever
			// hidden (the box is the "ultimate fallback").
			const pre = document.createElement("pre");
			pre.className = "render-fallback-raw";
			pre.innerText = JSON.stringify(block, null, 2);
			el.appendChild(pre);
		}
	}

	// Chrome, attempted (see the JSDoc): the badge + switch-sibling
	// affordance surface when the node resolves a full run chain.
	try {
		attachMessageChrome(el, "assistant", node.id);
	} catch (err) {
		console.warn(
			"[appendNeutralBox] chrome not attached for node",
			node.id,
			"— the node does not resolve a full run chain; the box renders without the badge:",
			err,
		);
	}

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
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
 * 1. WELL-FORMED — `appendTurn` (proper cards: badge + switch +
 *    tool-activity folding). Unchanged behavior.
 * 2. OLD-SHAPE SPLIT — the run ends on trailing misplaced synthetic(s)
 *    (pre-0081 data: run_id NULL, assistant-parented) with a valid
 *    assistant before them: `splitTrailingSynthetics` yields the run proper
 *    `[U, …, A]`, which is itself a valid run — render it via `appendTurn`
 *    (a proper assistant card), then each trailing synthetic via
 *    `appendNotice` (a standalone notice, dev-gated as normal notices).
 * 3. PER-NODE DECOMPOSITION (the ultimate fallback) — walk the region's
 *    nodes and render each as its most specific type: `user` → user card
 *    (`appendMessage`), `synthetic` → notice (`appendNotice`), anything
 *    else (an assistant head/final-A, tool nodes, unknown) → a neutral
 *    full-content box (`appendNeutralBox`).
 *
 * Whenever a fallback (tier 2 or 3) was used, `markFallbackMessages` tags each
 * message the fallback tier rendered with a subtle corner icon (the thrown
 * error verbatim in the `title` tooltip) — the "repair path fired" signal.
 * DEVELOPER-MODE ONLY (see markFallbackMessages): in normal mode the region
 * shows only its content, in developer mode the per-message icons stay.
 * @param {Array<Message>} run — the region's nodes in path order.
 * @param {number} depth — indentation depth (the run's head index on the path).
 * @param {boolean} onPath — whether this run is on the active path.
 */
function appendTurnRobust(run, depth, onPath) {
	// Tier 1: well-formed → proper cards (unchanged behavior).
	try {
		appendTurn(run, depth, onPath);
		return;
	} catch (err) {
		// Tier 2: old-shape split — trailing misplaced synthetic(s) with a
		// valid assistant before them.
		const split = splitTrailingSynthetics(run);
		if (split) {
			const startCount = messagesDiv.children.length;
			try {
				appendTurn(split.proper, depth, onPath);
				for (const s of split.trailing) appendNotice(s, depth + 1);
				markFallbackMessages(startCount, err);
				return;
			} catch (_err2) {
				// The run proper is ALSO malformed (and may have appended the
				// user card before throwing) → fall through to tier 3.
			}
		}
		// Tier 3: per-node decomposition (the ultimate fallback).
		// Re-capture right before the loop: if tier 2's appendTurn threw
		// after appending its user card, that orphan is already in the DOM —
		// the icons go on the tier-3 cards (the ones that actually render),
		// not the orphan.
		const startCount = messagesDiv.children.length;
		for (const node of run) {
			if (node.role === "user") {
				appendMessage(
					"user",
					node.content_type,
					node.content,
					node.id,
					depth,
					onPath,
				);
			} else if (node.role === "synthetic") {
				appendNotice(node, depth + 1);
			} else {
				appendNeutralBox(node, depth + 1, onPath);
			}
		}
		markFallbackMessages(startCount, err);
	}
}

/**
 * Show error details in the error section of a message.
 * @param {string} messageId
 * @param {string} text
 * @param {(() => void) | null} branchFn
 */
function showError(messageId, text, branchFn = null) {
	const messageEl = /** @type {HTMLElement} */ (
		messagesDiv.querySelector(`[data-msg-id="${messageId}"]`)
	);
	if (!messageEl) return;

	let section = /** @type {HTMLElement} */ (
		messageEl.querySelector(".error-section")
	);

	// Lazy create: build the error section DOM on first call.
	if (!section) {
		section = document.createElement("div");
		section.className = "error-section";

		const details = document.createElement("div");
		details.className = "error-details";
		details.style.whiteSpace = "pre-wrap";
		section.appendChild(details);

		const ts = document.createElement("span");
		ts.className = "error-timestamp";
		ts.style.display = "block";
		ts.style.fontSize = "0.8rem";
		ts.style.color = "#6b7280";
		ts.style.marginTop = "0.25rem";
		section.appendChild(ts);

		const btn = document.createElement("button");
		btn.className = "retry-btn";
		btn.style.display = "none";
		btn.style.marginTop = "0.25rem";
		btn.innerText = "Retry";
		section.appendChild(btn);

		messageEl.appendChild(section);
	}

	/** @type {HTMLElement} */ (
		section.querySelector(".error-details")
	).innerText = text;
	/** @type {HTMLElement} */ (
		section.querySelector(".error-timestamp")
	).innerText = new Date().toLocaleTimeString();
	const btn = /** @type {HTMLButtonElement} */ (
		section.querySelector(".retry-btn")
	);
	if (branchFn) {
		btn.style.display = "inline-block";
		btn.onclick = branchFn;
	} else {
		btn.style.display = "none";
	}
	section.classList.add("visible");
}

/**
 * Hide the error section of a message.
 * @param {string} messageId
 */
function hideError(messageId) {
	const messageEl = /** @type {HTMLElement} */ (
		messagesDiv.querySelector(`[data-msg-id="${messageId}"]`)
	);
	if (!messageEl) return;
	const section = /** @type {HTMLElement} */ (
		messageEl.querySelector(".error-section")
	);
	if (!section) return;
	section.classList.remove("visible");
	const btn = /** @type {HTMLButtonElement | null} */ (
		section.querySelector(".retry-btn")
	);
	if (btn) btn.style.display = "none";
}

window.appendMessage = appendMessage;
window.appendTurn = appendTurn;
window.appendNotice = appendNotice;
window.plainTextBlocks = plainTextBlocks;
window.appendError = appendError;
window.appendTurnDiagnostic = appendTurnDiagnostic;
window.appendTurnRobust = appendTurnRobust;
window.splitTrailingSynthetics = splitTrailingSynthetics;
window.appendNeutralBox = appendNeutralBox;
window.markFallbackMessages = markFallbackMessages;
window.showError = showError;
window.hideError = hideError;
window.clearMessages = clearMessages;
window.clearMessagesExcept = clearMessagesExcept;
