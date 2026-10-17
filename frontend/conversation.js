/// <reference path="./global.d.ts" />

/**
 * Conversation management: show, send, delete.
 */

/**
 * Update the read-only conversation-model display (the `#conversation-model`
 * element in the conversation header). Distinct from the top-bar DEFAULT model
 * selector: this is the model the open conversation actually answers with.
 * Shows the model name when known, else the raw id, else nothing.
 * @param {string} modelId
 */
function updateConversationModelDisplay(modelId) {
	const el = document.getElementById("conversation-model");
	if (!el) return;
	if (!modelId || modelId.trim() === "") {
		el.innerText = "";
		el.title = "";
		return;
	}
	const m = JD.state.models.find((x) => x.id === modelId);
	const label = m ? m.name : modelId;
	el.innerText = `Model: ${label}`;
	el.title = modelId;
}

/**
 * Show a conversation by ID.
 * @param {string} conversationId
 * @param {string} modelId
 */
async function showConversation(conversationId, modelId) {
	const s = JD.state;
	if (s.isFetchingConversation.value) return;
	s.isFetchingConversation.value = true;

	// A conversation switch is an authoritative re-fetch: drop any pending
	// navigation flush (and invalidate in-flight ones) so a stale echo can't
	// wholesale-replace this conversation's bvcv, and clear the prior view's
	// stale-child state (it is per-view session state).
	cancelViewFlush();
	s.staleChildren = {};

	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	const modelIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-model-id")
	);
	const headerInfo = /** @type {HTMLElement | null} */ (
		document.getElementById("header-info")
	);

	convIdInput.value = conversationId;
	// The open conversation's OWN model (from the sidebar list) — stored in the
	// cross-module channel and shown read-only in the header. The top-bar
	// DEFAULT selector is deliberately NOT touched: an open conversation keeps
	// its own model, locked at creation (backend chat.rs:109 / forking.rs:143).
	if (modelId?.trim()) {
		modelIdInput.value = modelId;
	} else {
		modelIdInput.value = "";
	}
	updateConversationModelDisplay(modelId);

	// The linked jobs (0044 m2m) — reset them here and let
	// syncConversation's authoritative GET /conversations/:id/applications
	// fill them back in. Showing the prior conversation's links would be a
	// lie during the fetch.
	JD.state.currentConversationApplicationIds = [];
	const jobDisplay = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (jobDisplay) {
		jobDisplay.innerHTML = "";
		jobDisplay.title = "";
	}

	// Selecting a conversation returns to the conversation view.
	switchView("conversation");

	// Update active state in sidebar
	for (const li of document.querySelectorAll("#sidebar-list li")) {
		li.classList.remove("active");
	}
	const activeItem = document.querySelector(
		`#sidebar-list li[data-conv-id="${conversationId}"]`,
	);
	if (activeItem) {
		activeItem.classList.add("active");
	}

	// Load conversation history
	clearMessages();
	if (headerInfo) {
		headerInfo.innerText = `Conversation: ${conversationId.slice(0, 8)}`;
	}

	try {
		// Seed bvcv + rebuild the tree from the authoritative GET.
		await syncConversation(conversationId);
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Error loading conversation:\n${msg}`);
		console.error("showConversation failed:", err);
	} finally {
		s.isFetchingConversation.value = false;
	}
}

/**
 * Primary sync rule: rebuild the whole conversation state from a fresh
 * GET /conversations/:id — messages + selected_path_variants + bvcv all come
 * from that one authoritative response. Wholesale-replaces bvcv (never
 * merges, never defaults a missing key), rebuilds activePath as [id, variant]
 * pairs (keeping the variant), rebuilds messageById, then re-renders.
 *
 * Called on load (showConversation) and after every edit op (chat, branch,
 * fork, edit, delete).
 *
 * Also refreshes the shared job cache (GET /applications) BEFORE the header
 * chips render (0086 I1a): the chips resolve their labels from that cache,
 * so a mid-conversation create_application must land in it first — one
 * local query per sync keeps the rule uniform (no per-operation special
 * cases) and also fixes stale labels when returning to an older
 * conversation after the app changed elsewhere.
 * @param {string} conversationId
 * @returns {Promise<boolean>} true on success, false if the GET failed
 */
async function syncConversation(conversationId) {
	const response = await fetch(window.api(`/conversations/${conversationId}`));
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response);
		appendError(`Failed to sync conversation:\n${errMsg}`);
		console.error("syncConversation failed:", errMsg);
		return false;
	}
	const data = await response.json();

	// Wholesale-replace the dense bvcv map from the authoritative response.
	JD.state.bvcv = data.branch_viewed_child_variant;

	// Authoritative model for this conversation (from the fresh GET). Kept in
	// the cross-module channel and shown read-only in the header.
	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	if (modelIdInput) modelIdInput.value = data.model_id ?? "";
	updateConversationModelDisplay(data.model_id ?? "");

	// The open conversation's linked jobs (0044 m2m; replaced the single
	// conversations.application_id column; 0045 membership) — the
	// authoritative GET /conversations/:id/applications returns the full
	// Application[] (M:N: a conversation can link several jobs). Rendered as
	// interactive member chips in the header. On failure: leave the state
	// as-is (fresh-open:
	// showConversation already reset it to [] with the display cleared;
	// post-edit: edits never touch links, so the prior ids are still
	// accurate), surface the raw detail, and fail the sync — no
	// half-update.
	let linkedApps;
	try {
		const appsResp = await fetch(
			window.api(`/conversations/${data.id}/applications`),
		);
		if (!appsResp.ok) {
			throw new Error(
				`GET /conversations/${data.id}/applications failed (HTTP ${appsResp.status}): ${await extractErrorMessage(appsResp)}`,
			);
		}
		linkedApps = await appsResp.json();
		if (!Array.isArray(linkedApps)) {
			throw new Error(
				`GET /conversations/${data.id}/applications returned a non-array body: ${JSON.stringify(linkedApps)}`,
			);
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Failed to load the conversation's linked jobs:\n${msg}`);
		console.error("syncConversation linked-jobs fetch failed:", err);
		return false;
	}
	JD.state.currentConversationApplicationIds = linkedApps.map((a) => a.id);
	// 0086 I1a: refresh the shared job cache BEFORE the chips render, so the
	// labels resolve from the FRESH list (an ungated fetchApplications — every
	// sync refreshes; a fetch already in flight is left to settle, its own
	// render follows).
	await fetchApplications();
	await window.updateConversationJobDisplay(
		JD.state.currentConversationApplicationIds,
	);

	// Rebuild activePath from selected_path_variants, KEEPING the variant
	// (root → leaf [id, variant] pairs — never discard the variant).
	JD.state.activePath.length = 0;
	if (Array.isArray(data.selected_path_variants)) {
		for (const pair of data.selected_path_variants) {
			JD.state.activePath.push([pair[0], pair[1]]);
		}
	}

	// Wholesale-rebuild messageById.
	for (const key of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[key];
	}
	if (data.messages && Array.isArray(data.messages)) {
		for (const msgRow of data.messages) {
			// `content` is the decoded content-block array (plan 0041 Phase 3
			// GET boundary); `content_type` names the node's kind. The mapping
			// is shared with the live incremental placement (plan 0099 O7).
			JD.state.messageById[msgRow.id || ""] = messageFromWireRow(msgRow);
		}
	}

	// Build the tree from all messages, then render the active path.
	buildTree();
	if (JD.state.activePath.length > 0) {
		renderTree();
	} else if (data.messages && data.messages.length > 0) {
		appendError("This conversation has no messages on the active path.");
	}
	return true;
}

