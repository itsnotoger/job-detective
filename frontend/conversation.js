/// <reference path="./global.d.ts" />

/**
 * Conversation flow ops. The validation panel (conversation_validation.js)
 * and the run-continuation group (conversation_continue.js) load after this
 * file; the group calls back into syncConversation / placeRelayedRow, and
 * the panel is opened from the 400 bubble's in-bubble action slot (the
 * showTransientError action descriptor → openValidation).
 */

/** @param {string} modelId */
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
 * @param {string} conversationId
 * @param {string} modelId
 */
async function showConversation(conversationId, modelId) {
	const s = JD.state;
	if (s.isFetchingConversation.value) return;
	s.isFetchingConversation.value = true;

	// Flush the outgoing conversation's navigation BEFORE the switch replaces
	// the global bvcv slot: a pending debounced view flush would otherwise be
	// cancelled (below) and its navigation lost. persistViewNow cancels the
	// pending flush and persists immediately; its response adopts the outgoing
	// bvcv into the global slot, which the incoming sync (syncConversation)
	// then overwrites. Because the persist is awaited, that adoption happens
	// strictly before the incoming sync, so the incoming bvcv always wins; the
	// epoch guard (viewFlushEpoch) keeps any concurrent flush from racing it.
	const outgoingConvIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const outgoingConvId = outgoingConvIdEl?.value ?? "";
	if (outgoingConvId && outgoingConvId !== conversationId) {
		await window.persistViewNow(outgoingConvId);
	}

	// A switch is an authoritative re-fetch: cancel the pending flush + clear per-view stale-child state.
	cancelViewFlush();
	s.staleChildren = {};

	window.detachActiveStream();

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
	setSendEnabled(JD.state.models.length > 0);
	if (modelId?.trim()) {
		modelIdInput.value = modelId;
	} else {
		modelIdInput.value = "";
	}
	updateConversationModelDisplay(modelId);

	JD.state.currentConversationApplicationIds = [];
	const jobDisplay = /** @type {HTMLElement | null} */ (
		document.getElementById("conversation-job")
	);
	if (jobDisplay) {
		jobDisplay.innerHTML = "";
		jobDisplay.title = "";
	}

	switchView("conversation");

	// renderConversationList is the single source of truth for the sidebar's
	// active class + per-row status icon / stop button.
	window.renderConversationList();

	clearMessages();
	if (headerInfo) {
		headerInfo.innerText = `Conversation: ${conversationId.slice(0, 8)}`;
	}

	try {
		const syncResult = await syncConversation(conversationId);
		// Attach the in-flight generation's relay stream (reload-resume).
		if (
			syncResult &&
			syncResult.active_generation_seq != null &&
			JD.state.inflightGenerations[conversationId] !== true
		) {
			setSendEnabled(JD.state.models.length > 0);
			window.renderConversationList();
			window.attachStream(conversationId, syncResult.active_generation_seq);
		}
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		showTransientError(`Error loading conversation:\n${msg}`);
		console.error("showConversation failed:", err);
	} finally {
		s.isFetchingConversation.value = false;
	}

	// U11 (plan 0147): if a generation error was recorded for this
	// conversation, re-render it now — AFTER the sync re-render (and the
	// clearMessages above), so the bubble survives. Opening counts as VIEWED
	// (unseen-dot semantics): the sidebar error status is cleared, while the
	// record is KEPT (the error persists across navigation and re-renders on
	// each open; the next edit operation in this conversation or a sibling
	// switch deletes it — clearRunFailure).
	rerenderRunFailure(conversationId);
}

/**
 * @param {string} conversationId
 * @returns {Promise<JDConversationDetail | false>}
 */
