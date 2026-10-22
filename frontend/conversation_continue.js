/// <reference path="./global.d.ts" />

/**
 * Run continuation (plan 0099 increment 4): the pending-tool / truncation
 * predicates (pendingToolUses, isContinuationTool, pendingAskCalibration,
 * isTruncatedStopReason, isTruncatedALeaf) and the continue entry points
 * (continueLeafForNode visibility rule, continueRun — the headline feature).
 * Loaded after conversation.js (the flow ops) — continueRun calls back into
 * syncConversation / placeRelayedRow there — and before branching.js.
 * findToolUseBlockById is a private helper (same-file callers only).
 */

/**
 * The pending (unanswered) tool_use blocks at a run leaf (plan 0099 D4): for
 * a C (tool_use) leaf — its own tool_uses; for an R (tool_result) leaf — the
 * parent C's tool_uses MINUS the R's already-answered results. For any other
 * role, empty. Each entry carries the block's id + tool name (the name is the
 * continuation check's key).
 * @param {Message} leaf
 * @returns {Array<{id: string, name: string}>}
 */
function pendingToolUses(leaf) {
	/** @type {Array<{id: string, name: string}>} */
	const pending = [];
	if (leaf.role === "tool_use") {
		for (const block of leaf.content) {
			if (block.type === "tool_use") {
				pending.push({ id: block.id, name: block.name });
			}
		}
	} else if (leaf.role === "tool_result") {
		// The parent is the C node that produced these tool_uses.
		const c = leaf.parent_id ? JD.state.messageById[leaf.parent_id] : null;
		const answered = new Set();
		for (const block of leaf.content) {
			if (block.type === "tool_result") answered.add(block.tool_use_id);
		}
		if (c) {
			for (const block of c.content) {
				if (block.type === "tool_use" && !answered.has(block.id)) {
					pending.push({ id: block.id, name: block.name });
				}
			}
		}
	}
	return pending;
}

/**
 * Whether a tool name is a continuation tool (plan 0099 D6) — resolved
 * against the FULL registry (`JD.state.toolBags`), matching the backend's
 * `all_specs()` source of truth (the continuation designation is a property
 * of the tool, independent of which tools the request offers).
 * @param {string} name
 * @returns {boolean}
 */
function isContinuationTool(name) {
	for (const bag of JD.state.toolBags) {
		for (const tool of bag.tools) {
			if (tool.name === name) return tool.continues;
		}
	}
	return false;
}

/**
 * Locate a tool_use block by id at a run leaf (plan 0048 inc 3b): for a C
 * (tool_use) leaf its own blocks; for an R (tool_result) leaf its parent C's
 * blocks (the C is the node that produced these tool_uses). null when the
 * block is absent — the caller surfaces its own error, no invented default.
 * @param {Message} leaf the run's leaf node (a C or R leaf)
 * @param {string} toolUseId the tool_use block id to find
 * @returns {{type: "tool_use", id: string, name: string, input: Record<string, unknown>} | null}
 */
function findToolUseBlockById(leaf, toolUseId) {
	/** @type {Message | null} */
	let host = null;
	if (leaf.role === "tool_use") {
		host = leaf;
	} else if (leaf.role === "tool_result" && leaf.parent_id) {
		host = JD.state.messageById[leaf.parent_id] ?? null;
	}
	if (!host) return null;
	for (const block of host.content) {
		if (block.type === "tool_use" && block.id === toolUseId) return block;
	}
	return null;
}

/**
 * The pending ask_calibration tool_use at a run leaf (plan 0048 inc 3b, D2):
 * when the leaf is paused on a SINGLE ask_calibration continuation tool_use
 * (exactly one pending tool_use, named `ask_calibration`), returns its id plus
 * the model-composed `question` and `choices` read from the block's `input`
 * (the ask_calibration input_schema is `{question: string, choices: string[]}`).
 * null otherwise — no pending tool, a different tool, or a mixed/multi-tool
 * pause (those keep the generic Continue/prompt flow). A missing or mistyped
 * `input` field is surfaced as empty (question `""` / no choices) — never a
 * thrown or invented default.
 * @param {Message} leaf the run's leaf node (a C or R leaf)
 * @returns {{id: string, question: string, choices: string[]} | null}
 */