/**
 * Map a persisted wire row (a `GET /conversations/:id` row — the
 * `ApiConversationMessage` load shape — or an O7-enriched relayed row) into
 * the in-memory `messageById` entry shape. This is the EXACT mapping
 * `syncConversation` uses (drop `conversation_id`/`created_at`/
 * `branch_viewed_child_variant`, `parent_message_id` → `parent_id`, keep
 * `run_id`/`variant`/`role`/`content`/`content_type`). It is shared by the
 * authoritative re-fetch AND the live incremental placement (plan 0099 O7:
 * a relayed row is byte-equivalent to a GET row, so there is no second
 * placement logic).
 * @param {JDWireMessage} row
 * @returns {Message}
 */
function messageFromWireRow(row) {
	return {
		id: row.id || "",
		// The wire sends role as a plain string; the values are exactly the
		// JDRole set (cast: the backend only emits those).
		role: /** @type {JDRole} */ (row.role),
		content: /** @type {Array<JDContentBlock>} */ (row.content),
		content_type: /** @type {string} */ (row.content_type),
		// The run this node belongs to ('r_' + head id); null for U nodes.
		run_id: row.run_id ?? null,
		// Raw provider stop/finish reason (plan 0099 D13): carried through
		// verbatim. `null` stays `null` — no `|| fallback` (a terminal/unknown
		// reason or a non-assistant row is legitimately null).
		stop_reason: row.stop_reason ?? null,
		// No fallback: the wire always sends variant, and 0 is the
		// run-internal sentinel (U nodes, C/R members — plan 0050).
		// `|| 1` would silently store 1 where the model says 0.
		variant: row.variant,
		parent_id: row.parent_message_id || null,
	};
}

