/// <reference path="./global.d.ts" />

/**
 * Branching operations: branchMessage, forkConversation, navigateBranch.
 *
 * Same-conversation debouncing is the per-conversation op-in-flight bit
 * (JD.state.inflightOps, plan 0111 D2; plan 0126 split it from the
 * generation bit, inflightGenerations) — set synchronously before the
 * op's first await, cleared in its finally. (An earlier module-local GLOBAL
 * debounce flag was removed: it blocked every branch click and nav arrow in
 * EVERY conversation while any branch op was mid-flight — manual review
 * findings 3/4/8.)
 *
 * navigateBranch additionally persists the navigated dense bvcv durably via
 * PUT /conversations/:id/view, debounced by VIEW_FLUSH_DELAY_MS. Edit ops
 * remain the AUTHORITATIVE sync (their responses + the GET re-fetch
 * wholesale-replace bvcv): each edit op cancels any pending flush and
 * invalidates in-flight ones the moment it marks its (captured)
 * conversation in flight (JD.state.inflightOps — plan 0111 D2, split by
 * plan 0126), so a stale navigation write never races an edit op.
 */

/**
 * Debounce window (ms) for persisting navigation via
 * PUT /conversations/:id/view.
 */
const VIEW_FLUSH_DELAY_MS = 500;

/** Pending view-flush timer id; null when no flush is scheduled. */
/** @type {number | null} */
let viewFlushTimer = null;

/**
 * Monotonic epoch, bumped by cancelViewFlush / invalidateViewFlush. A flush
 * in flight compares the epoch it captured at schedule time against the
 * current one when its response lands: if it changed, an edit op (or a
 * conversation switch) intervened and its authoritative sync owns bvcv — the
 * stale echo is discarded.
 */
let viewFlushEpoch = 0;

/**
 * Set the current conversation ID.
 * @param {string} id
 */
function setConversationId(id) {
	const el = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (el) el.value = id;
}

/**
 * Adopt the branch's BACKEND-ALLOCATED node (plan 0123 Inc 4, Option B): the
 * ONE deliberate viewport move during a generation — the user clicked Branch,
 * so landing on the new sibling variant is expected. The backend persists the
 * run-start PROVISIONAL node with FINAL identity (id, run_id, parent = branch
 * point, variant = the next slot, role, content, provisional flag) and re-
 * points the stored bvcv; the node arrives either on the `status` line (slow
 * provider — nothing visible yet) or as the first relayed row (fast provider).
 * Adopt it into messageById BY ID, record the viewed sibling (bvcv[bp] =
 * variant), re-root the active path at it, re-render, and show the in-pane
 * ellipsis under it.
 *
 * The node's id is STABLE across the run: the promotion (persist_head) reuses
 * the same id, so when the final relayed row arrives placeRelayedRow overwrites
 * it in place — no (parent_id, variant) slot handoff (retired, plan 0123 Inc 4).
 *
 * NO scheduleViewFlush: the backend's view PUT validates child-exists on a
 * dense bvcv, and the provisional node IS the newly-viewed child (it has no
 * persisted children of its own yet) — a flush now would 400. Durability
 * comes from the backend's run-start repoint + the final sync.
 *
 * On a post-status error (stream error before the first content row) the node
 * is KEPT as-is — no snap-back (the sibling set's navigation must keep
 * working); the backend rolls the provisional row back (or it is already
 * promoted), and the op's finally removes only the ellipsis.
 * @param {Message} node — the provisional node (from the status line or the
 *   first relayed row, already mapped via messageFromWireRow)
 * @param {string} branchPointId
 */
function adoptBranchNode(node, branchPointId) {
	JD.state.messageById[node.id] = node;
	buildTree();
	// The single navigation: record the viewed sibling + re-root the active
	// path at the node (a leaf — nothing is persisted under it until it is
	// promoted). No partial merge: the path is wholesale-rebuilt from the
	// current path sliced at the branch point.
	JD.state.bvcv[branchPointId] = node.variant;
	const bpIdx = JD.state.activePath.findIndex((p) => p[0] === branchPointId);
	if (bpIdx === -1) {
		throw new Error(
			`adoptBranchNode: branch point ${branchPointId} not on the active path — contract violation`,
		);
	}
	/** @type {Array<[string, number]>} */
	const newPath = [
		...JD.state.activePath.slice(0, bpIdx + 1),
		[node.id, node.variant],
	];
	JD.state.activePath.length = 0;
	for (const pair of newPath) JD.state.activePath.push(pair);
	renderTree();
	appendInProgressEllipsis();
}

/**
 * Branch the card's RUN: re-generate the whole run as a new sibling run
 * under the same U node (plan 0050: the run as unit of operation).
 * @param {string} messageId — the card's final-leaf id (the run is resolved from it via run_id)
 */