async function syncConversation(conversationId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput && convIdInput.value !== conversationId) return false;
	const response = await jdFetch(
		window.api(`/conversations/${conversationId}`),
	);
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response);
		showTransientError(`Failed to sync conversation:\n${errMsg}`);
		console.error("syncConversation failed:", errMsg);
		return false;
	}
	const data = /** @type {JDConversationDetail} */ (await response.json());

	// Seed the server-active set from this response (one of three writers of activeGenerations).
	if (data.active_generation_seq != null) {
		JD.state.activeGenerations[data.id] = true;
	}

	window.patchConversationListEntry(
		data.id,
		data.last_seen_revision,
		data.updated_at,
		data.messages.some((row) => row.unseen),
	);

	JD.state.bvcv = data.branch_viewed_child_variant;

	JD.state.justSeenNodeIds = data.just_seen;

	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	if (modelIdInput) modelIdInput.value = data.model_id ?? "";
	updateConversationModelDisplay(data.model_id ?? "");

	let linkedApps;
	try {
		const appsResp = await jdFetch(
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
		showTransientError(
			`Failed to load the conversation's linked jobs:\n${msg}`,
		);
		console.error("syncConversation linked-jobs fetch failed:", err);
		return false;
	}
	JD.state.currentConversationApplicationIds = linkedApps.map((a) => a.id);
	await fetchApplications();
	await window.updateConversationJobDisplay(
		JD.state.currentConversationApplicationIds,
	);

	JD.state.activePath.length = 0;
	if (Array.isArray(data.selected_path_variants)) {
		for (const pair of data.selected_path_variants) {
			JD.state.activePath.push([pair[0], pair[1]]);
		}
	}

	for (const key of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[key];
	}
	if (data.messages && Array.isArray(data.messages)) {
		for (const msgRow of data.messages) {
			JD.state.messageById[msgRow.id || ""] = messageFromWireRow(msgRow);
		}
	}

	buildTree();
	if (JD.state.activePath.length > 0) {
		renderTree();
	} else if (data.messages && data.messages.length > 0) {
		showTransientError("This conversation has no messages on the active path.");
	}
	return data;
}

/**
 * @param {JDWireMessage} row
 * @returns {Message}
 */
function messageFromWireRow(row) {
	return {
		id: row.id || "",
		role: /** @type {JDRole} */ (row.role),
		content: /** @type {Array<JDContentBlock>} */ (row.content),
		run_id: row.run_id ?? null,
		stop_reason: row.stop_reason ?? null,
		variant: row.variant,
		parent_id: row.parent_message_id || null,
		provisional: row.provisional ?? false,
		unseen: row.unseen ?? false,
	};
}

/** @param {JDWireMessage} row */
function placeRelayedRow(row) {
	const incoming = messageFromWireRow(row);
	JD.state.messageById[incoming.id] = incoming;
	buildTree();
	/** @type {Array<[string, number]>} */
	const path = [];
	// Cycle guard: a valid parent chain visits each message at most once — a
	// repeated id is corrupt row data (a self-parent or a cycle). The guard
	// THROWS the raw cycle path (no silent break — that would hide the
	// corruption); the throw propagates to the op's catch, which records it
	// as a run failure with the raw details.
	const seen = /** @type {Set<string>} */ (new Set());
	let curId = incoming.id;
	while (curId) {
		const node = JD.state.messageById[curId];
		if (!node) break;
		if (seen.has(curId)) {
			throw new Error(
				`placeRelayedRow: revisit of node ${curId} (walked: ${path.map((p) => p[0]).join(" -> ")} -> ${curId}) — a parent cycle in the message graph`,
			);
		}
		seen.add(curId);
		path.unshift([node.id, node.variant]);
		if (!node.parent_id) break;
		curId = node.parent_id;
	}
	const active = JD.state.activePath;
	const onCurrentBranch =
		path.length >= active.length &&
		active.every((pair, i) => pair[0] === path[i][0] && pair[1] === path[i][1]);
	if (onCurrentBranch) {
		active.length = 0;
		for (const pair of path) active.push(pair);
	}
	renderTree();
	if (onCurrentBranch) appendInProgressEllipsis();
}