/**
 * Live incremental placement of a single relayed persisted row (plan 0099
 * increment 4, O7-enrich). Each relayed row is the run's current committed
 * leaf (relayed per the D8 atomicity unit, in tree order), so: place it in
 * messageById (the exact sync shape), rebuild the tree, and re-render the
 * visible path, which is the parent-pointer walk from this node to the root
 * (wholesale-replacing activePath — never merging). bvcv is NOT touched
 * during the stream: the render path reads childrenByParent + resolveRunAnchor
 * (not bvcv), and the authoritative `syncConversation` on the final line
 * wholesale-replaces bvcv. Live placement is a PREVIEW; the final re-fetch is
 * authoritative.
 * @param {JDWireMessage} row
 */
function placeRelayedRow(row) {
	JD.state.messageById[row.id] = messageFromWireRow(row);
	buildTree();
	// Derive the visible path: walk parent pointers from this node to the root.
	// Tree order guarantees the parent is already placed (it was relayed
	// earlier), so the walk always terminates at the root.
	/** @type {Array<[string, number]>} */
	const path = [];
	let curId = row.id;
	while (curId) {
		const node = JD.state.messageById[curId];
		if (!node) break;
		path.unshift([node.id, node.variant]);
		if (!node.parent_id) break;
		curId = node.parent_id;
	}
	JD.state.activePath.length = 0;
	for (const pair of path) JD.state.activePath.push(pair);
	renderTree();
	// This relayed row is the run's current committed leaf (the run is still in
	// progress — the terminal leaf is the stream's final, type-less line, which
	// never reaches here). Re-show the standalone in-progress "…" assistant
	// block as the last block of #messages, surviving this wholesale re-render;
	// it is removed by the final syncConversation re-render (or
	// removeInProgressEllipsis on a mid-run failure). (plan 0099 inc 7, N2/N3/N5)
	appendInProgressEllipsis();
}

/**
 * Send a message to the current conversation.
 * @param {string} text
 * @returns {Promise<boolean>} true on success, false on failure
 */