function pendingAskCalibration(leaf) {
	const pending = pendingToolUses(leaf);
	if (pending.length !== 1 || pending[0].name !== "ask_calibration")
		return null;
	const block = findToolUseBlockById(leaf, pending[0].id);
	if (!block) return null;
	const question =
		typeof block.input.question === "string" ? block.input.question : "";
	const choices = Array.isArray(block.input.choices)
		? block.input.choices.filter((c) => typeof c === "string")
		: [];
	return { id: block.id, question, choices };
}

/**
 * Whether a raw provider stop/finish reason marks a token-limit truncation
 * (plan 0099 D13): `max_tokens` (Anthropic) or `length` (OpenAI) — the two
 * provider spellings of the backend's `StopReason::MaxTokens`. This is the
 * ONE place the two literals are checked; `isTruncatedALeaf` and the
 * auto-continue render path (render.js `appendTurn`) both delegate here.
 * @param {string | null} stopReason the raw stop reason (null when absent)
 * @returns {boolean}
 */
function isTruncatedStopReason(stopReason) {
	return stopReason === "max_tokens" || stopReason === "length";
}

/**
 * Whether a node is a TRUNCATED assistant leaf (plan 0099 D13): a childless
 * assistant (text) node whose raw stop reason is a token-limit value
 * (`isTruncatedStopReason` — `max_tokens` Anthropic / `length` OpenAI). Such
 * a leaf is RESUMABLE — the run stopped at the token limit (the auto-continue
 * cap, or a run that was truncated and never re-invoked) and a `continue`
 * resumes it (re-injecting the truncation notice and re-invoking the LLM in
 * the same run). A terminal assistant A (any other stop_reason — end_turn /
 * stop / stop_sequence) is NOT resumable.
 * @param {Message} message
 * @returns {boolean}
 */
function isTruncatedALeaf(message) {
	if (message.role !== "assistant") return false;
	// Must be a leaf (no children) to be the run's resumable A leaf.
	const children = JD.state.childrenByParent.get(message.id);
	if (children && children.length > 0) return false;
	return isTruncatedStopReason(message.stop_reason);
}

/**
 * Determine whether a node is a continuable run leaf, and if so the run_id to
 * send (plan 0099 D4). Returns null when the node is NOT a resumable leaf:
 * a node with children (not a leaf), a TERMINAL assistant A (the run is
 * complete), or any other non-continuable role. A U with NO RUN-HEAD children
 * → `{runId: null}` (the run has no head yet — continue STARTS it); a C/R
 * leaf → `{runId: run_id}` (the run already has a head); a TRUNCATED A leaf
 * (plan 0099 D13, `isTruncatedALeaf`) → `{runId: run_id}` (RESUME the existing
 * run — do NOT start a new one); a childless notice parented on a U →
 * `{runId: null}` (the `[U, N]` USER RUN leaf — plan 0099 inc 7, N4/B; plan
 * 0102 first-class: the run is one unit, the N is its leaf, and continue
 * starts the run FROM THE U). The N is recognized in TWO shapes (mirrors the
 * render tier-0 discriminator): run_id NULL (the LEGACY chat-flow notice) and
 * run_id === `r_${U.id}` (the FIRST-CLASS user run, plan 0102 DD1 Option B —
 * the N is the run MEMBER carrying the head-reference token pointing at the U).
 * A branch-flow notice (run_id set to something other than `r_${U.id}`) or the
 * 0016-backfill `r_${N.id}` artifact is NOT a user-run leaf → null.
 *
 * Leaf-ness is role-scoped (plan 0099 inc 7, N4): a run head is a child with
 * `run_id !== null`, and a U is startable iff it has no run-head children —
 * a LEGACY chat-flow notice (run_id NULL — a staleness marker, NOT a run
 * member) is the U's child but does not start the run, so it must not block
 * startability. (A FIRST-CLASS user-run N DOES carry a run_id, so the U under
 * it is not startable directly — the run is addressed through the N leaf.)
 * Non-U leaves (C/R/A/synthetic) must be truly childless; a branch-flow notice
 * (run_id set) is a run MEMBER, never a standalone leaf.
 *
 * The backend is authoritative on legality — this is the affordance's
 * visibility rule only (the frontend never duplicates validation; it decides
 * WHEN to offer the control, and the backend decides whether the op is legal).
 * @param {string} nodeId
 * @returns {{runId: string | null} | null}
 */
