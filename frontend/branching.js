/// <reference path="./global.d.ts" />

/**
 * Branching operations: branchMessage, forkConversation, navigateBranch.
 * Invariants: (1) per-conversation op/generation bits (JD.state.inflightOps /
 * inflightGenerations): set synchronously before the op's first await
 * (authoritative ops via beginAuthoritativeOp, conversation.js), cleared in
 * the op's finally; a second attempt on a busy conversation no-ops with a
 * single guard bubble, other conversations unaffected. (2) Navigation persists
 * the dense bvcv debounced via PUT /conversations/:id/view; edit ops are the
 * authoritative sync (their responses + the GET re-fetch wholesale-replace
 * bvcv) and cancel/invalidate pending navigation flushes so a stale navigation
 * write never races an edit op. (3) UI mutations apply only while the captured
 * conversation is still the open one. (4) Ops capture the conversation id at
 * op start; guards compare against the captured value, never a re-read of the
 * input. (5) bvcv crosses the wire dense in, dense out.
 */

const VIEW_FLUSH_DELAY_MS = 500;

/** @type {number | null} */
let viewFlushTimer = null;

/**
 * Monotonic epoch; an in-flight flush whose captured epoch changed by
 * response time was superseded by an edit op or a conversation switch — its
 * echo is discarded.
 */
let viewFlushEpoch = 0;

/**
 * @param {string} id
 */
function setConversationId(id) {
	const el = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (el) el.value = id;
}

/**
 * Adopt the branch's backend-allocated node. No scheduleViewFlush: the
 * backend validates a view PUT of a dense bvcv against existing children, so
 * a flush before adoption would 400 (child-exists). The node's id is stable
 * across the run — placeRelayedRow overwrites the provisional node in place.
 * @param {Message} node — the provisional node (from the status line or the
 *   first relayed row, already mapped via messageFromWireRow)
 * @param {string} branchPointId
 * @param {string} convId — the conversation captured at the op's start
 */