async function sendMessage(text) {
	/** @type {State} */
	const s = JD.state;

	if (!text || typeof text !== "string") {
		appendError("Cannot send: message text is empty or invalid.");
		return false;
	}

	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const modelSelect = /** @type {HTMLSelectElement | null} */ (
		document.getElementById("model-select")
	);
	const headerInfo = /** @type {HTMLElement | null} */ (
		document.getElementById("header-info")
	);
	const messageInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("message-input")
	);

	if (s.isSending.value) {
		appendError("Already sending a message — please wait.");
		return false;
	}

	// Guard against missing DOM element (should never happen in practice).
	if (!convIdInput) {
		appendError("Internal error: missing conversation ID input element.");
		return false;
	}

	const conversationId = convIdInput.value;

	s.isSending.value = true;
	// An authoritative edit op is beginning — drop any pending navigation flush
	// and invalidate any in-flight one so it can't race this op's sync.
	cancelViewFlush();

	try {
		const url = window.api("/");
		// parent_id: last message on active path (its id), or null for new
		// conversations.
		const parentId =
			JD.state.activePath.length > 0
				? JD.state.activePath[JD.state.activePath.length - 1][0]
				: null;

		const response = await fetch(url, {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				message: text,
				conversation_id: conversationId || null,
				model_id: /** @type {string} */ (modelSelect?.value ?? ""),
				parent_id: parentId,
				// Dense pre-op bvcv map (dense in, dense out).
				branch_viewed_child_variant: JD.state.bvcv,
				// The globally enabled tool NAMES (plan 0041 Phase 3), sent
				// dense-in on every request. Empty set → the model gets no tools
				// (the backend validates unknown names — no silent ignore).
				tools: JD.state.enabledTools,
				// Whether the model may GENERATE reasoning this turn (plan
				// 0052). Controls generation only — persistence and re-feed
				// are unconditional.
				generate_reasoning: JD.state.generateReasoning,
				// kind (plan 0046 D3): sent ONLY on creation (no conversation_id
				// yet) and ONLY when the launcher marked the pending kind
				// 'insight'; omitted otherwise so the backend defaults to
				// 'chat'. The pending kind is consumed (cleared) below once this
				// creation succeeds.
				...(!conversationId && JD.state.pendingConversationKind === "insight"
					? { kind: "insight" }
					: {}),
			}),
		});

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			if (messageInput) messageInput.value = text;
			appendError(`Failed to send message:\n${errMsg}`);
			// A generation rejection (a 400 validation error — the parent is
			// not a valid generation point, or the bvcv payload is structurally
			// invalid): offer the validation flow alongside the error bubble. A
			// 5xx transport/server failure or a 404 is NOT a validation problem,
			// so no affordance there (no string-matching — the validate endpoint
			// reports the truth: violations with their solutions, or a clean
			// conversation).
			if (response.status === 400) {
				const messagesEl = /** @type {HTMLDivElement | null} */ (
					document.getElementById("messages")
				);
				if (messagesEl) showValidationAffordance(messagesEl);
			}
			console.error("sendMessage failed:", errMsg);
			return false;
		}

		// NDJSON run stream (plan 0099): drain to completion, get the full
		// response. Each relayed row (O7-enrich) is live-placed via
		// placeRelayedRow; the final (type-less) line is the full chat
		// response. Mid-run failure throws with the raw error detail, which
		// the catch below surfaces via appendError.
		const data = /** @type {JDChatResponse} */ (
			await readRunResponse(response, placeRelayedRow)
		);

		// Validate the STRUCTURAL fields — fail loudly if not. `reply` is NOT
		// checked: it is `null` (not omitted) when the run PAUSEd at a
		// continuation C-leaf (plan 0099 D4 — a valid in-progress state), so a
		// truthiness test on it would fire a spurious "unexpected format" error
		// on every pause. The reply text is never appended here — it renders via
		// the syncConversation re-fetch below — so its value is irrelevant to
		// this gate.
		if (!data.conversation_id || !data.user_message_id) {
			const badResp = JSON.stringify(data).slice(0, 300);
			console.error("sendMessage: unexpected response format:", badResp);
			appendError(`Chat endpoint returned unexpected format:\n${badResp}`);
			return false;
		}

		// Wholesale-replace the dense bvcv map from the post-op response.
		JD.state.bvcv = data.branch_viewed_child_variant;

		// Switch to (or stay on) the authoritative conversation id.
		convIdInput.value = data.conversation_id;
		const modelIdInput = /** @type {HTMLInputElement} */ (
			document.getElementById("current-model-id")
		);
		modelIdInput.value = data.model_id;

		if (!conversationId) {
			if (headerInfo) headerInfo.innerText = "New Conversation";
			// A new conversation was just created — consume (clear) the pending
			// kind; it applied to this creation only (plan 0046 D3).
			JD.state.pendingConversationKind = undefined;
			// Refresh sidebar: a new conversation was just created.
			window.fetchConversations();
		} else {
			if (headerInfo)
				headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0, 8)}`;
		}

		// Primary sync rule: full re-fetch + rebuild from the authoritative GET.
		await syncConversation(data.conversation_id);

		return true;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		if (messageInput) messageInput.value = text;
		appendError(`Error connecting to backend:\n${msg}`);
		console.error("sendMessage failed:", err);
		return false;
	} finally {
		s.isSending.value = false;
		// The stream is no longer in progress: clear any in-progress "…"
		// placeholder. A no-op on the success path (syncConversation's
		// re-render already wiped it); it removes the stale placeholder a
		// mid-run failure left behind (that path never triggers the final
		// sync). (plan 0099 inc 6, finding 4)
		removeInProgressEllipsis();
	}
}

/**
 * Delete from the current conversation. The delete unit is the card's role
 * (plan 0050: the run as unit of operation): an ASSISTANT terminal OR a C/R run
 * terminal (a continuation C-leaf — plan 0099 inc 7, Fix 1b) deletes the WHOLE
 * run via DELETE /conversations/:id/runs/:run_id (run_id read off the terminal
 * leaf); a USER card deletes the node via DELETE /conversations/:id/messages/:id.
 * Both endpoints take the same body (`delete_sibling_set: true` deletes all
 * sibling runs / the whole sibling set). A C/R node that is NOT a run terminal
 * (a degenerate node in a neutral fallback box) is NOT routed here — it uses the
 * role-agnostic node-delete path, `deleteNode` (Fix 3). Any other role throws.
 * @param {string} messageId — the card's node id (the run's final leaf for
 * assistant / C/R-run-terminal cards)
 */
async function deleteMessage(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	const target = JD.state.messageById[messageId];
	if (!target) return;

	if (!confirm("Delete this message?")) return;

	// An authoritative edit op is beginning — gate navigation and drop any
	// pending/in-flight navigation flush so it can't race this op's sync.
	JD.state.isSending.value = true;
	cancelViewFlush();

	// The contract checks below (a missing run_id/head/anchor, a non-
	// deletable role) THROW INSIDE the try: they are surfaced via the catch's
	// appendError, never an unhandled rejection (the delete onclick drops the
	// returned promise, so an uncaught throw would silently drop the delete
	// with no DELETE fetch and no error bubble).
	let deleteSiblingSet = false;
	let targetUrl;
	try {
		// Default delete mode deletes only the target (delete_sibling_set:
		// false). Expose the sibling-set option as a simple confirm when the
		// target has siblings.
		// Run delete for an ASSISTANT terminal OR a C/R run terminal (a
		// continuation C-leaf — plan 0099 inc 7, Fix 1b): both carry run_id as
		// the run's identity, read off the terminal leaf (the run-aware
		// fallback's C/R terminal is a run LEAF). A missing run_id/head/anchor
		// is a contract violation — throw, no fallback. (A C/R node in a
		// degenerate neutral box is NOT routed here — it uses the role-agnostic
		// node-delete path, deleteNode, Fix 3.)
		if (
			target.role === "assistant" ||
			target.role === "tool_use" ||
			target.role === "tool_result"
		) {
			const runId = target.run_id;
			if (!runId) {
				throw new Error(
					`deleteMessage: run card ${messageId} (role=${target.role}) has no run_id — contract violation (a run terminal carries its run's id)`,
				);
			}
			const head = JD.state.messageById[runId.slice(2)];
			if (!head) {
				throw new Error(
					`deleteMessage: run ${runId} has no head (id=${runId.slice(2)}) — contract violation`,
				);
			}
			// Sibling-set confirm maps to the flag: confirm when the run's
			// BRANCH POINT has more than one child (plan 0078 F1: resolved
			// through the run's anchor U — same-run members — a branch-flow
			// notice N carries the run's run_id and hangs between the head
			// and U; plan 0102 DD3: for a first-class user run the branch
			// point is the USER-RUN N — its children are the sibling
			// assistant runs, the anchor U's only child being the N itself).
			const { anchor, topmost } = resolveRunAnchor(head);
			const branchPoint = branchPointOf(anchor, topmost);
			const siblings = JD.state.childrenByParent.get(branchPoint.id);
			if (siblings && siblings.length > 1) {
				deleteSiblingSet = confirm(
					"This run has sibling branches. Delete the whole sibling set?",
				);
			}
			targetUrl = window.api(
				`/conversations/${convIdInput.value}/runs/${runId}`,
			);
		} else if (target.role === "user") {
			// Node delete (existing): sibling-set confirm when the node's
			// parent has more than one child.
			if (target.parent_id) {
				const siblings = JD.state.childrenByParent.get(target.parent_id);
				if (siblings && siblings.length > 1) {
					deleteSiblingSet = confirm(
						"This message has sibling branches. Delete the whole sibling set?",
					);
				}
			}
			targetUrl = window.api(
				`/conversations/${convIdInput.value}/messages/${messageId}`,
			);
		} else {
			throw new Error(
				`deleteMessage: card ${messageId} has role=${target.role} — only user cards, assistant terminals, and C/R run terminals are deletable here (a degenerate C/R/synthetic node in a neutral box uses the role-agnostic node-delete, deleteNode)`,
			);
		}

		const response = await fetch(targetUrl, {
			method: "DELETE",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				branch_viewed_child_variant: JD.state.bvcv,
				delete_sibling_set: deleteSiblingSet,
			}),
		});
		if (response.ok) {
			// Wholesale-replace bvcv from the post-op response.
			const data = await response.json();
			JD.state.bvcv = data.branch_viewed_child_variant;
			// Primary sync rule: full re-fetch + rebuild.
			await syncConversation(convIdInput.value);
		} else {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to delete message: ${errText}`);
	} finally {
		JD.state.isSending.value = false;
	}
}

/**
 * Node-delete by id for the NEUTRAL FALLBACK BOX (plan 0099 inc 7, Fix 3):
 * DELETE /conversations/:id/messages/:id — role-AGNOSTIC at the backend, so it
 * works for ANY node the fallback tier surfaced (including a C/R member that
 * deleteMessage would reject, since a degenerate node has no resolvable run
 * chain to run-delete). This is the delete the neutral box ALWAYS renders,
 * decoupled from the rest of the chrome (which may fail to attach).
 *
 * A plain target-only delete (delete_sibling_set: false): the fallback box never
 * offers the sibling-set confirm (a degenerate node's sibling set is not a
 * meaningful unit to confirm against). A missing node id / conversation is a
 * contract violation — surfaced via the catch's appendError (never an unhandled
 * rejection: the delete onclick drops the returned promise, so an uncaught throw
 * would silently drop the delete with no DELETE fetch and no error bubble).
 * @param {string} nodeId — the box's node id (any role).
 */
async function deleteNode(nodeId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	const target = JD.state.messageById[nodeId];
	if (!target) return;

	if (!confirm("Delete this message?")) return;

	// An authoritative edit op is beginning — gate navigation and drop any
	// pending/in-flight navigation flush so it can't race this op's sync.
	JD.state.isSending.value = true;
	cancelViewFlush();

	try {
		const response = await fetch(
			window.api(`/conversations/${convIdInput.value}/messages/${nodeId}`),
			{
				method: "DELETE",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					branch_viewed_child_variant: JD.state.bvcv,
					delete_sibling_set: false,
				}),
			},
		);
		if (response.ok) {
			// Wholesale-replace bvcv from the post-op response.
			const data = await response.json();
			JD.state.bvcv = data.branch_viewed_child_variant;
			// Primary sync rule: full re-fetch + rebuild.
			await syncConversation(convIdInput.value);
		} else {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to delete message: ${errText}`);
	} finally {
		JD.state.isSending.value = false;
	}
}