/**
 * Mark the captured conversation in-flight for an authoritative op: gate the
 * send button and drop any pending navigation flush so it can't race the op's
 * sync (see cancelViewFlush). Also the TRANSIENT clear moment (plan 0147):
 * every transient surface (error/hint/validation/guard) of the open
 * conversation is swept BY IDENTITY before the network call — the record and
 * its bubble are NOT touched (a non-generation op like delete keeps them).
 * @param {string} conversationId
 * @param {boolean} isGeneration
 */
function beginAuthoritativeOp(conversationId, isGeneration) {
	JD.state.inflightOps[conversationId] = true;
	if (isGeneration) JD.state.inflightGenerations[conversationId] = true;
	setSendEnabled(JD.state.models.length > 0);
	cancelViewFlush();
	clearTransientSurfaces(conversationId);
}

/**
 * Move a conversation's in-flight markers from one id to another: the
 * authoritative-op gate, the generation bit, and the first-learned run id.
 * Used when a NEW chat's captured id ("") is adopted to the minted id the
 * relayed U node carries — the in-flight state was started under the captured
 * id and must follow the conversation to its real id (so isConversationGenerating
 * / the Stop button see it). A no-op when from === to.
 * @param {string} fromId
 * @param {string} toId
 */
function remapInflightBits(fromId, toId) {
	if (fromId === toId) return;
	if (JD.state.inflightOps[fromId]) {
		JD.state.inflightOps[toId] = true;
		delete JD.state.inflightOps[fromId];
	}
	if (JD.state.inflightGenerations[fromId]) {
		JD.state.inflightGenerations[toId] = true;
		delete JD.state.inflightGenerations[fromId];
	}
	if (JD.state.activeGenerationRun[fromId]) {
		JD.state.activeGenerationRun[toId] = JD.state.activeGenerationRun[fromId];
		delete JD.state.activeGenerationRun[fromId];
	}
}

/**
 * Eagerly adopt a NEW chat's minted conversation id into the viewport the
 * moment the relayed U node carries it — not only at the terminal. This is
 * what makes the Stop path work for a new chat: openConversationId() returns
 * the adopted (non-null) id, so isOpenConversationGenerating() is true and the
 * Stop button appears, and the in-flight state is keyed to the real id. No-op
 * when newId is empty or already the current id (an existing chat, where the
 * captured id is already correct).
 * @param {string} conversationId - the captured id ("" for a new chat)
 * @param {string} newId - the minted id the U node carries
 * @param {HTMLSelectElement | null} modelSelect
 * @param {HTMLElement | null} headerInfo
 * @param {HTMLInputElement} convIdInput
 */
function adoptConversationIntoViewport(
	conversationId,
	newId,
	modelSelect,
	headerInfo,
	convIdInput,
) {
	if (!newId || newId === conversationId) return;
	convIdInput.value = newId;
	const modelIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-model-id")
	);
	if (modelIdInput) modelIdInput.value = modelSelect?.value ?? "";
	if (headerInfo) headerInfo.innerText = `Conversation: ${newId.slice(0, 8)}`;
	JD.state.pendingConversationKind = undefined;
	remapInflightBits(conversationId, newId);
	// Re-evaluate the button: the viewport now opens the adopted (generating)
	// conversation, so the Stop chrome appears — the captured id ("") was null
	// to openConversationId, so setSendEnabled at op start could not show it.
	setSendEnabled(JD.state.models.length > 0);
}

/**
 * @param {string} text
 * @returns {Promise<boolean>}
 */
