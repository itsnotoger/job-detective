/// <reference path="./global.d.ts" />

/**
 * DOM rendering (turn): single-message cards (appendMessage) and full turn
 * rendering (appendTurn, render-as-assy). Loaded after render_core.js (uses
 * its messagesDiv, plainTextBlocks, entry builders, attachMessageChrome) and
 * before render_cards.js / render_ladder.js / render_notices.js (appendTurn
 * calls appendUserRun at runtime — the call is inside the body, so load order
 * only needs to satisfy top-level evaluation).
 */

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
		messageEl.style.borderLeft = "3px solid var(--jd-blue)";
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
		messageEl.style.borderLeft = "3px solid var(--jd-blue)";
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
		// N's run_id, exactly like the C/R run terminal in appendRunCard) and
		// Branch (showBranch — the same "start over" path, 0112 item 2) but no
		// Edit / Fork (the run is not a stable leaf yet) and no Delete
		// (deleteMessage has no route for a synthetic run member — it throws;
		// and the stream is in flight). Continue is absent by the existing
		// rule: continueLeafForNode returns null for N (a synthetic whose
		// parent is not the anchor U).
		attachMessageChrome(messageEl, "synthetic", finalNode.id, {
			hideEdit: true,
			hideFork: true,
			hideDelete: true,
			showSiblings: true,
			showBranch: true,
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

window.appendMessage = appendMessage;
window.appendTurn = appendTurn;