function adoptBranchNode(node, branchPointId, convId) {
	JD.state.messageById[node.id] = node;
	buildTree();
	if (node.run_id) {
		setActiveGenerationRun(convId, node.run_id);
	}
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
 * @param {string} messageId — the card's final-leaf id (the run is resolved from it via run_id)
 */
async function branchMessage(messageId) {
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);

	if (!convIdInput.value || !messageId) return;

	if (JD.state.inflightOps[convIdInput.value]) {
		showInflightGuard(convIdInput.value);
		return;
	}

	const convId = convIdInput.value;

	// U11 (plan 0147): operation start is the deferred clear moment for this
	// conversation's recorded generation error (a fresh error from THIS
	// operation, if it fails, re-records through showRunFailure). The
	// transient clear lives in beginAuthoritativeOp.
	clearRunFailure(convId);

	// Branch starts a generation: the op bit AND the generation bit.
	window.beginAuthoritativeOp(convId, true);
	/** @type {string | null} */
	let adoptedBranchPointId = null;
	/** @type {number | null} */
	let adoptedVariant = null;
	let runAccepted = false;

	try {
		const leaf = JD.state.messageById[messageId];
		const runId = leaf?.run_id;
		if (!runId) {
			throw new Error(
				`branchMessage: card ${messageId} has no run_id — cannot address the run to branch`,
			);
		}
		const head = JD.state.messageById[runId.slice(2)];
		if (!head) {
			throw new Error(
				`branchMessage: run head ${runId.slice(2)} not found in state — cannot resolve the branch point`,
			);
		}
		const { anchor, topmost } = resolveRunAnchor(head);
		const branchPointId = branchPointOf(anchor, topmost).id;
		adoptedBranchPointId = branchPointId;
		let adopted = false;
		const response = await jdFetch(
			api(`/conversations/${convId}/branch`),
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					run_id: runId,
					branch_viewed_child_variant: JD.state.bvcv,
					tools: JD.state.enabledTools,
					generate_reasoning: JD.state.generateReasoning,
					cache_ttl: JD.state.cacheTtl,
				}),
			},
			{ streaming: true },
		);

		if (!response.ok) {
			// Event-based grace (issue B), event (i): a NON-2xx response is a
			// synchronous failure (no relay left to fail later) - arm the
			// hold expiry clocks for the surfaces this op start held. (A 2xx
			// acceptance does NOT arm: the run can still fail later as a
			// relayed RunFailedError line, which must find the held surface
			// and wiggle it in place; the settle in the finally arms then.)
			armHoldExpiry(convId);
			const errMsg = await extractErrorMessage(response);
			// 400 = a generation rejection: the bubble carries the
			// "Show validation" action slot INSIDE it (one surface, one
			// lifecycle — the panel is opened from the bubble).
			const action =
				response.status === 400
					? {
							label: "Show validation",
							title:
								"Inspect this conversation for violations (validate) and read their solutions",
							onclick: () => openValidation(),
						}
					: undefined;
			showTransientError(`Failed to branch message:\n${errMsg}`, action);
			return;
		}
		runAccepted = true;

		hideError(messageId);
		await readRunResponse(
			response,
			(row) => {
				if (convIdInput.value === convId) {
					if (!adopted) {
						adopted = true;
						const node = messageFromWireRow(row);
						adoptedVariant = node.variant;
						adoptBranchNode(node, branchPointId, convId);
					} else {
						placeRelayedRow(row);
					}
				}
			},
			(status) => {
				if (convIdInput.value === convId && !adopted && status.node) {
					adopted = true;
					const node = messageFromWireRow(status.node);
					adoptedVariant = node.variant;
					adoptBranchNode(node, branchPointId, convId);
				}
			},
		);

		if (convIdInput.value === convId) {
			await window.persistViewNow(convId);
		}

		await syncConversation(convId);
	} catch (err) {
		// Abnormal end (stop / mid-run failure): the backend has ROLLED BACK
		// the provisional node — deleted it, re-packing the branch point's
		// stored bvcv to the SOURCE (pre-branch view) — so the adopted child
		// may be DELETED and a view PUT of that map would 400 (child-exists
		// validation). So persist the user's view first ONLY if their current
		// navigation is a surviving child (not the deleted adopted variant) —
		// that PUT passes validation and keeps their ◀/▶ choice from being
		// yanked; still on the adopted branch? skip the PUT — the sync's GET
		// wholesale-corrects bvcv. (Post-promotion stop/failure: no-op
		// rollback — the node survives, the stored bvcv already points at it,
		// so the sync-only path preserves the view there too.)
		const reconcileView = async () => {
			const stillOnAdopted =
				adoptedVariant !== null &&
				adoptedBranchPointId !== null &&
				JD.state.bvcv[adoptedBranchPointId] === adoptedVariant;
			if (!stillOnAdopted) await window.persistViewNow(convId);
			await syncConversation(convId);
		};
		if (err instanceof RunStoppedError) {
			if (convIdInput.value === convId) {
				await reconcileView();
				// Hint (plan 0147): an explicit non-failure ending.
				showHint(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
			}
			return;
		}
		console.error("branchMessage failed:", err);
		if (convIdInput.value === convId && runAccepted) {
			await reconcileView();
		}
		// Honest label (plan 0147): the run's own failure text verbatim,
		// prefixed with the operation name.
		showRunFailure(convId, `Branch: ${runFailureText(err)}`);
	} finally {
		delete JD.state.inflightOps[convId];
		delete JD.state.inflightGenerations[convId];
		delete JD.state.activeGenerationRun[convId];
		clearInflightGuard(convId);
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(convId);
		if (convIdInput.value === convId) removeInProgressEllipsis();
	}
}

/**
 * @param {string} messageId
 */