/**
 * Edit a message (any role): prompt for new text, persist it with a real PUT,
 * then full re-fetch + rebuild.
 *
 * Edit semantics: a content-only edit does NOT re-ask the backend. If the
 * edited node is a non-leaf USER message, the assistant child(ren) below it
 * were written to the OLD text and become stale — the max child variant at
 * edit time is recorded so render can flag those children (later Branch
 * variants, being higher, stay fresh). Never silently regenerated.
 * @param {string} messageId
 */
async function editMessage(messageId) {
	const msg = JD.state.messageById[messageId];
	if (!msg) return;

	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	// `msg.content` is a content-block array (plan 0041 Phase 3) — the edit
	// prompt works on the plain-text view (the edit endpoint accepts plain
	// text; the backend wraps it in a Text block).
	const newText = prompt("Edit this message:", plainTextBlocks(msg.content));
	if (newText === null || newText.trim() === "") return;

	// Compute the max child variant up front (a content-only edit leaves the
	// child set unchanged) so we can flag those children stale only on success.
	let maxChildVariant = 0;
	if (msg.role === "user") {
		const children = JD.state.childrenByParent.get(messageId);
		if (children) {
			for (const c of children) {
				if (c.variant > maxChildVariant) maxChildVariant = c.variant;
			}
		}
	}

	// An authoritative edit op is beginning — gate navigation and drop any
	// pending/in-flight navigation flush so it can't race this op's sync.
	JD.state.isSending.value = true;
	cancelViewFlush();

	try {
		const response = await fetch(
			window.api(`/conversations/${convIdInput.value}/messages/${messageId}`),
			{
				method: "PUT",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					content: newText.trim(),
					branch_viewed_child_variant: JD.state.bvcv,
				}),
			},
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to edit message:\n${errMsg}`);
			return;
		}
		// Wholesale-replace bvcv from the post-op response.
		const data = await response.json();
		JD.state.bvcv = data.branch_viewed_child_variant;
		// Flag the edited non-leaf user message's children as stale (written to
		// the old text). syncConversation's re-fetch does NOT clear this — it is
		// per-view session state, cleared only on a conversation (re)fetch.
		if (msg.role === "user" && maxChildVariant > 0) {
			JD.state.staleChildren[messageId] = maxChildVariant;
		}
		// Primary sync rule: full re-fetch + rebuild.
		await syncConversation(convIdInput.value);
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to edit message: ${errText}`);
	} finally {
		JD.state.isSending.value = false;
	}
}

