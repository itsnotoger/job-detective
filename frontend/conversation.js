/// <reference path="./global.d.ts" />

/**
 * Conversation management: show, send, delete (the flow ops). The read-only
 * validation panel (openValidation) lives in conversation_validation.js and
 * the run-continuation group (pending-tool / truncation predicates plus
 * continueLeafForNode / continueRun) lives in conversation_continue.js —
 * both loaded after this file; the continuation group calls back into
 * syncConversation / placeRelayedRow defined here.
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

	// Plan 0111 Inc 4 (D7): a conversation switch drops the view-attached
	// stream (the single activeStream slot FOLLOWS THE VIEWPORT). Aborting
	// releases the old reader (no dangling readers); the old generation
	// continues server-side (D6) — re-attaching later catches up via the ring.
	window.detachActiveStream();

	// Plan 0115: a conversation switch resets the multi input bar (it belongs
	// to the prior conversation's paused run, if any; the input bar is
	// restored) — the render path re-issues it if the opened conversation's
	// visible leaf is paused on ask_calibration (appendRunCard's C/R
	// terminal branch).
	window.hideMultiInputBar();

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
	// Plan 0111 D2: navigation is a re-evaluation point for the send gate —
	// the button's state follows the conversation that is now OPEN (its
	// in-flight set membership), not the one we left.
	setSendEnabled(JD.state.models.length > 0);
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

	// Update active state in sidebar (the single renderConversationList is the
	// source of truth for the active class + the per-row status icon / stop
	// button — plan 0111 Inc 3/4).
	window.renderConversationList();

	// Load conversation history
	clearMessages();
	if (headerInfo) {
		headerInfo.innerText = `Conversation: ${conversationId.slice(0, 8)}`;
	}

	try {
		// Seed bvcv + rebuild the tree from the authoritative GET.
		const syncResult = await syncConversation(conversationId);
		// Plan 0111 Inc 4 (D7): if the open conversation has a generation in
		// flight (the authoritative sync's active_generation_seq), attach its
		// relay stream — the reload-resume path. The sync's response is the
		// attach protocol's sync step (watermark = active_generation_seq).
		// Skipped when this session already owns the generation (its op is
		// consuming the response via readRunResponse — a second consumer would
		// double-apply). NOT awaited: it reads the stream until terminal, and
		// awaiting it would hold isFetchingConversation (blocking navigation).
		if (
			syncResult &&
			syncResult.active_generation_seq != null &&
			JD.state.inflightGenerations[conversationId] !== true
		) {
			// Make the Send→Stop morph immediate (the poll is up to 2s stale;
			// the server-active bit itself is already seeded by
			// syncConversation from this SAME response — plan 0113 R7, the
			// single writer). The poll will correct/confirm on its next tick.
			setSendEnabled(JD.state.models.length > 0);
			window.renderConversationList();
			window.attachStream(conversationId, syncResult.active_generation_seq);
		}
		// 0112 Increment 7: the in-pane "…" is sourced solely from relayed
		// rows (placeRelayedRow) — it appears only when a real streaming
		// connection is actually delivering rows to this conversation. The
		// eager re-add on switch-into-generating (manual review finding 7)
		// was removed here; the ellipsis self-heals on the next relayed row.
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
 *
 * Plan 0111 D1: the final sync is guarded against a conversation switch —
 * if the parameter no longer matches the open conversation (the
 * #current-conversation-id input), the sync ABORTS before fetching: the
 * generation's result belongs to a conversation that is no longer on screen,
 * and applying it (bvcv, model, jobs, re-render) would desync the viewport
 * the user has since navigated away to. This is the single choke point
 * covering every post-generation `syncConversation(data.conversation_id)`
 * call site — navigation is never hijacked.
 * @param {string} conversationId
 * @returns {Promise<JDConversationDetail | false>} the authoritative sync data
 * (the `GET /conversations/:id` response — including `active_generation_seq`,
 * the attach watermark for plan 0111 Inc 4) on success; `false` if the GET
 * failed or the sync was aborted (the conversation is no longer the open one)
 */