function continueLeafForNode(nodeId) {
	const node = JD.state.messageById[nodeId];
	if (!node) return null;
	const children = JD.state.childrenByParent.get(nodeId) ?? [];
	if (node.role === "user") {
		// A U is startable iff it has no run-head children (children with
		// run_id !== null) — a chat-flow synthetic notice (run_id NULL) is
		// not a run head and does not block startability (plan 0099 inc 7, N4).
		if (children.some((c) => c.run_id !== null)) return null;
		return { runId: null };
	}
	// Non-U leaf must be truly childless to be a run leaf.
	if (children.length > 0) return null;
	// A childless notice parented on a U is a USER RUN leaf (plan 0099 inc 7
	// N4/B; plan 0102 first-class): the `[U, N]` run is one unit, the N is its
	// leaf, and continuing it starts the run FROM THE U (run_id null). The N is
	// recognized in TWO shapes (mirrors the render tier-0 discriminator):
	//   - run_id NULL — the LEGACY chat-flow notice (pre-0102 data);
	//   - run_id === `r_${U.id}` — the FIRST-CLASS user run (plan 0102 DD1
	//     Option B): N is the run MEMBER carrying the head-reference token that
	//     points at the U (the run's head / branch point).
	// A branch-flow notice (a run MEMBER of an assistant run, run_id set to
	// something other than `r_${U.id}`) is NOT a user-run leaf — excluded here
	// (it is handled by the run it belongs to, never as a standalone leaf). The
	// 0016-backfill `r_${N.id}` artifact (neither NULL nor `r_${U.id}`) is
	// likewise NOT recognized — it falls through to null (the render-side
	// fallback tier owns it; no special case).
	if (node.role === "synthetic") {
		const parent = node.parent_id ? JD.state.messageById[node.parent_id] : null;
		if (
			parent?.role === "user" &&
			(node.run_id === null || node.run_id === `r_${parent.id}`)
		) {
			return { runId: null };
		}
	}
	if (node.role === "tool_use" || node.role === "tool_result") {
		if (!node.run_id) return null; // contract: C/R members carry run_id
		return { runId: node.run_id };
	}
	// A truncated assistant A (plan 0099 D13): a RESUMABLE leaf — resume the
	// existing run (run_id = the run's id, never null). A terminal A (any
	// other stop_reason) is NOT resumable → falls through to null.
	if (isTruncatedALeaf(node)) {
		if (!node.run_id) return null; // contract: a run member carries run_id
		return { runId: node.run_id };
	}
	return null;
}

/**
 * Continue a resumable run leaf (plan 0099 increment 4 — the HEADLINE
 * feature). Derives the `JDContinueRequest` from the leaf's local state,
 * POSTs to `/conversations/:id/continue`, streams the run (live-placing each
 * relayed row via `placeRelayedRow`), then does the authoritative
 * `syncConversation` on the final line. The backend is authoritative on
 * legality — the frontend never duplicates validation; any rejection is
 * surfaced verbatim (no generic error, no silent fallback).
 *
 * Answer collection: when the leaf is a PURE continuation pause (≥1 pending
 * continuation tool_use and NO pending non-continuation tool_use), a
 * `prompt()` collects the user's answer (the minimal usable UI; matches the
 * existing `editMessage` prompt() style) and sends it as `answer`. Otherwise
 * `answer` is null. A childless U leaf starts the run (run_id = null); a
 * `[U, N]` USER RUN notice leaf (a childless notice parented on a U — plan
 * 0099 inc 7, N4/B; plan 0102 first-class: run_id NULL legacy OR
 * `r_${U.id}` first-class) also starts the run FROM THE U (run_id = null).
 * @param {string} nodeId — the run's leaf node id (a childless U, a C/R leaf on the active path, or a [U, N] user-run notice leaf)
 * @param {JDContinuationAnswer} [preAnswer] - a pre-supplied continuation
 * answer (plan 0048 inc 3b, D2): the inline ask_calibration form sends the
 * chosen answer (a choice label / free-form text / the literal `[skipped]`)
 * verbatim here, bypassing the `prompt()`. When omitted, the prompt() flow
 * below collects it (the generic Continue button). The backend remains
 * authoritative — a stale or mismatched answer is rejected and surfaced.
 * @returns {Promise<boolean>} true on success, false on failure/cancel
 */
