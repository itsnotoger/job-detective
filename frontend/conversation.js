/// <reference path="./global.d.ts" />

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

	// Navigating to an existing conversation must never leave the onboarding
	// scene stuck on screen.
	window.retireOnboardingLanding();

	const outgoingConvIdEl = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const outgoingConvId = outgoingConvIdEl?.value ?? "";
	if (outgoingConvId && outgoingConvId !== conversationId) {
		await window.persistViewNow(outgoingConvId);
	}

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

	window.renderConversationList();

	clearMessages();
	if (headerInfo) {
		headerInfo.innerText = `Conversation: ${conversationId.slice(0, 8)}`;
	}

	try {
		const syncResult = await syncConversation(conversationId);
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
	setSendEnabled(JD.state.models.length > 0);
}

/**
 * PUTs the viewed branch state before a terminal sync, so the backend's
 * just_seen response comes back empty for the run that just ended. The
 * terminal catch paths sync (GET) first to heal JD.state.bvcv, so the
 * payload this PUTs is never the stale pre-run map. No-op when the
 * conversation is not the one currently viewed.
 * @param {string} conversationId
 */
async function persistViewIfViewed(conversationId) {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput?.value === conversationId) {
		await window.persistViewNow(conversationId);
	}
}

/**
 * Send a user message through the real chat path.
 * @param {string} text
 * @param {(() => void) | undefined} onDispatch called synchronously once the
 * send is committed (guards passed, POST about to go out), before any
 * provider response exists. Used by the onboarding flow to retire the
 * landing the moment send fires, so the user watches the provisional
 * ellipsis in the regular chat view.
 * @returns {Promise<boolean>}
 */
async function sendMessage(text, onDispatch) {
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
	let adoptedId = conversationId;

	if (JD.state.inflightOps[conversationId]) {
		showInflightGuard(conversationId);
		return false;
	}

	clearRunFailure(conversationId);

	beginAuthoritativeOp(conversationId, true);
	onDispatch?.();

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
			armHoldExpiry(conversationId);
			const errMsg = await extractErrorMessage(response);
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
						// before relaying it (persist_chat_unit0), so this
						// echoed node marks the text durable.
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

		await persistViewIfViewed(data.conversation_id);
		await syncConversation(data.conversation_id);

		// The sync above renders the authoritative tree, and clearMessages
		// wipes any persist-failure bubble a failing PUT /view appended
		// moments earlier. The record stays viewed:true (no sidebar status),
		// so re-emit the bubble while this conversation is still open.
		if (convIdInput.value === adoptedId) rerenderRunFailure(adoptedId);

		return true;
	} catch (err) {
		if (err instanceof RunStoppedError) {
			if (convIdInput.value === adoptedId) {
				// Sync before persisting: the GET adopts the authoritative
				// dense bvcv map and marks the run's rows seen, so the
				// following PUT carries a complete map (200, just_seen=[]).
				// Persist-first would send the stale JD.state.bvcv, missing
				// the run's U node, and the backend 400s it, leaving the
				// run's rows unseen.
				await syncConversation(adoptedId);
				await persistViewIfViewed(adoptedId);
				showHint(
					"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
				);
			}
			return false;
		}
		const errorConvId =
			(err instanceof RunFailedError && err.conversationId) || conversationId;
		if (errorConvId !== conversationId && convIdInput.value === adoptedId) {
			convIdInput.value = errorConvId;
			const modelIdInput = /** @type {HTMLInputElement | null} */ (
				document.getElementById("current-model-id")
			);
			if (modelIdInput) modelIdInput.value = modelSelect?.value ?? "";
			if (headerInfo)
				headerInfo.innerText = `Conversation: ${errorConvId.slice(0, 8)}`;
			JD.state.pendingConversationKind = undefined;
			removeInProgressEllipsis();
			window.fetchConversations();
			// Sync before persisting, same rationale as the RunStoppedError
			// catch above: the GET heals JD.state.bvcv so the PUT validates.
			await syncConversation(errorConvId);
			await persistViewIfViewed(errorConvId);
		} else if (
			err instanceof RunFailedError &&
			convIdInput.value === adoptedId &&
			errorConvId
		) {
			// Failed generation on the viewed existing conversation: the
			// run's committed units can turn a childless U node into a
			// branching point, so the local JD.state.bvcv may be missing
			// entries. Sync before persisting, same rationale as the
			// RunStoppedError catch above: the GET heals JD.state.bvcv so
			// the PUT validates.
			await syncConversation(errorConvId);
			await persistViewIfViewed(errorConvId);
		}
		showRunFailure(errorConvId, runFailureText(err));
		console.error("sendMessage failed:", err);
		return false;
	} finally {
		delete JD.state.inflightOps[adoptedId];
		delete JD.state.inflightGenerations[adoptedId];
		delete JD.state.activeGenerationRun[adoptedId];
		clearInflightGuard(adoptedId);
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