async function forkConversation(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value || !messageId) return;

	const convId = convIdInput.value;

	// Fork stays functional during an in-flight generation (the backend
	// excludes fork from the 409 guard, and the clone follows the request's
	// dense bvcv): the ops bit is OWNERSHIP-captured — set only when free,
	// and cleared in the finally only if this fork set it (a fork during a
	// generation must not delete the generation op's flag); no generation
	// bit (fork writes to a new conversation, the backend registers none
	// for it).
	const weOwnOpsFlag = !JD.state.inflightOps[convId];
	JD.state.inflightOps[convId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();

	const _messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
	const retryFn = () => forkConversation(messageId);

	// U11 (plan 0147): operation start is the deferred clear moment for this
	// conversation's recorded generation error (a fresh error from THIS
	// operation, if it fails, re-records through showRunFailure) and the
	// transient clear moment. (Fork does not route through
	// beginAuthoritativeOp — it ownership-captures the ops flag — so the
	// transient clear is explicit here.)
	clearRunFailure(convId);
	clearTransientSurfaces(convId);

	try {
		const response = await jdFetch(api(`/conversations/${convId}/fork`), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				forking_point_id: messageId,
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

		// Event-based grace (issue B), event (a): the op's first backend
		// response arrived (any status) - arm the hold expiry clocks.
		// Essential here: the fork finally clears the guard (arms event
		// (b)) only when this fork owns the ops flag.
		armHoldExpiry(convId);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			console.error("forkConversation failed:", errMsg);
			showError(messageId, `Failed to fork conversation:\n${errMsg}`, retryFn);
			return;
		}

		hideError(messageId);

		const data = await response.json();

		JD.state.bvcv = data.branch_viewed_child_variant;

		await showConversation(data.id, "");

		window.fetchConversations();
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		console.error(err);
		showError(messageId, `Failed to fork conversation:\n${errText}`, retryFn);
	} finally {
		if (weOwnOpsFlag) {
			delete JD.state.inflightOps[convId];
			clearInflightGuard(convId);
		}
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(convId);
	}
}

function cancelViewFlush() {
	if (viewFlushTimer !== null) {
		clearTimeout(viewFlushTimer);
		viewFlushTimer = null;
	}
	viewFlushEpoch++;
}

function scheduleViewFlush() {
	const convIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdEl?.value ?? "";
	if (!convId) return;

	if (viewFlushTimer !== null) clearTimeout(viewFlushTimer);
	const epoch = viewFlushEpoch;
	viewFlushTimer = setTimeout(() => {
		viewFlushTimer = null;
		flushView(convId, epoch);
	}, VIEW_FLUSH_DELAY_MS);
}

/**
 * All seen-state comes from the response — never re-derived locally.
 * @param {string} convId — conversation id captured at schedule time.
 * @param {number} epoch — flush epoch captured at schedule time.
 */
async function flushView(convId, epoch) {
	try {
		const response = await jdFetch(api(`/conversations/${convId}/view`), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

		if (epoch !== viewFlushEpoch) return;

		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			showTransientError(
				`Failed to persist branch navigation (HTTP ${response.status}):\n${errMsg}`,
			);
			return;
		}

		const data =
			/** @type {{ status: string, branch_viewed_child_variant: JDBvcv, just_seen: string[], unseen: boolean }} */ (
				await response.json()
			);
		JD.state.bvcv = data.branch_viewed_child_variant;
		JD.state.justSeenNodeIds = data.just_seen;
		window.applyJustSeenBorders();
		for (const id of data.just_seen) {
			const node = JD.state.messageById[id];
			if (node) node.unseen = false;
		}
		// Patched directly, NOT via patchConversationListEntry, which needs
		// the revision pair this response does not carry.
		const convEntry = JD.state.conversations.find((c) => c.id === convId);
		if (convEntry) convEntry.unseen = data.unseen;
		window.renderConversationList();
		window.renderTree();
	} catch (err) {
		if (epoch !== viewFlushEpoch) return;
		const errText = err instanceof Error ? err.message : String(err);
		showTransientError(`Failed to persist branch navigation:\n${errText}`);
	}
}

/**
 * @param {string} convId — the (captured) conversation id to persist to.
 */