async function branchMessage(messageId) {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	const messageEl = /** @type {HTMLElement | null} */ (
		document.querySelector(`[data-msg-id="${messageId}"]`)
	);
	const branchBtn = messageEl?.querySelector(".branch-action");

	if (!convIdInput.value || !messageId) return;

	// Plan 0111 D2/D3 (plan 0126: reads the split op-concurrency bit
	// inflightOps): per-conversation in-flight gate (checked against the
	// CURRENT conversation) with at most one scoped guard bubble — a second
	// branch attempt for a busy conversation no-ops with a single bubble, and
	// other conversations are unaffected (parallel chats unblocked).
	if (JD.state.inflightOps[convIdInput.value]) {
		showInflightGuard(convIdInput.value);
		return;
	}

	// Captured at the op's start — the in-flight key and the D1 guards below
	// compare against THIS value, never a re-read of the input.
	const convId = convIdInput.value;

	// Plan 0111 D2 (plan 0126: set BOTH the op-concurrency bit and the
	// generation bit — branch starts a generation): mark THIS (captured)
	// conversation in flight; re-evaluate the send gate against the open
	// conversation. An authoritative edit op is beginning — drop any pending
	// navigation flush and invalidate any in-flight one so it can't race this
	// op's sync.
	JD.state.inflightOps[convId] = true;
	JD.state.inflightGenerations[convId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();
	// Plan 0123 Inc 4 (Option B — backend-owned provisional node): the ONE
	// deliberate viewport move during a generation is this one — the user
	// clicked Branch, so landing on the new sibling variant is EXPECTED. The
	// backend allocates the node (id, variant, …) at run start and hands it to
	// the frontend on the `status` line (slow provider — nothing visible yet)
	// or as the first relayed row (fast provider); adoptBranchNode (the
	// onStatus/onMessage callbacks below) places it by id and performs the
	// single navigation. Until then the pane stays on the old branch with NO
	// ellipsis (OQ #4: no activity painted onto a branch that isn't
	// generating).

	if (branchBtn) {
		/** @type {HTMLButtonElement} */ (branchBtn).disabled = true;
		/** @type {HTMLButtonElement} */ (branchBtn).innerText = "Branching...";
	}

	// Plan 0123 Inc 4 (Option B): captured OUTSIDE the try so the generic
	// catch below can reconcile the view after a mid-run failure (the catch is
	// a sibling of the try, not nested in it — a branchPointId declared inside
	// the try is out of scope there). Both stay null until the op adopts the
	// branch's node (adoptBranchNode); the catch uses them to decide whether a
	// view PUT is safe (a surviving sibling) or would 400 (the deleted
	// provisional node).
	/** @type {string | null} */
	let adoptedBranchPointId = null;
	/** @type {number | null} */
	let adoptedVariant = null;
	// True once the server has ACCEPTED the run (a 2xx response) — from that
	// point the backend's state (the run-start provisional node + the re-
	// pointed stored view) may diverge from the frontend's, so a terminal
	// failure's view reconciliation is warranted. A pre-flight failure (a
	// throw before the fetch — missing run_id / head) never reaches the
	// backend, so nothing there needs reconciling.
	let runAccepted = false;

	try {
		// The branch unit is the RUN (plan 0050): address it by run_id, read
		// off the card's final leaf (every run member carries the same run_id).
		// The backend no longer accepts message_id. A null run_id on an
		// assistant card is a contract violation — throw, never a fallback
		// (surfaced via the catch below's appendError).
		const leaf = JD.state.messageById[messageId];
		const runId = leaf?.run_id;
		if (!runId) {
			throw new Error(
				`branchMessage: card ${messageId} has no run_id — cannot address the run to branch`,
			);
		}
		// Resolve the branch point NOW, at op start — the adoption (
		// adoptBranchNode, the onStatus/onMessage callbacks below) needs to
		// know WHERE the new sibling variant hangs (the anchor U for most
		// runs, the user-run N for a first-class user run — the same
		// resolution navigateBranch uses). A missing head is a contract
		// violation — throw, never a fallback (surfaced via the catch below's
		// appendError).
		const head = JD.state.messageById[runId.slice(2)];
		if (!head) {
			throw new Error(
				`branchMessage: run head ${runId.slice(2)} not found in state — cannot resolve the branch point`,
			);
		}
		const { anchor, topmost } = resolveRunAnchor(head);
		const branchPointId = branchPointOf(anchor, topmost).id;
		// For the generic catch's post-failure view reconciliation (it needs
		// the branch point once the node is adopted; see below).
		adoptedBranchPointId = branchPointId;
		// The branch's node is ADOPTED at most once per branch op — on the
		// first of the status line (slow provider) or the first relayed row
		// (fast provider); after that, relayed rows just extend forward
		// (placeRelayedRow overwrites the adopted node by id when it is the
		// run's topmost node, then descends below it).
		let adopted = false;
		const response = await fetch(api(`/conversations/${convId}/branch`), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				// The run to branch: 'r_' + head id (namespaced).
				run_id: runId,
				// Dense pre-op bvcv map (dense in, dense out).
				branch_viewed_child_variant: JD.state.bvcv,
				// The globally enabled tool NAMES offered to the new run.
				tools: JD.state.enabledTools,
				// Whether the model may GENERATE reasoning in the new
				// run (plan 0052). Controls generation only — persistence
				// and re-feed are unconditional.
				generate_reasoning: JD.state.generateReasoning,
			}),
		});

		if (!response.ok) {
			// Surface the backend's rejection VERBATIM (it names the actual
			// rejection) — never a generic message (mirrors send/continue).
			// Routed through the dedup'd stray-bubble API: a repeated
			// rejection shakes the existing bubble instead of stacking.
			const errMsg = await extractErrorMessage(response);
			appendError(`Failed to branch message:\n${errMsg}`);
			// A generation rejection (a 400 validation error): offer the
			// validation flow alongside the error bubble. A 5xx
			// transport/server failure or a 404 is NOT a validation problem,
			// so no affordance there (no string-matching — the validate
			// endpoint reports the truth: violations with their solutions,
			// or a clean conversation).
			if (response.status === 400) {
				const messagesEl = /** @type {HTMLDivElement | null} */ (
					document.getElementById("messages")
				);
				if (messagesEl) showValidationAffordance(messagesEl);
			}
			return;
		}
		// The server accepted the run (2xx): from here the backend owns a
		// provisional node the frontend may not yet know about — a terminal
		// failure below may need to reconcile the view (see the catch).
		runAccepted = true;

		hideError(messageId);
		// NDJSON run stream (plan 0099): drain to completion, get the full
		// response. Each relayed row (O7-enrich) is live-placed via
		// placeRelayedRow (conversation.js, loaded before this file); the
		// final (type-less) line is the full branch response. Mid-run failure
		// throws with the raw error detail, which the catch below surfaces via
		// appendError.
		// Plan 0123 Inc 3 (item C): the final (type-less) line's bvcv is no
		// longer consumed — completion persists the user's CURRENT navigation
		// (persistViewNow, below) instead of wholesale-replacing from the
		// response (which points at the generating branch).
		await readRunResponse(
			response,
			(row) => {
				// Plan 0111 D1: apply a relayed row only while THIS
				// conversation is still the open one.
				if (convIdInput.value === convId) {
					if (!adopted) {
						// Fast-provider path (plan 0123 Inc 4, Option B): no
						// status line arrived, so the FIRST relayed row IS
						// the run's topmost node — the backend's provisional
						// node promoted in place (SAME id). Adopt it by id:
						// place it in messageById + record the viewed sibling
						// (bvcv) + re-root the active path + ellipsis.
						adopted = true;
						const node = messageFromWireRow(row);
						adoptedVariant = node.variant;
						adoptBranchNode(node, branchPointId);
					} else {
						// Already adopted (via the status line): extend
						// forward — the adopted node is overwritten in place
						// by id when it IS this row (the promotion), else the
						// row descends below it.
						placeRelayedRow(row);
					}
				}
			},
			// Plan 0123 Inc 4 (Option B): the status line carries the
			// backend's provisional node (slow provider — it arrives BEFORE
			// any content). Slow-provider path: adopt the node NOW by id —
			// the single expected navigation (land on the new sibling variant,
			// ellipsis under it); the first relayed row then overwrites it in
			// place (placeRelayedRow, same id — the promotion). A status line
			// with no node (a non-branch run, or the node already consumed) is
			// a no-op for branch adoption.
			// Guarded on the open conversation: the adoption is a VIEWPORT
			// operation — the generation continues server-side if the user
			// navigated away (D6), and a background line must not move a
			// viewport that is no longer on this conversation (OQ #4).
			(status) => {
				if (convIdInput.value === convId && !adopted && status.node) {
					adopted = true;
					const node = messageFromWireRow(status.node);
					adoptedVariant = node.variant;
					adoptBranchNode(node, branchPointId);
				}
			},
		);

		// Plan 0123 Inc 3 (item C): completion is STATE-ONLY — the viewport
		// must not be yanked to the generating branch if the user navigated
		// away mid-run. The response's bvcv is the request's + {bp:
		// next_variant} — it points at the GENERATING branch, and is stale if
		// the user ◀-backed after the op's adoption navigation; the stored
		// column was already repointed at RUN START (the backend's
		// persist_branch_provisional_node), and the user's debounced view
		// flush may not have landed by completion. Persist the user's CURRENT
		// navigation immediately (PUT /view has no active-generation guard;
		// every child it references exists at completion), THEN sync — the
		// GET reflects the user's view, not the yank. (In the branch flow the
		// response's keys are a subset of the in-memory map's — the adoption
		// already applied the repoint locally — so the old wholesale replace
		// was either redundant or wrong.)
		if (convIdInput.value === convId) {
			await window.persistViewNow(convId);
		}

		// Primary sync rule: full re-fetch + rebuild from the authoritative
		// GET — with the CAPTURED id (a re-read of the input after a mid-run
		// navigation would sync the WRONG conversation); its own D1 guard
		// aborts it if the user navigated away.
		await syncConversation(convId);
	} catch (err) {
		// Plan 0123 Inc 4 (Option B): reconcile the view after the run ends
		// abnormally (an explicit stop, or a mid-run failure). The backend has
		// ROLLED BACK the provisional node — DELETED it, re-packing the branch
		// point's stored bvcv to the max surviving child — so the frontend's
		// adopted bvcv at the branch point may now point at a DELETED child. A
		// view PUT of that map would 400 (child-exists validation). So:
		// persist the user's view FIRST only if their CURRENT navigation is a
		// surviving child (i.e. NOT the deleted adopted variant) — that PUT
		// passes validation and keeps their ◀/▶ choice from being yanked; if
		// they are still ON the adopted branch, skip the PUT (it would 400)
		// and let the sync's GET wholesale-correct bvcv to the re-packed,
		// surviving child. (A stop / failure AFTER promotion is a no-op
		// rollback — the node survives — and the stored bvcv already points at
		// it, so the sync-only path preserves the view there too.)
		const reconcileView = async () => {
			const stillOnAdopted =
				adoptedVariant !== null &&
				adoptedBranchPointId !== null &&
				JD.state.bvcv[adoptedBranchPointId] === adoptedVariant;
			if (!stillOnAdopted) await window.persistViewNow(convId);
			await syncConversation(convId);
		};
		if (err instanceof RunStoppedError) {
			// An explicit stop mid-branch (plan 0111 Inc 4, D5): the in-flight
			// LLM call was aborted and the run ended at a resumable leaf. NOT
			// an error — no error section (the Branch button is restored by
			// the finally). Reconcile first (authoritative bvcv repair +
			// re-render), THEN the neutral notice (a stray bubble must outlive
			// the re-render), only while this conversation is still the open
			// one (D1). Reaching the stopped line means the server accepted
			// the run, so no runAccepted gate is needed here.
			if (convIdInput.value === convId) {
				await reconcileView();
				appendInfo(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
			}
			return;
		}
		const msg = err instanceof Error ? err.message : String(err);
		console.error("branchMessage failed:", err);
		// A terminal mid-run failure: reconcile the view (D1: only while this
		// conversation is still the open one; runAccepted: only if the server
		// accepted the run — a pre-flight failure never reached the backend).
		// Appended AFTER the sync so the bubble survives the re-render.
		if (convIdInput.value === convId && runAccepted) {
			await reconcileView();
		}
		appendError(`Failed to branch message:\n${msg}`);
	} finally {
		// Plan 0111 D2 (plan 0126: clear BOTH the op-concurrency bit and the
		// generation bit — branch starts a generation) and re-evaluate the
		// gate against the conversation that is OPEN now.
		// Also drop the conversation from the server-active set (Inc 4 D7):
		// the server cleared its registry entry on the generation's exit, so
		// the morphed button reverts NOW.
		delete JD.state.inflightOps[convId];
		delete JD.state.inflightGenerations[convId];
		delete JD.state.activeGenerations[convId];
		clearInflightGuard(convId);
		if (branchBtn) {
			/** @type {HTMLButtonElement} */ (branchBtn).disabled = false;
			/** @type {HTMLButtonElement} */ (branchBtn).innerText = "Branch";
		}
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now (the open one's entry was
		// already patched by its final sync's response) — how the unseen dot
		// appears for a background conversation.
		window.refetchConversationsIfClosed(convId);
		// The stream is no longer in progress: clear any in-progress "…"
		// block — but only for the conversation that is OPEN (the block is
		// per-viewport). A no-op on the success path (syncConversation's
		// re-render already wiped it); on a post-status failure (stream error
		// / stop before the first content row) the catch above has already
		// re-synced to the backend's rolled-back state — the adopted node is
		// GONE (the backend deleted it and re-packed the branch point's
		// stored view), so this just removes the ellipsis the adoption
		// appended. No snap-back: the re-sync landed the view on a surviving
		// sibling (the re-packed max child), whose navigation keeps working.
		// (plan 0099 inc 6, finding 4; plan 0111 D2; plan 0123 Inc 4,
		// Option B)
		if (convIdInput.value === convId) removeInProgressEllipsis();
	}
}

/**
 * Fork a conversation from a message, creating a new conversation.
 * @param {string} messageId
 */
async function forkConversation(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value || !messageId) return;

	// Captured at the op's start — the in-flight key below keys on THIS value.
	const convId = convIdInput.value;

	// Plan 0123 Inc 3 (item B): fork is FUNCTIONAL during an in-flight
	// generation — the backend excludes fork from the 409 guard, and the
	// clone follows the REQUEST's dense bvcv (the currently VISIBLE path).
	// The per-conversation in-flight bits are shared with the generation op,
	// so capture OWNERSHIP of each (plan 0126: the two bits are owned
	// independently — an in-flight EDIT can hold the ops bit without the
	// generation bit): set each only when free (a solo fork still gates
	// send/continue/edit during its POST — no new concurrent-op race), and
	// clear each in the finally only if THIS fork set it (a fork during a
	// generation must not delete the generation op's flag — that would
	// un-gate send and revert the Stop morph mid-generation).
	const weOwnOpsFlag = !JD.state.inflightOps[convId];
	const weOwnInflightFlag = !JD.state.inflightGenerations[convId];
	JD.state.inflightOps[convId] = true;
	JD.state.inflightGenerations[convId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();

	const _messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
	const retryFn = () => forkConversation(messageId);

	try {
		const response = await fetch(api(`/conversations/${convId}/fork`), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				forking_point_id: messageId,
				// Dense pre-op bvcv map (dense in, dense out).
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			console.error("forkConversation failed:", errMsg);
			showError(messageId, `Failed to fork conversation:\n${errMsg}`, retryFn);
			return;
		}

		hideError(messageId);

		const data = await response.json();

		// Wholesale-replace bvcv with the new conversation's dense map.
		JD.state.bvcv = data.branch_viewed_child_variant;

		// Switch to the new conversation id and full re-fetch + rebuild.
		// showConversation updates the header/sidebar UI and delegates the
		// authoritative re-fetch to syncConversation.
		await showConversation(data.id, "");

		// A new conversation was just created — refresh the sidebar list so
		// the fork shows up without a manual page reload.
		window.fetchConversations();
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		console.error(err);
		showError(messageId, `Failed to fork conversation:\n${errText}`, retryFn);
	} finally {
		// Plan 0123 Inc 3 (item B; plan 0126: each bit is owned
		// independently): clear each in-flight bit only if THIS fork owns it
		// (see the ownership capture above) — a fork during a generation must
		// not delete the generation op's flag; the guard bubble is owned by
		// whoever set the flag, so it clears with it.
		if (weOwnOpsFlag) delete JD.state.inflightOps[convId];
		if (weOwnInflightFlag) {
			delete JD.state.inflightGenerations[convId];
			clearInflightGuard(convId);
		}
		// Re-evaluate the gate against the conversation that is OPEN now (the
		// fork's showConversation above has already navigated, so the open
		// conversation is normally the NEW one).
		setSendEnabled(JD.state.models.length > 0);
		// Plan 0111 Inc 3: refresh the sidebar list iff the ended
		// conversation is NOT the one open now. For a fork the open
		// conversation is normally the NEW one (the fork's showConversation
		// has navigated), so this picks up the fork's fresh entry (revision
		// 0 — no dot) alongside the try block's creation refresh.
		window.refetchConversationsIfClosed(convId);
	}
}

/**
 * Cancel any pending view flush and invalidate any in-flight one.
 *
 * Call this the moment an AUTHORITATIVE sync begins (an edit op marks its
 * captured conversation in flight — JD.state.inflightOps, plan 0111 D2,
 * split by plan 0126) or on a conversation switch (show / create): the
 * pending flush is dropped, and any flush already in flight finds its
 * captured epoch stale when its response lands, so it discards its echo
 * rather than wholesale-replacing bvcv.
 */
function cancelViewFlush() {
	if (viewFlushTimer !== null) {
		clearTimeout(viewFlushTimer);
		viewFlushTimer = null;
	}
	// Bump the epoch so any in-flight flush's echo is discarded on arrival.
	viewFlushEpoch++;
}

/**
 * Schedule a debounced persist of the CURRENT dense bvcv via
 * PUT /conversations/:id/view.
 *
 * The conversation id is captured AT SCHEDULE TIME (not at flush time) so a
 * conversation switch cannot redirect a pending write to a different
 * conversation. Last navigation wins: rescheduling within the debounce window
 * resets the timer, and the flush always PUTs the bvcv as it is when it fires.
 */
function scheduleViewFlush() {
	const convIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdEl?.value ?? "";
	// No conversation open → nothing to persist (and none to redirect to).
	if (!convId) return;

	// Debounce: collapse rapid navigations into a single trailing flush.
	if (viewFlushTimer !== null) clearTimeout(viewFlushTimer);
	const epoch = viewFlushEpoch;
	viewFlushTimer = setTimeout(() => {
		viewFlushTimer = null;
		flushView(convId, epoch);
	}, VIEW_FLUSH_DELAY_MS);
}

/**
 * Persist the current dense bvcv via PUT /conversations/:id/view and apply
 * the response's seen-state to the client cache (plan 0124 Inc 4 — the S1/S2
 * staleness fix): wholesale-replaces bvcv, renders the S3 just-revealed
 * border from `just_seen`, clears `unseen` on exactly the `just_seen` nodes
 * (the unseen→seen transition set) so the S2 compass re-derives, and patches
 * the open conversation's sidebar entry with the response's conversation-
 * level `unseen` (the S1 dot) — then re-renders the sidebar + tree. All
 * seen-state comes from the response (the server derives it); the client
 * never re-derives it locally.
 * @param {string} convId — conversation id captured at schedule time.
 * @param {number} epoch — flush epoch captured at schedule time.
 */
async function flushView(convId, epoch) {
	try {
		const response = await fetch(api(`/conversations/${convId}/view`), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				// Dense current map (dense in, dense out).
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

		// An edit op or conversation switch intervened: its authoritative sync
		// owns bvcv, so discard this stale navigation's result entirely.
		if (epoch !== viewFlushEpoch) return;

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			// Never swallow: surface the raw error, keep the local navigation
			// applied, and leave a retry available (the next navigation
			// reschedules a fresh flush of the current map).
			appendError(
				`Failed to persist branch navigation (HTTP ${response.status}):\n${errMsg}`,
			);
			return;
		}

		const data =
			/** @type {{ status: string, branch_viewed_child_variant: JDBvcv, just_seen: string[], unseen: boolean }} */ (
				await response.json()
			);
		// Wholesale-replace bvcv from the echoed dense map (never merge).
		JD.state.bvcv = data.branch_viewed_child_variant;
		// Plan 0124 Inc 2 (S3): the nodes THIS PUT just marked seen (the
		// viewed path's nodes unseen before this response's seen-mark) —
		// render the just-revealed run border from them now (the navigation
		// re-rendered with the border cleared; this response re-derives it).
		JD.state.justSeenNodeIds = data.just_seen;
		window.applyJustSeenBorders();
		// Plan 0124 Inc 4 (the S1/S2 staleness fix): apply the response's
		// seen-state to the client cache WITHOUT re-fetching. `just_seen` is
		// EXACTLY the unseen→seen transition set — the mark's WHERE clause is
		// `revision > last_seen_revision`, so a node is in `just_seen` iff it
		// was unseen before this PUT and is seen after it — and clearing
		// `unseen` on precisely those nodes is therefore exact (no client-side
		// derivation, no guessing; the client applies what the response says).
		for (const id of data.just_seen) {
			const node = JD.state.messageById[id];
			if (node) node.unseen = false;
		}
		// S1: the server's conversation-level `unseen` (the SAME any-node
		// derivation as the list projection, computed post-mark in the PUT's
		// own tx) patches the open conversation's sidebar entry — the dot
		// clears exactly when the last unseen node is viewed. Patches the
		// entry's `unseen` field directly (NOT patchConversationListEntry,
		// which needs the conversation-level revision pair this response does
		// not carry); updated_at is untouched, so the stable sort order holds.
		const convEntry = JD.state.conversations.find((c) => c.id === convId);
		if (convEntry) convEntry.unseen = data.unseen;
		// Re-render the sidebar (S1 dot) and re-derive the tree (S2 compass —
		// it reads the per-node `unseen` flags just cleared). The normal render
		// chokepoints, no hand-mutated DOM.
		window.renderConversationList();
		window.renderTree();
	} catch (err) {
		if (epoch !== viewFlushEpoch) return;
		const errText = err instanceof Error ? err.message : String(err);
		appendError(`Failed to persist branch navigation:\n${errText}`);
	}
}

/**
 * Plan 0123 Inc 3 (item C): persist the user's CURRENT navigation immediately,
 * bypassing the debounce.
 *
 * A generation's run START repoints the stored view column to the generating
 * branch (the backend's persist_head). The user's ◀/▶ navigation updates
 * JD.state.bvcv immediately but persists via the debounced flush
 * (VIEW_FLUSH_DELAY_MS) — which may not have landed by the time the
 * generation terminates. Persisting now makes the subsequent authoritative
 * sync (the GET) reflect the USER's view instead of yanking the viewport to
 * the generating branch. flushView's epoch check still applies:
 * cancelViewFlush below bumps the epoch (so any in-flight flush's echo is
 * discarded), and a NEW op starting during this PUT invalidates it the same
 * way.
 * @param {string} convId — the (captured) conversation id to persist to.
 */
async function persistViewNow(convId) {
	cancelViewFlush();
	await flushView(convId, viewFlushEpoch);
}

/**
 * Plan 0124 Inc 2 (pagehide): flush the pending navigation view on page
 * hide/unload (reload, tab close, navigating away) — best-effort,
 * sendBeacon-style (a keepalive PUT, which the browser lets complete after
 * the page goes away).
 *
 * Why: the debounced flushView (VIEW_FLUSH_DELAY_MS) may not have fired by
 * the time the page unloads, so the last bvcv change (the last ◀/▶
 * navigation) would be lost — reopening the conversation would land on the
 * PREVIOUS view and its nodes would re-appear as unseen. This is the
 * reload-edge fix: the last navigation is durable. The in-session 500ms
 * debounce is untouched (this covers only the unload edge). Best-effort by
 * design: no error surfacing (the page is going away), never throws.
 */
function flushViewOnPagehide() {
	const convIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdEl?.value ?? "";
	if (!convId) return;
	// A pending debounced flush is superseded by this one (same dense map —
	// last write wins; dropping the timer is hygiene on the way out).
	if (viewFlushTimer !== null) {
		clearTimeout(viewFlushTimer);
		viewFlushTimer = null;
	}
	fetch(api(`/conversations/${convId}/view`), {
		method: "PUT",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify({ branch_viewed_child_variant: JD.state.bvcv }),
		// SendBeacon-style: the request survives the page going away.
		keepalive: true,
	}).catch(() => {
		// Best-effort — the page is going away; nothing to surface.
	});
}

/**
 * Navigate to a sibling RUN by index offset. The navigation unit is the run
 * (plan 0050): the card's final leaf resolves to its run (leaf → run_id →
 * head), and the branch point (plan 0078 F1 / plan 0102 DD3) is the node
 * whose children are the run's sibling runs — the ANCHOR U for most runs
 * (resolved through the run's same-run members: a branch-flow notice N
 * carries the run's run_id and hangs between the head and U), the USER-RUN N
 * for the first-class user run (DD3: the sibling assistant runs hang under
 * the N, the U's only child being the N itself). The siblings are ALL of the
 * branch point's children (heads and notices alike — the only nodes with
 * dense variants; the leaf's own variant is the 0 run-internal sentinel).
 * A PROVISIONAL leaf (plan 0123 Inc 5, S7) resolves through the SAME chain:
 * the backend keeps the uniform invariant that a provisional node's run_id
 * always names an EXISTING row — itself — so `head` is the node itself and
 * the chain (resolveRunAnchor / branchPointOf / variantCarrierOf) resolves
 * its branch point and dense-variant carrier in BOTH shapes (quiet: the
 * provisional head under the anchor U; stale: the provisional notice under
 * the user-run N).
 * @param {string} messageId — the card's final-leaf id to navigate from
 * @param {number} direction — -1 for previous, 1 for next
 */
function navigateBranch(messageId, direction) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	// Plan 0123 Inc 2 (item 3): sibling navigation is READ-ONLY — no inflight
	// gate (replaces plan 0111 D2's). The stream never yanks the viewport
	// (placeRelayedRow only extends forward on the current branch), so ◀/▶
	// during a generation of THIS conversation races nothing; the generation's
	// authoritative sync (wholesale bvcv replace + full re-fetch) repairs any
	// drift on completion.
	if (!convIdInput?.value || !messageId) return;

	try {
		// A missing leaf / branch point here is a contract violation (corrupt
		// or inconsistent state) — throw, never a silent no-op (surfaced via
		// the catch below's showError), matching the branchMessage idiom
		// above.
		const leaf = JD.state.messageById[messageId];
		if (!leaf) {
			throw new Error(
				`navigateBranch: message ${messageId} not found in state — cannot resolve the run to navigate`,
			);
		}
		let branchPoint;
		let currentSibling;
		if (!leaf.run_id) {
			throw new Error(
				`navigateBranch: card ${messageId} has no run_id — cannot address the run to navigate`,
			);
		}
		const head = JD.state.messageById[leaf.run_id.slice(2)];
		if (!head) {
			throw new Error(
				`navigateBranch: run head ${leaf.run_id.slice(2)} not found in state — cannot navigate`,
			);
		}
		// The branch point (plan 0078 F1 / plan 0102 DD3): the ANCHOR U node
		// the run branches from, resolved through the run's same-run members
		// (a branch-flow notice N carries the run's run_id and hangs between
		// the head and U) — EXCEPT the first-class user run, whose branch
		// point is the USER-RUN N (the sibling assistant runs hang under the
		// N). The run's dense-variant carrier AT the branch point — the
		// current sibling — is the branch point's child that roots the run's
		// span (variantCarrierOf): the TOPMOST node for most runs, the HEAD
		// for a user run, the STALENESS NOTICE for a DD5 run (plan 0103).
		// A PROVISIONAL leaf takes this same path: its run_id is
		// self-referencing (plan 0123 Inc 5, S7), so `head` is the node
		// itself — no shortcut.
		const { anchor, topmost } = resolveRunAnchor(head);
		branchPoint = branchPointOf(anchor, topmost);
		currentSibling = variantCarrierOf(head, branchPoint);

		const siblings = [];
		for (const m of Object.values(JD.state.messageById)) {
			if (m.parent_id === branchPoint.id) {
				siblings.push(m);
			}
		}
		siblings.sort((a, b) => a.variant - b.variant);
		if (siblings.length < 2) return;

		const currentIndex = siblings.findIndex((m) => m.id === currentSibling.id);
		const newIdx =
			(currentIndex + direction + siblings.length) % siblings.length;
		const newTopmost = siblings[newIdx];

		// Frontend-owned navigation (switch_sibling analog): record the
		// newly-viewed sibling in bvcv locally (bvcv is branch-point-keyed —
		// U-keyed for most runs, user-run-N-keyed for the first-class user
		// run, plan 0102 DD3 — value = the viewed sibling's variant: a head
		// or a notice, the branch point's children). The durable persist (the
		// view endpoint) is scheduled below, debounced; edit ops remain the
		// authoritative sync and cancel any pending flush.
		JD.state.bvcv[branchPoint.id] = newTopmost.variant;

		// Walk up from the newly-viewed sibling to root, keeping [id,
		// variant] pairs (never discard the variant). extendToLeaf below
		// descends through a notice (non-U, exactly one child) when the new
		// sibling is one.
		/** @type {Array<[string, number]>} */
		const newPath = [];
		let currentId = newTopmost.id;
		while (currentId) {
			const m = JD.state.messageById[currentId];
			if (!m) break;
			newPath.unshift([currentId, m.variant]);
			if (!m.parent_id) break;
			currentId = m.parent_id;
		}

		// Ensure childrenByParent is up-to-date before extending the path.
		buildTree();

		// Extend the path to include all descendants along this branch.
		const fullPath = extendToLeaf(newPath);

		// Capture the old path BEFORE the swap below (the swap truncates the
		// array in place, so the capture is mandatory for the partial
		// re-render's common-prefix computation).
		const oldPath = JD.state.activePath.slice();

		// Update activePath with extended path.
		JD.state.activePath.length = 0;
		JD.state.activePath.push(...fullPath);

		// Log state after navigation
		console.log("[navigateBranch] new activePath:", JD.state.activePath);
		console.log(
			"[navigateBranch] messageById keys:",
			Object.keys(JD.state.messageById),
		);

		// Plan 0124 Inc 2 (S3): the just-revealed border lasts for the
		// CURRENT view only — drop the old view's just-seen nodes before the
		// re-render (renderNavigation re-applies from this, so the old
		// border falls off). The new view's `just_seen` arrives with the
		// debounced PUT below and re-derives the border on the new view.
		JD.state.justSeenNodeIds = [];

		// Re-render (partial: keep the DOM of the fully-common turn prefix,
		// rebuild only the diverging suffix).
		window.renderNavigation(oldPath, JD.state.activePath);

		// Persist the navigated view durably (debounced; last write wins).
		scheduleViewFlush();
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		showError(messageId, `Failed to navigate branch:\n${errText}`, null);
	}
}

window.setConversationId = setConversationId;
window.branchMessage = branchMessage;
window.forkConversation = forkConversation;
window.navigateBranch = navigateBranch;
// Exposed so edit ops and conversation switches (in other modules) can cancel
// a pending navigation flush the moment they begin an authoritative sync.
window.cancelViewFlush = cancelViewFlush;
// Plan 0123 Inc 3 (item C): exposed so the generation terminal paths (this
// file's branch op, the continue op in conversation_continue.js, and the
// attached-stream terminal in generations.js) can persist the user's current
// navigation before their authoritative sync.
window.persistViewNow = persistViewNow;
// Plan 0124 Inc 2: the pagehide view flush — app.js registers the pagehide
// listener at startup. Best-effort durability of the last navigation.
window.flushViewOnPagehide = flushViewOnPagehide;