async function syncConversation(conversationId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput && convIdInput.value !== conversationId) return false;
	const response = await fetch(window.api(`/conversations/${conversationId}`));
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response);
		appendError(`Failed to sync conversation:\n${errMsg}`);
		console.error("syncConversation failed:", errMsg);
		return false;
	}
	const data = /** @type {JDConversationDetail} */ (await response.json());

	// Plan 0113 R7: the sync's OWN response is the server truth about this
	// conversation's generation — seed the server-active set from its
	// `active_generation_seq` BEFORE the render below, so the cards come out
	// with the correct generating state on open (no enabled→disabled flash;
	// plan 0113 B6). When the seq is null the poll owns the clear (the
	// terminal's authoritative delete fires on the stream's terminal line;
	// the ≤ 2s stale-disable after a generation ends is the accepted B7
	// transient).
	if (data.active_generation_seq != null) {
		JD.state.activeGenerations[data.id] = true;
	}

	// Plan 0111 D4 (re-based per-node by plan 0124 Inc 2): patch the sidebar's
	// list entry from the authoritative response. The view-GET marked the
	// VIEWED PATH's nodes seen in the same transaction as this snapshot, so
	// the payload's per-node `unseen` flags ARE the re-derived
	// conversation-level flag (any node unseen?) — the entry stays dotted
	// while unseen nodes remain in NON-VIEWED sibling subtrees (the 0124
	// revisit fix: the dot persists until those are actually viewed; it no
	// longer clears just because this path was opened). No full list refetch;
	// the stable `updated_at DESC` re-sort keeps the entry in place (opening
	// never jiggles the list).
	window.patchConversationListEntry(
		data.id,
		data.last_seen_revision,
		data.updated_at,
		data.messages.some((row) => row.unseen),
	);

	// Wholesale-replace the dense bvcv map from the authoritative response.
	JD.state.bvcv = data.branch_viewed_child_variant;

	// Plan 0124 Inc 2 (S3): the nodes THIS GET just marked seen (the viewed
	// path's nodes unseen before this response's same-transaction seen-mark,
	// in path order). The just-revealed run border renders from this on the
	// render pass below; an unchanged-path re-sync returns it empty (the
	// border then falls off on the re-render).
	JD.state.justSeenNodeIds = data.just_seen;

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
	return data;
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
		// Plan 0123 Inc 4 (Option B): the backend's provisional flag — true
		// while this node is an in-flight branch generation's run-start
		// placeholder (no final content yet). The GET payload and every
		// relayed row carry it; `?? false` guards a row predating the column
		// (defensive — a real value is never silently defaulted).
		provisional: row.provisional ?? false,
		// Plan 0124: the node's unseen flag (revision > last_seen_revision) —
		// the per-node wire value, `false` on the viewed path after a sync
		// (those ids land in the detail's `just_seen` instead).
		unseen: row.unseen ?? false,
	};
}

/**
 * Live incremental placement of a single relayed persisted row (plan 0099
 * increment 4, O7-enrich). Each relayed row is the run's current committed
 * leaf (relayed per the D8 atomicity unit, in tree order).
 *
 * The stream is a PURE BACKGROUND-STATE UPDATER (plan 0123 Inc 2): it places
 * the row in messageById (the exact sync shape) and rebuilds the tree, but it
 * NEVER switches the viewed branch. The viewport is user-controlled — the ONE
 * deliberate exception is the eager branch navigation (branching.js), where
 * the user clicked Branch and landing on the new variant is expected. So the
 * row's activePath update is EXTEND-FORWARD-ONLY: it replaces activePath iff
 * the CURRENT activePath is an elementwise [id, variant] prefix of the row's
 * full parent-pointer path (the chat case — the row descends from the active
 * tail, so extending the path forward keeps the user's view and just adds the
 * new row below it). A sibling/other-branch row fails the prefix check: the
 * tree is built (background state) and the active path is left untouched — no
 * yank. bvcv is NOT touched during the stream either: the render path reads
 * childrenByParent + resolveRunAnchor (not bvcv), and the authoritative
 * `syncConversation` on the final line wholesale-replaces bvcv. Live
 * placement is a PREVIEW; the final re-fetch is authoritative.
 *
 * PROVISIONAL OVERWRITE (plan 0123 Inc 4, Option B): the branch op's node is
 * ADOPTED by id, not slotted. The backend persists the run-start placeholder
 * with FINAL identity (id = the head/notice id the promotion reuses, variant
 * = the next slot), and branching.js's adoptBranchNode places it in messageById
 * by that id. When the run's topmost FINAL row arrives (the promotion reuses
 * the same id), it OVERWRITES the placeholder in place — no (parent_id,
 * variant) handoff, no active-path tail re-point (the id is unchanged).
 * @param {JDWireMessage} row
 */