async function persistViewNow(convId) {
	cancelViewFlush();
	await flushView(convId, viewFlushEpoch);
}

function flushViewOnPagehide() {
	const convIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const convId = convIdEl?.value ?? "";
	if (!convId) return;
	if (viewFlushTimer !== null) {
		clearTimeout(viewFlushTimer);
		viewFlushTimer = null;
	}
	jdFetch(api(`/conversations/${convId}/view`), {
		method: "PUT",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify({ branch_viewed_child_variant: JD.state.bvcv }),
		keepalive: true,
	}).catch(() => {});
}

/**
 * Navigate by USER RUN (a run's N siblings), not by node. The branch point
 * is resolved from the run's ANCHOR U node (not the run head) because
 * siblings hang under the U node — the first-class user run is the
 * exception, whose branch point is the USER-RUN N.
 * Branch-point/variant mechanics: tree.js (branchPointOf, variantCarrierOf).
 * @param {string} messageId — the card's final-leaf id to navigate from
 * @param {number} direction — -1 for previous, 1 for next
 */
function navigateBranch(messageId, direction) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value || !messageId) return;

	try {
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
		// run — value = the viewed sibling's variant: a head or a notice,
		// the branch point's children). The durable persist (the
		// view endpoint) is scheduled below, debounced; edit ops remain the
		// authoritative sync and cancel any pending flush.
		JD.state.bvcv[branchPoint.id] = newTopmost.variant;

		/** @type {Array<[string, number]>} */
		const newPath = [];
		// Cycle guard (same contract as placeRelayedRow): a valid parent
		// chain visits each message at most once — a repeated id is corrupt
		// row data. The guard THROWS the raw cycle path (no silent break —
		// that would hide the corruption); the throw lands in this op's
		// catch, which surfaces the raw details as the op's failure.
		const seen = /** @type {Set<string>} */ (new Set());
		let currentId = newTopmost.id;
		while (currentId) {
			const m = JD.state.messageById[currentId];
			if (!m) break;
			if (seen.has(currentId)) {
				throw new Error(
					`navigateBranch: revisit of node ${currentId} (walked: ${newPath.map((p) => p[0]).join(" -> ")} -> ${currentId}) — a parent cycle in the message graph`,
				);
			}
			seen.add(currentId);
			newPath.unshift([currentId, m.variant]);
			if (!m.parent_id) break;
			currentId = m.parent_id;
		}

		buildTree();

		const fullPath = extendToLeaf(newPath);

		const oldPath = JD.state.activePath.slice();

		JD.state.activePath.length = 0;
		JD.state.activePath.push(...fullPath);

		JD.state.justSeenNodeIds = [];

		// U11 (plan 0147, Inc 8 hold + grace): the sibling switch is the
		// deferred clear moment for this conversation's recorded generation
		// error - the rendered bubble is HELD (not destroyed), and the
		// record is deleted with it at grace expiry - at the point the new
		// path becomes active, before the re-render. The transient clear is
		// explicit here too (holds likewise): unlike a full re-render (which
		// detaches every stray by construction), this diff-render leaves
		// transients in the DOM, and it is the navigation exception to the
		// op-start clear. A fresh error from the next operation re-records
		// through showRunFailure.
		clearRunFailure(convIdInput.value);
		clearTransientSurfaces(convIdInput.value);
		// Inc 8: a sibling switch is the one clear moment with NO op to arm
		// the held surfaces (no response will arrive, no settle will follow)
		// - arm them here directly. When an op IS in flight, its own
		// response/settle arms them (and a same-op re-failure can still
		// wiggle the held bubble before then).
		if (!JD.state.inflightOps[convIdInput.value]) {
			armHoldExpiry(convIdInput.value);
		}

		window.renderNavigation(oldPath, JD.state.activePath);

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
window.cancelViewFlush = cancelViewFlush;
window.persistViewNow = persistViewNow;
window.flushViewOnPagehide = flushViewOnPagehide;