async function sendMessage(text) {
	if (!text || typeof text !== "string") {
		showTransientError("Cannot send: message text is empty or invalid.");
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

	if (!convIdInput) {
		showTransientError(
			"Internal error: missing conversation ID input element.",
		);
		return false;
	}

	const conversationId = convIdInput.value;
	// The id this send's state is keyed to. For a NEW chat it starts as ""
	// (the captured id) and is EAGERLY adopted to the minted id the relayed U
	// node carries — every in-flight/terminal branch below reads adoptedId so
	// the Stop path, the syncs, and the finally's teardown target the real id.
	let adoptedId = conversationId;

	if (JD.state.inflightOps[conversationId]) {
		showInflightGuard(conversationId);
		return false;
	}

	// U11 (plan 0147): operation start is the deferred clear moment for this
	// conversation's recorded generation error (a fresh error from THIS
	// operation, if it fails, re-records through showRunFailure). The
	// transient clear lives in beginAuthoritativeOp.
	clearRunFailure(conversationId);

	beginAuthoritativeOp(conversationId, true);

	try {
		const url = window.api("/");
		const parentId =
			JD.state.activePath.length > 0
				? JD.state.activePath[JD.state.activePath.length - 1][0]
				: null;

		const response = await jdFetch(
			url,
			{
				method: "POST",
				headers: { "Content-Type": "application/json" },
				body: JSON.stringify({
					message: text,
					conversation_id: conversationId || null,
					model_id: /** @type {string} */ (modelSelect?.value ?? ""),
					parent_id: parentId,
					branch_viewed_child_variant: JD.state.bvcv,
					tools: JD.state.enabledTools,
					generate_reasoning: JD.state.generateReasoning,
					cache_ttl: JD.state.cacheTtl,
					...(!conversationId && JD.state.pendingConversationKind === "insight"
						? { kind: "insight" }
						: {}),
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
			armHoldExpiry(conversationId);
			const errMsg = await extractErrorMessage(response);
			// The field is never cleared on send, so a pre-confirmation
			// failure leaves it EXACTLY as typed (not trimmed, not cleared).
			// Transient (plan 0147): a synchronous rejection, not a recorded
			// run-failure — no sidebar dot.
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
			showTransientError(`Failed to send message:\n${errMsg}`, action);
			console.error("sendMessage failed:", errMsg);
			return false;
		}

		const data = /** @type {JDChatResponse} */ (
			await readRunResponse(
				response,
				(row) => {
					if (
						!conversationId &&
						row.conversation_id &&
						convIdInput.value === conversationId
					) {
						// Eager adoption: a NEW chat's captured id is ""; the
						// minted id first surfaces on the relayed U node. Adopt
						// it into the viewport NOW (before the terminal) so the
						// Stop path and the in-flight state target the real id.
						adoptConversationIntoViewport(
							conversationId,
							row.conversation_id,
							modelSelect,
							headerInfo,
							convIdInput,
						);
						adoptedId = row.conversation_id;
					}
					if (row.role === "user") {
						// DB confirmation: the backend commits the user row
						// BEFORE relaying it (persist_chat_unit0), so this
						// echoed node is the precise moment the text is
						// durable. Clear the field HERE (new AND existing
						// chats), independent of the run's outcome and of
						// Stop.
						window.setMessageInputValue("");
					}
					if (row.run_id) {
						setActiveGenerationRun(adoptedId, row.run_id);
					}
					if (convIdInput.value === adoptedId) placeRelayedRow(row);
				},
				() => {
					if (convIdInput.value === adoptedId) appendInProgressEllipsis();
				},
			)
		);

		if (!data.conversation_id || !data.user_message_id) {
			const badResp = JSON.stringify(data).slice(0, 300);
			console.error("sendMessage: unexpected response format:", badResp);
			showTransientError(
				`Chat endpoint returned unexpected format:\n${badResp}`,
			);
			return false;
		}

		if (convIdInput.value === adoptedId) {
			JD.state.bvcv = data.branch_viewed_child_variant;
			convIdInput.value = data.conversation_id;
			const modelIdInput = /** @type {HTMLInputElement} */ (
				document.getElementById("current-model-id")
			);
			modelIdInput.value = data.model_id;

			if (!conversationId) {
				if (headerInfo)
					headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0, 8)}`;
				JD.state.pendingConversationKind = undefined;
				window.fetchConversations();
			} else {
				if (headerInfo)
					headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0, 8)}`;
			}
		}

		await syncConversation(data.conversation_id);

		return true;
	} catch (err) {
		if (err instanceof RunStoppedError) {
			// Stop never clears the field: it was already cleared at the
			// U-node if confirmed, or the exact typed text remains if Stop
			// landed before confirmation.
			if (convIdInput.value === adoptedId) {
				await syncConversation(adoptedId);
				// Hint (plan 0147): an explicit non-failure ending — no
				// record, no sidebar dot.
				showHint(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
			}
			return false;
		}
		// The field is never cleared on send, so a pre-confirmation failure
		// leaves it EXACTLY as typed (not trimmed, not cleared).
		// A failed run's error line carries the conversation id (the
		// RunFailedError's conversationId) — for a NEW chat that is the only
		// place the minted id surfaces (the success final line never arrives).
		// Key the U11 record to it; fall back to the captured id — empty for a
		// new chat, where showRunFailure degrades to a bare transient bubble
		// (correct for pre-stream rejections, which mint nothing).
		const errorConvId =
			(err instanceof RunFailedError && err.conversationId) || conversationId;
		if (errorConvId !== conversationId && convIdInput.value === adoptedId) {
			// The user is still on the view they sent from: adopt the minted
			// id into the viewport (the success-path adoption's mirror) so the
			// record's open-conversation check — and this view — see the new
			// conversation, not the empty one. Sync before recording so the
			// re-render does not wipe the bubble (the showConversation U11
			// block's ordering).
			convIdInput.value = errorConvId;
			const modelIdInput = /** @type {HTMLInputElement | null} */ (
				document.getElementById("current-model-id")
			);
			if (modelIdInput) modelIdInput.value = modelSelect?.value ?? "";
			if (headerInfo)
				headerInfo.innerText = `Conversation: ${errorConvId.slice(0, 8)}`;
			JD.state.pendingConversationKind = undefined;
			// The finally's ellipsis guard compares against the captured id,
			// which no longer matches the adopted viewport — remove it here
			// instead.
			removeInProgressEllipsis();
			// A failed NEW chat: the success path's fetchConversations is never
			// reached, so the minted row is not yet in the list — fetch it so
			// the sync's patch and the record's open-conversation check see the
			// row (mirrors the success path's new-chat fetch). The finally's
			// refetchConversationsIfClosed(adoptedId) then correctly skips (the
			// minted id is the open conversation) instead of double-fetching.
			window.fetchConversations();
			await syncConversation(errorConvId);
		}
		// Honest label (plan 0147): the run's own failure text verbatim
		// (runFailureText) — no "Error connecting to backend" wrapper.
		showRunFailure(errorConvId, runFailureText(err));
		console.error("sendMessage failed:", err);
		return false;
	} finally {
		delete JD.state.inflightOps[adoptedId];
		delete JD.state.inflightGenerations[adoptedId];
		delete JD.state.activeGenerationRun[adoptedId];
		clearInflightGuard(adoptedId);
		// Event-based grace (issue B), event (ii): the op has SETTLED - arm
		// the hold expiry clocks under the CAPTURED key: a new chat's
		// captured key is "" (its op-start surfaces registered there), while
		// the clearInflightGuard above arms only the adopted/minted key.
		armHoldExpiry(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(adoptedId);
		if (convIdInput.value === adoptedId) removeInProgressEllipsis();
	}
}

/** @param {string} messageId */
async function deleteMessage(messageId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	const conversationId = convIdInput.value;

	if (JD.state.inflightOps[conversationId]) return;

	const target = JD.state.messageById[messageId];
	if (!target) return;

	if (!confirm("Delete this message?")) return;

	beginAuthoritativeOp(conversationId, false);

	let deleteSiblingSet = false;
	let targetUrl;
	try {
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

		const response = await jdFetch(targetUrl, {
			method: "DELETE",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({
				branch_viewed_child_variant: JD.state.bvcv,
				delete_sibling_set: deleteSiblingSet,
			}),
		});
		// Event-based grace (issue B), event (a): the op's first backend
		// response arrived (any status) - arm the hold expiry clocks.
		armHoldExpiry(conversationId);
		if (response.ok) {
			const data = await response.json();
			if (convIdInput.value === conversationId) {
				JD.state.bvcv = data.branch_viewed_child_variant;
			}
			await syncConversation(conversationId);
		} else {
			const errMsg = await extractErrorMessage(response);
			showTransientError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		showTransientError(`Failed to delete message: ${errText}`);
	} finally {
		delete JD.state.inflightOps[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(conversationId);
	}
}

/** @param {string} nodeId */
async function deleteNode(nodeId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	const conversationId = convIdInput.value;

	if (JD.state.inflightOps[conversationId]) return;

	const target = JD.state.messageById[nodeId];
	if (!target) return;

	if (!confirm("Delete this message?")) return;

	beginAuthoritativeOp(conversationId, false);

	try {
		const response = await jdFetch(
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
		// Event-based grace (issue B), event (a): the op's first backend
		// response arrived (any status) - arm the hold expiry clocks.
		armHoldExpiry(conversationId);
		if (response.ok) {
			const data = await response.json();
			if (convIdInput.value === conversationId) {
				JD.state.bvcv = data.branch_viewed_child_variant;
			}
			await syncConversation(conversationId);
		} else {
			const errMsg = await extractErrorMessage(response);
			showTransientError(`Failed to delete message:\n${errMsg}`);
		}
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		showTransientError(`Failed to delete message: ${errText}`);
	} finally {
		delete JD.state.inflightOps[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(conversationId);
	}
}

/** @param {string} messageId */
async function editMessage(messageId) {
	const msg = JD.state.messageById[messageId];
	if (!msg) return;

	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!convIdInput?.value) return;

	const conversationId = convIdInput.value;

	if (JD.state.inflightOps[conversationId]) return;

	const newText = prompt("Edit this message:", plainTextBlocks(msg.content));
	if (newText === null || newText.trim() === "") return;

	let maxChildVariant = 0;
	if (msg.role === "user") {
		const children = JD.state.childrenByParent.get(messageId);
		if (children) {
			for (const c of children) {
				if (c.variant > maxChildVariant) maxChildVariant = c.variant;
			}
		}
	}

	beginAuthoritativeOp(conversationId, false);

	try {
		const response = await jdFetch(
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
		// Event-based grace (issue B), event (a): the op's first backend
		// response arrived (any status) - arm the hold expiry clocks.
		armHoldExpiry(conversationId);
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			showTransientError(`Failed to edit message:\n${errMsg}`);
			return;
		}
		const data = await response.json();
		if (convIdInput.value === conversationId) {
			JD.state.bvcv = data.branch_viewed_child_variant;
			if (msg.role === "user" && maxChildVariant > 0) {
				JD.state.staleChildren[messageId] = maxChildVariant;
			}
		}
		await syncConversation(conversationId);
	} catch (err) {
		const errText = err instanceof Error ? err.message : String(err);
		showTransientError(`Failed to edit message: ${errText}`);
	} finally {
		delete JD.state.inflightOps[conversationId];
		clearInflightGuard(conversationId);
		setSendEnabled(JD.state.models.length > 0);
		window.refetchConversationsIfClosed(conversationId);
	}
}

window.showConversation = showConversation;
window.syncConversation = syncConversation;
window.sendMessage = sendMessage;
window.deleteMessage = deleteMessage;
window.deleteNode = deleteNode;
window.editMessage = editMessage;
window.updateConversationModelDisplay = updateConversationModelDisplay;
window.messageFromWireRow = messageFromWireRow;
window.placeRelayedRow = placeRelayedRow;
window.beginAuthoritativeOp = beginAuthoritativeOp;
