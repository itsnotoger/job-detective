/// <reference path="./global.d.ts" />

/**
 * Branching operations: branchMessage, forkConversation, navigateBranch.
 * Navigation persists the dense bvcv debounced via PUT /conversations/:id/view;
 * edit ops are the authoritative sync (their responses + the GET re-fetch
 * wholesale-replace bvcv) and cancel/invalidate pending navigation flushes, so
 * a stale navigation write never races an edit op. bvcv crosses the wire
 * dense in, dense out.
 */

const VIEW_FLUSH_DELAY_MS = 500;

/** @type {number | null} */
let viewFlushTimer = null;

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
 * Adopt the branch's backend-allocated node. No view flush before adoption:
 * the backend 400s a dense bvcv referencing missing children
 * (backend/src/handlers/bvcv.rs validate_dense_bvcv).
 * @param {Message} node - the provisional node (from the status line or the
 *   first relayed row, already mapped via messageFromWireRow)
 * @param {string} branchPointId
 * @param {string} convId - the conversation captured at the op's start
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
 * @param {string} messageId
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

	clearRunFailure(convId);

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
			armHoldExpiry(convId);
			const errMsg = await extractErrorMessage(response);
			// 400 = generation rejection: the bubble carries the "Show validation" action slot (one surface, one lifecycle).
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
		// Abnormal end: the backend rolls back the provisional node (deleted;
		// the branch point's stored bvcv re-packed to the SOURCE sibling), so a
		// view PUT of the adopted map 400s (child-exists). Asymmetry rule:
		// persist the view only when navigation is NOT the adopted variant (that
		// PUT validates); when it is, skip - the sync's GET corrects bvcv.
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
 * Fork the conversation at the run containing messageId. The run is the unit
 * of action: forking a user-role target forks the whole [U, N] run, so the
 * wire forking point is the viewed notice child of U, not U itself. A
 * childless U passes through so the backend's "the run has not started"
 * rejection remains the error surface.
 * @param {string} messageId
 */
async function forkConversation(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value || !messageId) return;

	const convId = convIdInput.value;

	const weOwnOpsFlag = !JD.state.inflightOps[convId];
	JD.state.inflightOps[convId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();

	const _messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
	const retryFn = () => forkConversation(messageId);

	clearRunFailure(convId);
	clearTransientSurfaces(convId);

	try {
		// The run is the unit of action: when the target is the head U of a
		// user run, fork the whole [U, N] run by sending the viewed notice
		// child as the forking point. The backend clones selected_path[..=fp]
		// inclusive, so forking at N keeps U as an ancestor; forking at U
		// would end the clone at U and drop the notice. Childless U passes
		// through so the backend's "the run has not started" rejection is the
		// error surface.
		let forkPointId = messageId;
		const target = JD.state.messageById[messageId];
		if (target?.role === "user") {
			const children = JD.state.childrenByParent.get(messageId);
			if (children && children.length > 0) {
				const v = JD.state.bvcv[messageId];
				if (v === undefined) {
					throw new Error(
						"The bvcv is dense over U nodes - every U node with at least one child carries an entry - so a missing entry is a bvcv contract violation.",
					);
				}
				const found = children.find((c) => c.variant === v);
				if (!found) {
					throw new Error(
						`Stale navigation - the bvcv entry for U ${messageId} points at variant ${v}, but no child of U carries that variant.`,
					);
				}
				forkPointId = found.id;
			}
		}

		const response = await jdFetch(api(`/conversations/${convId}/fork`), {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				forking_point_id: forkPointId,
				branch_viewed_child_variant: JD.state.bvcv,
			}),
		});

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
 * @param {string} convId
 * @param {number} epoch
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
 * @param {string} convId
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
 * Navigate by user run. Branch-point/variant mechanics: tree.js + CLAUDE.md glossary (Run/Variant).
 * @param {string} messageId - the card's final-leaf id to navigate from
 * @param {number} direction - -1 for previous, 1 for next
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

		JD.state.bvcv[branchPoint.id] = newTopmost.variant;

		/** @type {Array<[string, number]>} */
		const newPath = [];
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

		clearRunFailure(convIdInput.value);
		clearTransientSurfaces(convIdInput.value);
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