/**
 * Append a "Show validation" button to `container` (the error display next
 * to a generation rejection: the appendError bubble in chat, the
 * `.error-section` in branch). Clicking it opens the read-only validation
 * panel (openValidation) — the validate endpoint reports the truth:
 * violations (solutions as plain text), or a clean conversation.
 * @param {HTMLElement} container
 */
function showValidationAffordance(container) {
	const wrap = document.createElement("div");
	wrap.className = "validation-affordance";

	const btn = document.createElement("button");
	btn.className = "validation-affordance-btn";
	btn.innerText = "Show validation";
	btn.title =
		"Inspect this conversation for violations (validate) and read their solutions";
	btn.onclick = () => {
		openValidation();
	};

	wrap.appendChild(btn);
	container.appendChild(wrap);
}

/**
 * Read-only validation (plan 0055 Inc 1): GET /conversations/:id/validate
 * and render the violations in a `.validation-panel` in the conversation
 * view — one row per violation: the translated label (VIOLATION_COPY, keyed
 * by the backend's semantic `type`), a snippet identifying the violating
 * node, the translated description, and the solutions as PLAIN TEXT (the
 * user reads them and acts via the normal UI — no fix actions, no apply
 * button).
 *
 * Contract: the backend sends semantic keys (`type`, `node_id`,
 * `on_active_path`) — all English copy is frontend-owned. If the backend
 * ever sends a type with no copy entry (contract drift), the raw type is
 * surfaced as the label plus an explicit error marker — never a generic
 * "unknown" note (no fallback that hides issues).
 *
 * Idempotent: when the panel is already open it is refreshed in place
 * (contents replaced), never stacked. A clean conversation shows the clean
 * note and the panel can be dismissed (the Close button).
 */