function placeRelayedRow(row) {
	const incoming = messageFromWireRow(row);
	// Plan 0123 Inc 4 (Option B): place by id — a relayed row that overwrites
	// an already-adopted node (the branch op's provisional placeholder, which
	// the promotion reuses the SAME id for) replaces it in place; no
	// (parent_id, variant) handoff and no active-path tail re-point (the id is
	// unchanged, so any path already pointing at it stays valid).
	JD.state.messageById[incoming.id] = incoming;
	buildTree();
	// The row's full path: walk parent pointers from this node to the root.
	// Tree order guarantees the parent is already placed (it was relayed
	// earlier), so the walk always terminates at the root.
	/** @type {Array<[string, number]>} */
	const path = [];
	let curId = incoming.id;
	while (curId) {
		const node = JD.state.messageById[curId];
		if (!node) break;
		path.unshift([node.id, node.variant]);
		if (!node.parent_id) break;
		curId = node.parent_id;
	}
	// EXTEND FORWARD ONLY (plan 0123 Inc 2): on the current branch iff the
	// active path is an elementwise [id, variant] prefix of the row's full
	// path (strictly longer: the row is a DESCENDANT of the active tail — the
	// chat case, and the branch op's tail rows after adoptBranchNode re-rooted
	// the path at the run's topmost node). A sibling or other-branch row fails
	// the check → background update only, the viewport stays put (no yank).
	// The branch op's FIRST row is adopted via adoptBranchNode (which re-roots
	// the path at the node) — it never reaches this forward-extend.
	const active = JD.state.activePath;
	const onCurrentBranch =
		path.length >= active.length &&
		active.every((pair, i) => pair[0] === path[i][0] && pair[1] === path[i][1]);
	if (onCurrentBranch) {
		active.length = 0;
		for (const pair of path) active.push(pair);
	}
	renderTree();
	// This relayed row is the run's current committed leaf (the run is still in
	// progress — the terminal leaf is the stream's final, type-less line, which
	// never reaches here). Re-show the standalone in-progress "…" assistant
	// block, surviving this wholesale re-render — but ONLY while the row is on
	// the current branch (plan 0123 Inc 2, OQ #4: no ellipsis on a non-visible
	// generating branch; a background row must not paint activity onto the
	// branch the user is viewing). It is removed by the final syncConversation
	// re-render (or removeInProgressEllipsis on a mid-run failure).
	// (plan 0099 inc 7, N2/N3/N5)
	if (onCurrentBranch) appendInProgressEllipsis();
}

/**
 * Send a message to the current conversation.
 * @param {string} text
 * @returns {Promise<boolean>} true on success, false on failure
 */