async function continueRun(nodeId, preAnswer) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdInput?.value;
	if (!convId) {
		appendError("Continue: no conversation is open.");
		return false;
	}

	// Plan 0111 D2/D3: per-conversation in-flight gate (checked against the
	// CURRENT conversation) with at most one scoped guard bubble — other
	// conversations are unaffected (parallel chats unblocked).
	if (JD.state.inflightGenerations[convId]) {
		showInflightGuard(convId);
		return false;
	}

	const leaf = JD.state.messageById[nodeId];
	if (!leaf) {
		appendError(`Continue: unknown node ${nodeId}`);
		return false;
	}

	// Derive the run_id + the pending tool_uses from the leaf's local state.
	/** @type {string | null} */
	let runId;
	if (leaf.role === "user") {
		runId = null; // childless U — start the run
	} else if (leaf.role === "tool_use" || leaf.role === "tool_result") {
		runId = leaf.run_id;
	} else if (isTruncatedALeaf(leaf)) {
		// A truncated assistant A (plan 0099 D13): RESUME the existing run
		// (run_id = the run's id, never null — a truncated A is a run member).
		runId = leaf.run_id;
	} else if (leaf.role === "synthetic") {
		// A childless notice parented on a U — the `[U, N]` USER RUN leaf
		// (plan 0099 inc 7, N4/B; plan 0102 first-class): continue STARTS the
		// run FROM THE U (runId null). Recognizes BOTH user-run N shapes:
		// the legacy chat-flow N (run_id NULL) and the first-class N
		// (run_id = `r_${U.id}`, the run's head-reference token). A synthetic
		// that is neither — a branch-flow notice, a misplaced notice, or the
		// 0016-backfill `r_${N.id}` shape — is NOT a user-run leaf and must
		// fall through (surfaced, not silently defaulted; continueLeafForNode
		// would never have offered it either).
		const parent = leaf.parent_id ? JD.state.messageById[leaf.parent_id] : null;
		const isUserRunLeaf =
			parent?.role === "user" &&
			(leaf.run_id === null || leaf.run_id === `r_${parent.id}`);
		if (!isUserRunLeaf) {
			appendError(
				`Continue: synthetic notice ${nodeId} (run_id=${leaf.run_id}) is not a [U, N] user-run leaf — its parent is ${parent ? `a ${parent.role} node` : "missing"}; only a childless notice parented on a user node (run_id NULL, or the user-run head-reference 'r_' + U.id) is continuable.`,
			);
			return false;
		}
		runId = null;
	} else {
		appendError(
			`Continue: node ${nodeId} has role=${leaf.role} (stop_reason=${leaf.stop_reason}) — only a childless user leaf, a tool_use/tool_result leaf, a truncated assistant leaf, or a [U, N] user-run notice leaf is continuable.`,
		);
		return false;
	}

	// Pure continuation pause → collect the answer.
	const pending = pendingToolUses(leaf);
	/** @type {JDContinuationAnswer | null} */
	let answer = null;
	if (pending.length > 0 && pending.every((p) => isContinuationTool(p.name))) {
		if (preAnswer !== undefined) {
			// The inline ask_calibration form (plan 0048 inc 3b, D2) pre-supplied
			// the answer (a choice label / free-form text / the literal
			// `[skipped]`) — send it verbatim, no prompt().
			answer = preAnswer;
		} else {
			const text = prompt(
				`This run paused on a continuation tool_use (${pending
					.map((p) => p.name)
					.join(", ")}). Provide the answer to resume:`,
			);
			if (text === null) return false; // the user cancelled
			answer = { tool_use_id: pending[0].id, content: text };
		}
	}

	// Plan 0111 D2: mark THIS (captured) conversation in flight; re-evaluate
	// the gate against the open conversation. An authoritative edit op is
	// beginning — drop any pending/in-flight navigation flush so it can't race
	// this op's sync.
	JD.state.inflightGenerations[convId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();
	// State-driven in-pane "…" (mirrors showConversation's manual-review
	// finding 7): this conversation is now generating, but the pane won't
	// re-render until the first relayed row (placeRelayedRow) — without this
	// a same-conversation Continue shows no in-pane progress until then. Safe:
	// no "…" block exists yet (the prior run's finally removed it, or a
	// navigation wiped #messages), and the first relayed row's wholesale
	// re-render replaces it in the correct host card.
	if (isConversationGenerating(convId)) {
		appendInProgressEllipsis();
	}

	try {
		const response = await fetch(
			window.api(`/conversations/${convId}/continue`),
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify(
					/** @type {JDContinueRequest} */ ({
						run_id: runId,
						// The globally enabled tool NAMES, sent dense-in (the
						// backend validates unknown names — no silent ignore).
						tools: JD.state.enabledTools,
						answer,
						generate_reasoning: JD.state.generateReasoning,
						// Dense pre-op bvcv map (dense in, dense out).
						branch_viewed_child_variant: JD.state.bvcv,
					}),
				),
			},
		);
		if (!response.ok) {
			// Surface the backend's rejection VERBATIM (it names the actual leaf
			// state / the missing answer) — never a generic message.
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to continue run:\n${errMsg}`);
			return false;
		}
		// Stream the run, live-placing each relayed row (O7). The final
		// (type-less) line is the full continue response.
		const data = /** @type {JDContinueResponse} */ (
			await readRunResponse(response, (row) => {
				// Plan 0111 D1: apply a relayed row only while THIS conversation
				// is still the open one.
				if (convIdInput.value === convId) placeRelayedRow(row);
			})
		);
		// NOTE: the continue response carries NO bvcv — the authoritative
		// syncConversation (below) wholesale-replaces it (never merge). Its own
		// D1 guard aborts it if the user navigated away mid-stream.
		await syncConversation(data.conversation_id);
		return true;
	} catch (err) {
		if (err instanceof RunStoppedError) {
			// An explicit stop mid-continuation (plan 0111 Inc 4, D5): the
			// in-flight LLM call was aborted and the run ended at a resumable
			// leaf. NOT an error — no error bubble. Final sync first
			// (authoritative bvcv repair + re-render), THEN the neutral notice
			// (a stray bubble must outlive the re-render), only while this
			// conversation is still the open one (D1).
			if (convIdInput.value === convId) {
				await syncConversation(convId);
				appendInfo(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
			}
			return false;
		}
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Error continuing run:\n${msg}`);
		console.error("continueRun failed:", err);
		return false;
	} finally {
		// Plan 0111 D2: clear THIS (captured) conversation's in-flight bit and
		// re-evaluate the gate against the conversation that is OPEN now.
		// Also drop the conversation from the server-active set (Inc 4 D7):
		// the server cleared its registry entry on the generation's exit, so
		// the morphed button reverts NOW.
		delete JD.state.inflightGenerations[convId];
		delete JD.state.activeGenerations[convId];
		clearInflightGuard(convId);
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now (the open one's entry was
		// already patched by its final sync's response) — how the unseen dot
		// appears for a background conversation.
		window.refetchConversationsIfClosed(convId);
		// The stream is no longer in progress: clear any in-progress "…"
		// placeholder — but only for the conversation that is OPEN (the
		// placeholder is per-viewport). A no-op on the success path
		// (syncConversation's re-render already wiped it); it removes the stale
		// placeholder a mid-run failure left behind.
		// (plan 0099 inc 6, finding 4; plan 0111 D2)
		if (convIdInput.value === convId) removeInProgressEllipsis();
	}
}

window.pendingToolUses = pendingToolUses;
window.isContinuationTool = isContinuationTool;
window.pendingAskCalibration = pendingAskCalibration;
window.isTruncatedStopReason = isTruncatedStopReason;
window.isTruncatedALeaf = isTruncatedALeaf;
window.continueLeafForNode = continueLeafForNode;
window.continueRun = continueRun;