async function openValidation() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdInput?.value;
	if (!convId) {
		appendError("Validation: no conversation is open.");
		return;
	}

	let data;
	try {
		const response = await fetch(
			window.api(`/conversations/${convId}/validate`),
		);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to validate conversation:\n${errMsg}`);
			return;
		}
		// Parse via text so a malformed body is surfaced RAW (the body IS the
		// diagnostic — never a silent fallback).
		const body = await response.text();
		try {
			data = /** @type {JDValidateResponse} */ (JSON.parse(body));
		} catch {
			appendError(
				`Validation endpoint returned unparseable JSON:\n${body.trim() || "(empty body)"}`,
			);
			return;
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Failed to validate conversation:\n${msg}`);
		return;
	}

	// Validate the response shape — fail loudly if not (no fallback).
	if (!data || !Array.isArray(data.violations)) {
		appendError(
			`Validation endpoint returned unexpected format (missing "violations" array):\n${JSON.stringify(data).slice(0, 300)}`,
		);
		return;
	}

	const messagesDiv = /** @type {HTMLDivElement | null} */ (
		document.getElementById("messages")
	);
	if (!messagesDiv) {
		appendError("Internal error: missing #messages element.");
		return;
	}

	// Idempotent: refresh the open panel in place rather than stacking a
	// second one.
	let panel = /** @type {HTMLElement | null} */ (
		messagesDiv.querySelector(".validation-panel")
	);
	if (panel) {
		panel.innerHTML = "";
	} else {
		panel = document.createElement("div");
		panel.className = "validation-panel";
		messagesDiv.appendChild(panel);
	}

	const header = document.createElement("div");
	header.className = "validation-header";
	const title = document.createElement("span");
	title.className = "validation-title";
	title.innerText = `Conversation validation (${data.violations.length} violation${data.violations.length === 1 ? "" : "s"})`;
	header.appendChild(title);
	const closeBtn = document.createElement("button");
	closeBtn.className = "validation-close-btn";
	closeBtn.innerText = "Close";
	closeBtn.title = "Dismiss the validation panel";
	closeBtn.onclick = () => {
		panel?.remove();
	};
	header.appendChild(closeBtn);
	panel.appendChild(header);

	if (data.violations.length === 0) {
		const clean = document.createElement("div");
		clean.className = "validation-clean";
		clean.innerText = "No violations — this conversation is clean.";
		panel.appendChild(clean);
	} else {
		for (const violation of data.violations) {
			// The backend sends a semantic key; the frontend owns the copy.
			// Contract drift (a type with no copy entry) is surfaced RAW —
			// never a generic "unknown" note (no fallback that hides issues).
			const copy = VIOLATION_COPY[violation.type];
			const hasCopy = copy !== undefined;

			const row = document.createElement("div");
			row.className = "validation-row";

			const typeTag = document.createElement("span");
			typeTag.className = "validation-type";
			typeTag.innerText = hasCopy ? copy.label : violation.type;
			if (violation.on_active_path) {
				typeTag.title = "On the active path — blocks generation";
				typeTag.classList.add("on-path");
			}
			row.appendChild(typeTag);

			const levelBadge = document.createElement("span");
			levelBadge.className = `validation-level ${violation.level}`;
			levelBadge.innerText = violation.level;
			levelBadge.title =
				violation.level === "warning"
					? "Warning — this conversation may be broken"
					: "Error — a real structural problem";
			row.appendChild(levelBadge);

			// Snippet: first 40 chars of the node's text, else its uuid.
			const snippet = document.createElement("span");
			snippet.className = "validation-snippet";
			snippet.title = violation.node_id;
			snippet.innerText = violationSnippet(violation.node_id);
			row.appendChild(snippet);

			if (hasCopy) {
				const desc = document.createElement("div");
				desc.className = "validation-desc";
				desc.innerText = copy.description;
				row.appendChild(desc);

				// Solutions — the user reads them and acts via the normal UI
				// (no fix actions in the panel). Each solution carries
				// `available`: when false the UI can't do it yet, so the line
				// is dimmed with a "(not yet)" marker — never dropped.
				const solutions = document.createElement("div");
				solutions.className = "validation-solutions";
				solutions.innerText = "Solutions:";
				const list = document.createElement("ul");
				list.className = "validation-solutions-list";
				for (const solution of copy.solutions) {
					const li = document.createElement("li");
					li.innerText = solution.available
						? solution.text
						: `${solution.text} (not yet)`;
					if (!solution.available) {
						li.classList.add("validation-solution-unavailable");
					}
					list.appendChild(li);
				}
				solutions.appendChild(list);
				row.appendChild(solutions);
			} else {
				// Explicit visible error marker: the raw type IS the label;
				// this names the gap precisely (the machine fields — snippet,
				// on-path — still show above).
				const missing = document.createElement("div");
				missing.className = "validation-missing-copy";
				missing.innerText = `no translation defined for type: "${violation.type}"`;
				row.appendChild(missing);
			}

			panel.appendChild(row);
		}
	}

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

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
	/** @type {State} */
	const s = JD.state;

	if (s.isSending.value) {
		appendError("Already sending — please wait.");
		return false;
	}

	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdInput?.value;
	if (!convId) {
		appendError("Continue: no conversation is open.");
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

	// An authoritative edit op is beginning — gate navigation and drop any
	// pending/in-flight navigation flush so it can't race this op's sync.
	s.isSending.value = true;
	cancelViewFlush();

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
			await readRunResponse(response, placeRelayedRow)
		);
		// NOTE: the continue response carries NO bvcv — the authoritative
		// syncConversation (below) wholesale-replaces it (never merge).
		await syncConversation(data.conversation_id);
		return true;
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		appendError(`Error continuing run:\n${msg}`);
		console.error("continueRun failed:", err);
		return false;
	} finally {
		s.isSending.value = false;
		// The stream is no longer in progress: clear any in-progress "…"
		// placeholder. A no-op on the success path (syncConversation's
		// re-render already wiped it); it removes the stale placeholder a
		// mid-run failure left behind. (plan 0099 inc 6, finding 4)
		removeInProgressEllipsis();
	}
}

window.showConversation = showConversation;
window.syncConversation = syncConversation;
window.sendMessage = sendMessage;
window.deleteMessage = deleteMessage;
window.deleteNode = deleteNode;
window.editMessage = editMessage;
window.updateConversationModelDisplay = updateConversationModelDisplay;
window.showValidationAffordance = showValidationAffordance;
window.openValidation = openValidation;
window.messageFromWireRow = messageFromWireRow;
window.placeRelayedRow = placeRelayedRow;
window.pendingToolUses = pendingToolUses;
window.isContinuationTool = isContinuationTool;
window.pendingAskCalibration = pendingAskCalibration;
window.isTruncatedStopReason = isTruncatedStopReason;
window.isTruncatedALeaf = isTruncatedALeaf;
window.continueLeafForNode = continueLeafForNode;
window.continueRun = continueRun;