async function sendMessage(text) {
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

	// Guard against missing DOM element (should never happen in practice).
	if (!convIdInput) {
		appendError("Internal error: missing conversation ID input element.");
		return false;
	}

	// Captured at the op's start — the in-flight key and the D1 guards below
	// all compare against THIS value, never a re-read of the input.
	const conversationId = convIdInput.value;

	// Plan 0111 D2/D3 (plan 0126: reads the split op-concurrency bit
	// inflightOps): per-conversation in-flight gate (checked against the
	// CURRENT conversation) with at most one scoped guard bubble — a second
	// send attempt for a busy conversation no-ops with a single bubble, and
	// other conversations are unaffected (parallel chats unblocked).
	if (JD.state.inflightOps[conversationId]) {
		showInflightGuard(conversationId);
		return false;
	}

	// Plan 0126: set BOTH bits — the op-concurrency bit (all write ops) and
	// the generation bit (send starts a generation).
	JD.state.inflightOps[conversationId] = true;
	JD.state.inflightGenerations[conversationId] = true;
	setSendEnabled(JD.state.models.length > 0);
	// An authoritative edit op is beginning — drop any pending navigation flush
	// and invalidate any in-flight one so it can't race this op's sync.
	cancelViewFlush();
	// 0112 Increment 7: the in-pane "…" is sourced solely from relayed rows
	// (placeRelayedRow) — it appears only when a real streaming connection
	// is actually delivering rows to this conversation. The eager re-add on
	// send was removed here; the ellipsis arrives with the first relayed row.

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
			await readRunResponse(
				response,
				(row) => {
					// Plan 0131 (DD1): the run identity — chat has no provisional
					// node, so the ADOPTION moment is the first relayed row
					// carrying a run id (the head at promotion). Per-conversation,
					// NOT per-viewport: seed even while a different conversation
					// is open (first-learned wins).
					if (row.run_id) {
						setActiveGenerationRun(conversationId, row.run_id);
					}
					// Plan 0111 D1: apply a relayed row only while THIS
					// conversation is still the open one — a late row from a
					// conversation the user has since navigated away from would
					// corrupt the new viewport's tree/render.
					if (convIdInput.value === conversationId) placeRelayedRow(row);
				},
				// Plan 0114 Inc 1 (D2/D3), plan 0123 Inc 2 (item 5): a
				// provider-activity signal — the provider is working on THIS
				// (captured) conversation. Show the in-pane "…" (the
				// provider-confirmed-active, no-content-yet case) —
				// per-viewport, so only while THIS is still the open
				// conversation (a no-op if one is already present, e.g. from
				// the U row's placeRelayedRow).
				() => {
					if (convIdInput.value === conversationId) appendInProgressEllipsis();
				},
			)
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

		// Plan 0111 D1: the post-stream pane writes (bvcv, the conversation-id
		// adoption, the model display, the header) apply ONLY while this
		// conversation is still the open one. The id adoption in particular
		// must not fire for a conversation the user has since navigated away
		// from — it would silently re-point the viewport (the forced-redirect
		// the decoupling removes) and defeat the sync abort below.
		if (convIdInput.value === conversationId) {
			// Wholesale-replace the dense bvcv map from the post-op response.
			JD.state.bvcv = data.branch_viewed_child_variant;

			// Switch to (or stay on) the authoritative conversation id.
			convIdInput.value = data.conversation_id;
			const modelIdInput = /** @type {HTMLInputElement} */ (
				document.getElementById("current-model-id")
			);
			modelIdInput.value = data.model_id;

			if (!conversationId) {
				if (headerInfo)
					headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0, 8)}`;
				// A new conversation was just created — consume (clear) the
				// pending kind; it applied to this creation only (plan 0046 D3).
				JD.state.pendingConversationKind = undefined;
				// Refresh sidebar: a new conversation was just created.
				window.fetchConversations();
			} else {
				if (headerInfo)
					headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0, 8)}`;
			}
		}

		// Primary sync rule: full re-fetch + rebuild from the authoritative
		// GET. Its own D1 guard (parameter vs the open conversation) aborts
		// the sync if the user navigated away mid-stream.
		await syncConversation(data.conversation_id);

		return true;
	} catch (err) {
		if (err instanceof RunStoppedError) {
			// An explicit stop (plan 0111 Inc 4, D5): the in-flight LLM call
			// was aborted and the run ended at a resumable leaf. NOT an error
			// — no input restore (the text is committed), no error bubble.
			// Final sync first (authoritative bvcv repair + re-render), THEN
			// the neutral notice (a stray bubble must outlive the re-render),
			// and the input clear — all only while this conversation is still
			// the open one (D1: a mid-run navigation makes the input someone
			// else's).
			if (convIdInput.value === conversationId) {
				await syncConversation(conversationId);
				appendInfo(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
				if (messageInput) messageInput.value = "";
			}
			return false;
		}
		const msg = err instanceof Error ? err.message : String(err);
		if (messageInput) messageInput.value = text;
		appendError(`Error connecting to backend:\n${msg}`);
		console.error("sendMessage failed:", err);
		return false;
	} finally {
		// Plan 0111 D2 (plan 0126: clear BOTH the op-concurrency bit and the
		// generation bit — send starts a generation) and re-evaluate the send
		// gate against the conversation that is OPEN now — a late-finishing
		// generation must not re-enable the button while the newly-open
		// conversation is itself in flight. (plan 0113 R1: the server-active
		// set is the poll's + the terminal's to own — op finallys never
		// delete activeGenerations.)
		delete JD.state.inflightOps[conversationId];
		delete JD.state.inflightGenerations[conversationId];
		// Plan 0131 (DD1): the owning op's finally clears the run identity
		// (the in-session path; the terminal clears the reload-resume path —
		// idempotent, disjoint).
		delete JD.state.activeGenerationRun[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now (the open one's entry was
		// already patched by its final sync's response) — how the unseen dot
		// appears for a background conversation.
		window.refetchConversationsIfClosed(conversationId);
		// The stream is no longer in progress: clear any in-progress "…"
		// placeholder — but only for the conversation that is OPEN (the
		// placeholder is per-viewport). A no-op on the success path
		// (syncConversation's re-render already wiped it); it removes the stale
		// placeholder a mid-run failure left behind (that path never triggers
		// the final sync). (plan 0099 inc 6, finding 4; plan 0111 D2)
		if (convIdInput.value === conversationId) removeInProgressEllipsis();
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

	// Captured at the op's start — the in-flight key and the D1 guards below
	// compare against THIS value, never a re-read of the input.
	const conversationId = convIdInput.value;

	// Plan 0111 D2 (plan 0126: reads the split op-concurrency bit
	// inflightOps): per-conversation in-flight gate (checked against the
	// CURRENT conversation, silent — a card action, no bubble): a second
	// delete for a busy conversation no-ops (before its confirm dialog)
	// instead of firing two concurrent ops on the same conversation.
	if (JD.state.inflightOps[conversationId]) return;

	const target = JD.state.messageById[messageId];
	if (!target) return;

	if (!confirm("Delete this message?")) return;

	// Plan 0111 D2 (plan 0126: the OPS bit only — this op starts no
	// generation): mark THIS (captured) conversation in flight; re-evaluate
	// the gate against the open conversation. An authoritative edit op is
	// beginning — drop any pending/in-flight navigation flush so it can't race
	// this op's sync.
	JD.state.inflightOps[conversationId] = true;
	setSendEnabled(JD.state.models.length > 0);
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
			targetUrl = window.api(`/conversations/${conversationId}/runs/${runId}`);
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
				`/conversations/${conversationId}/messages/${messageId}`,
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
			// Plan 0111 D1: apply the post-op bvcv only while this conversation
			// is still the open one (a late write would corrupt the new
			// viewport's navigation state).
			const data = await response.json();
			if (convIdInput.value === conversationId) {
				JD.state.bvcv = data.branch_viewed_child_variant;
			}
			// Primary sync rule: full re-fetch + rebuild (its own D1 guard
			// aborts it if the user navigated away).
			await syncConversation(conversationId);
		} else {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to delete message: ${errText}`);
	} finally {
		// Plan 0111 D2 (plan 0126: the OPS bit only — this op starts no
		// generation): clear THIS (captured) conversation's in-flight bit and
		// re-evaluate the gate against the conversation that is OPEN now.
		delete JD.state.inflightOps[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now (the open one's entry was
		// already patched by its final sync's response) — how the unseen dot
		// appears for a background conversation (an op that committed but
		// whose sync aborted after a navigation away leaves its dot here).
		window.refetchConversationsIfClosed(conversationId);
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

	// Captured at the op's start — the in-flight key and the D1 guards below
	// compare against THIS value, never a re-read of the input.
	const conversationId = convIdInput.value;

	// Plan 0111 D2 (plan 0126: reads the split op-concurrency bit
	// inflightOps): per-conversation in-flight gate (checked against the
	// CURRENT conversation, silent — a card action, no bubble): a second
	// node delete for a busy conversation no-ops (before its confirm
	// dialog) instead of firing two concurrent ops on the same
	// conversation.
	if (JD.state.inflightOps[conversationId]) return;

	const target = JD.state.messageById[nodeId];
	if (!target) return;

	if (!confirm("Delete this message?")) return;

	// Plan 0111 D2 (plan 0126: the OPS bit only — this op starts no
	// generation): mark THIS (captured) conversation in flight; re-evaluate
	// the gate against the open conversation. An authoritative edit op is
	// beginning — drop any pending/in-flight navigation flush so it can't race
	// this op's sync.
	JD.state.inflightOps[conversationId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();

	try {
		const response = await fetch(
			window.api(`/conversations/${conversationId}/messages/${nodeId}`),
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
			// Plan 0111 D1: apply the post-op bvcv only while this conversation
			// is still the open one (a late write would corrupt the new
			// viewport's navigation state).
			const data = await response.json();
			if (convIdInput.value === conversationId) {
				JD.state.bvcv = data.branch_viewed_child_variant;
			}
			// Primary sync rule: full re-fetch + rebuild (its own D1 guard
			// aborts it if the user navigated away).
			await syncConversation(conversationId);
		} else {
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to delete message: ${errText}`);
	} finally {
		// Plan 0111 D2 (plan 0126: the OPS bit only — this op starts no
		// generation): clear THIS (captured) conversation's in-flight bit and
		// re-evaluate the gate against the conversation that is OPEN now.
		delete JD.state.inflightOps[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now (the open one's entry was
		// already patched by its final sync's response) — how the unseen dot
		// appears for a background conversation (an op that committed but
		// whose sync aborted after a navigation away leaves its dot here).
		window.refetchConversationsIfClosed(conversationId);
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

	// Captured at the op's start — the in-flight key and the D1 guards below
	// compare against THIS value, never a re-read of the input.
	const conversationId = convIdInput.value;

	// Plan 0111 D2 (plan 0126: reads the split op-concurrency bit
	// inflightOps): per-conversation in-flight gate (checked against the
	// CURRENT conversation, silent — a card action, no bubble): a second
	// edit for a busy conversation no-ops (before its prompt dialog)
	// instead of firing two concurrent ops on the same conversation.
	if (JD.state.inflightOps[conversationId]) return;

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

	// Plan 0111 D2 (plan 0126: the OPS bit only — this op starts no
	// generation): mark THIS (captured) conversation in flight; re-evaluate
	// the gate against the open conversation. An authoritative edit op is
	// beginning — drop any pending/in-flight navigation flush so it can't race
	// this op's sync.
	JD.state.inflightOps[conversationId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();

	try {
		const response = await fetch(
			window.api(`/conversations/${conversationId}/messages/${messageId}`),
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
		// Plan 0111 D1: apply the post-op bvcv (and the stale-children flag)
		// only while this conversation is still the open one (a late write
		// would corrupt the new viewport's state).
		const data = await response.json();
		if (convIdInput.value === conversationId) {
			JD.state.bvcv = data.branch_viewed_child_variant;
			// Flag the edited non-leaf user message's children as stale
			// (written to the old text). syncConversation's re-fetch does NOT
			// clear this — it is per-view session state, cleared only on a
			// conversation (re)fetch.
			if (msg.role === "user" && maxChildVariant > 0) {
				JD.state.staleChildren[messageId] = maxChildVariant;
			}
		}
		// Primary sync rule: full re-fetch + rebuild (its own D1 guard
		// aborts it if the user navigated away).
		await syncConversation(conversationId);
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to edit message: ${errText}`);
	} finally {
		// Plan 0111 D2 (plan 0126: the OPS bit only — this op starts no
		// generation): clear THIS (captured) conversation's in-flight bit and
		// re-evaluate the gate against the conversation that is OPEN now.
		delete JD.state.inflightOps[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now (the open one's entry was
		// already patched by its final sync's response) — how the unseen dot
		// appears for a background conversation (an op that committed but
		// whose sync aborted after a navigation away leaves its dot here).
		window.refetchConversationsIfClosed(conversationId);
	}
}

/**
 * Append a "Show validation" button to `container` (the error display next
 * to a generation rejection — the appendError bubble in #messages for
 * send/branch). Clicking it opens the read-only validation panel
 * (openValidation) — the validate endpoint reports the truth: violations
 * (solutions as plain text), or a clean conversation.
 *
 * Idempotent (mirrors the validation panel's query-first pattern, plan
 * 0055): a repeated rejection (a repeated failed Send) finds the existing
 * `.validation-affordance` and reuses it — never stacks a second button
 * (the button's content is static, so reuse is a no-op).
 * @param {HTMLElement} container
 */
function showValidationAffordance(container) {
	if (container.querySelector(".validation-affordance")) return;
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

window.showConversation = showConversation;
window.syncConversation = syncConversation;
window.sendMessage = sendMessage;
window.deleteMessage = deleteMessage;
window.deleteNode = deleteNode;
window.editMessage = editMessage;
window.updateConversationModelDisplay = updateConversationModelDisplay;
window.showValidationAffordance = showValidationAffordance;
window.messageFromWireRow = messageFromWireRow;
window.placeRelayedRow = placeRelayedRow;
