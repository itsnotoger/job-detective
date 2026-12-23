/// <reference path="./global.d.ts" />

const GENERATIONS_POLL_MS = 2000;

/** @type {number | null} the generations poll interval handle */
let generationsPollTimer = null;

let generationsPollInFlight = false;

/**
 * @returns {string | null}
 */
function openConversationId() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	return convIdInput?.value ? convIdInput.value : null;
}

/**
 * @param {string} conversationId
 * @returns {boolean}
 */
function isOpenConv(conversationId) {
	const openId = openConversationId();
	return openId !== null && openId === conversationId;
}

/**
 * @param {string} conversationId
 * @returns {boolean}
 */
function isConversationGenerating(conversationId) {
	return (
		JD.state.activeGenerations[conversationId] !== undefined ||
		JD.state.inflightGenerations[conversationId] === true
	);
}

/**
 * @param {string} conversationId
 * @param {string} runId
 */
function setActiveGenerationRun(conversationId, runId) {
	JD.state.activeGenerationRun[conversationId] = { runId };
}

/**
 * @returns {boolean}
 */
function isOpenConversationGenerating() {
	const openId = openConversationId();
	return openId !== null && isConversationGenerating(openId);
}

/**
 * @param {Record<string, boolean>} oldSet
 * @param {Record<string, boolean>} newSet
 * @returns {boolean}
 */
function activeSetChanged(oldSet, newSet) {
	const oldKeys = Object.keys(oldSet);
	const newKeys = Object.keys(newSet);
	if (oldKeys.length !== newKeys.length) return true;
	const newKeySet = /** @type {Set<string>} */ (new Set(newKeys));
	return oldKeys.some((k) => !newKeySet.has(k));
}

/** @type {boolean} */
let pollChipErrShown = false;

/** @type {number} */
let pollChipWriteSeq = 0;

/** @param {string} detail */
function notePollChipFailure(detail) {
	pollChipErrShown = true;
	pollChipWriteSeq++;
	window.setConnectivity("err", detail, detail);
}

async function notePollChipRecovery() {
	if (!pollChipErrShown) return;
	pollChipErrShown = false;
	const seqAtStart = pollChipWriteSeq;
	let detail;
	try {
		const response = await jdFetch(window.api("/"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response).catch(
				() => `HTTP ${response.status}`,
			);
			detail = `HTTP ${response.status}: ${errMsg}`;
		} else {
			const data = await response.json();
			if (
				data &&
				typeof data === "object" &&
				/** @type {{ status?: unknown, provider?: unknown }} */ (data)
					.status === "ok" &&
				typeof (/** @type {{ provider?: unknown }} */ (data).provider) ===
					"string"
			) {
				detail = `Connected (${/** @type {{ provider: string }} */ (data).provider})`;
				if (pollChipWriteSeq !== seqAtStart) return;
				window.setConnectivity("ok", detail, JSON.stringify(data));
				return;
			}
			detail = `backend unhealthy: ${JSON.stringify(data)}`;
		}
	} catch (err) {
		detail = err instanceof Error ? err.message : String(err);
	}
	if (pollChipWriteSeq !== seqAtStart) return;
	window.setConnectivity(
		"ok",
		`Connected (provider unknown: ${detail})`,
		detail,
	);
}

async function pollOnce() {
	let response;
	try {
		response = await jdFetch(window.api("/generations"));
	} catch (err) {
		recordRequestFailure("GET /generations", "network error", err, true);
		notePollChipFailure(
			`backend unreachable (${err instanceof Error ? err.message : String(err)})`,
		);
		return;
	}
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response).catch(
			() => `HTTP ${response.status}`,
		);
		recordRequestFailure(
			"GET /generations",
			`HTTP ${response.status}`,
			errMsg,
			false,
		);
		notePollChipFailure(
			`backend unreachable (HTTP ${response.status}: ${errMsg})`,
		);
		return;
	}
	let data;
	try {
		data = await response.json();
	} catch (err) {
		recordRequestFailure("GET /generations", "non-JSON response", err, false);
		notePollChipFailure(
			`backend sent a non-JSON response (${err instanceof Error ? err.message : String(err)})`,
		);
		return;
	}
	recordRequestSuccess("GET /generations");
	notePollChipRecovery();
	const items =
		data && Array.isArray(data.generations)
			? /** @type {Array<{conversation_id: string, seq: number, anchor_node: string}>} */ (
					data.generations
				)
			: [];
	const newSet = /** @type {Record<string, boolean>} */ ({});
	const newAnchorMap = /** @type {Record<string, string>} */ ({});
	for (const g of items) {
		if (g && typeof g.conversation_id === "string") {
			newSet[g.conversation_id] = true;
			if (typeof g.anchor_node === "string") {
				newAnchorMap[g.conversation_id] = g.anchor_node;
			}
		}
	}
	const changed = activeSetChanged(JD.state.activeGenerations, newSet);
	JD.state.activeGenerations = newSet;
	JD.state.activeGenerationAnchor = newAnchorMap;
	if (changed) window.renderConversationList();
	setSendEnabled(JD.state.models.length > 0);
	if (changed) window.fetchConversations();
}

async function pollTick() {
	if (generationsPollInFlight) return;
	generationsPollInFlight = true;
	try {
		await pollOnce();
	} finally {
		generationsPollInFlight = false;
	}
}

// setInterval, not a self-arming setTimeout chain: each tick is an independent timer task, so DevTools' async stack does not grow across ticks.
function pollGenerations() {
	if (generationsPollTimer !== null) return;
	generationsPollTimer = setInterval(pollTick, GENERATIONS_POLL_MS);
}

async function discoverActiveGenerations() {
	await pollOnce();
	const openId = openConversationId();
	if (openId && JD.state.activeGenerations[openId] !== undefined) {
		const syncResult = await syncConversation(openId);
		if (
			syncResult &&
			syncResult.active_generation_seq != null &&
			JD.state.inflightGenerations[openId] !== true
		) {
			attachStream(openId, syncResult.active_generation_seq);
		}
	}
	pollGenerations();
}

/**
 * @param {unknown} err
 * @returns {boolean}
 */
function isAbortError(err) {
	return (
		err !== null &&
		typeof err === "object" &&
		/** @type {{name?: string}} */ (err).name === "AbortError"
	);
}

function detachActiveStream() {
	const stream = JD.state.activeStream;
	if (stream) {
		stream.controller.abort();
		JD.state.activeStream = null;
	}
}

/**
 * @param {JDActiveStream} stream
 */
function clearActiveStreamIf(stream) {
	if (JD.state.activeStream === stream) {
		JD.state.activeStream = null;
	}
}

/**
 * @param {string} conversationId
 * @param {JDActiveStream} stream
 */
async function onGenerationTerminal(conversationId, stream) {
	clearActiveStreamIf(stream);
	if (isOpenConv(conversationId)) {
		await window.persistViewNow(conversationId);
		await syncConversation(conversationId);
		if (isOpenConv(conversationId)) rerenderRunFailure(conversationId);
	}
	delete JD.state.activeGenerations[conversationId];
	delete JD.state.activeGenerationRun[conversationId];
	setSendEnabled(JD.state.models.length > 0);
	window.renderConversationList();
	window.refetchConversationsIfClosed(conversationId);
	if (isOpenConv(conversationId)) removeInProgressEllipsis();
}

/**
 * @param {string} conversationId
 * @param {number} watermark
 */
async function attachStream(conversationId, watermark) {
	let seqWatermark = typeof watermark === "number" ? watermark : 0;
	const stream = /** @type {JDActiveStream} */ ({
		conversationId,
		controller: new AbortController(),
	});
	JD.state.activeStream = stream;

	let response;
	try {
		response = await jdFetch(
			window.api(`/conversations/${conversationId}/stream`),
			{ signal: stream.controller.signal },
			{ streaming: true },
		);
	} catch (err) {
		if (isAbortError(err)) {
			clearActiveStreamIf(stream);
			return;
		}
		showRunFailure(
			conversationId,
			`Failed to attach to the generation stream for ${conversationId}:\n${err instanceof Error ? err.message : String(err)}`,
		);
		clearActiveStreamIf(stream);
		window.renderConversationList();
		return;
	}

	if (response.status === 409) {
		clearActiveStreamIf(stream);
		if (isOpenConv(conversationId)) {
			await syncConversation(conversationId);
		}
		delete JD.state.activeGenerations[conversationId];
		setSendEnabled(JD.state.models.length > 0);
		window.renderConversationList();
		return;
	}

	if (!response.ok || !response.body) {
		const errMsg = await extractErrorMessage(response).catch(
			() => `HTTP ${response.status}`,
		);
		showRunFailure(
			conversationId,
			`Failed to attach to the generation stream (HTTP ${response.status}):\n${errMsg}`,
		);
		clearActiveStreamIf(stream);
		return;
	}

	const reader = response.body.getReader();
	const decoder = new TextDecoder();
	let buffer = "";
	try {
		while (true) {
			const { done, value } = await reader.read();
			if (done) break;
			buffer += decoder.decode(value, { stream: true });
			while (true) {
				const nl = buffer.indexOf("\n");
				if (nl < 0) break;
				const lineStr = buffer.slice(0, nl).trim();
				buffer = buffer.slice(nl + 1);
				if (!lineStr) continue;
				let line;
				try {
					line = /** @type {JDGenerationStreamLine} */ (JSON.parse(lineStr));
				} catch {
					showRunFailure(
						conversationId,
						`Malformed generation stream line (dropped):\n${lineStr}`,
					);
					continue;
				}

				if (
					line.type === "stopped" ||
					line.type === "error" ||
					line.type === undefined
				) {
					if (line.type === undefined || line.type === "stopped") {
						clearRunFailureOnSuccess(conversationId);
					}
					await onGenerationTerminal(conversationId, stream);
					if (line.type === "error" && line.error) {
						showRunFailure(conversationId, `Generation error:\n${line.error}`);
					}
					if (line.type === "stopped" && isOpenConv(conversationId)) {
						showHint(
							"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
						);
					}
					return;
				}

				if (line.type === "lagged") {
					const resync = await syncConversation(conversationId);
					if (resync && resync.active_generation_seq != null) {
						seqWatermark = resync.active_generation_seq;
					} else {
						await onGenerationTerminal(conversationId, stream);
						return;
					}
					continue;
				}

				if (line.type === "message") {
					const row = line.message;
					if (typeof line.seq === "number" && line.seq > seqWatermark) {
						seqWatermark = line.seq;
						if (row && typeof row.id === "string") {
							if (row.run_id) {
								setActiveGenerationRun(conversationId, row.run_id);
							}
							if (isOpenConv(conversationId)) {
								window.placeRelayedRow(row);
							}
						}
					}
					continue;
				}

				if (line.type === "status") {
					if (typeof line.seq === "number" && line.seq > seqWatermark) {
						seqWatermark = line.seq;
					}
					if (line.node?.run_id) {
						setActiveGenerationRun(conversationId, line.node.run_id);
					}
					reapplyInProgressEllipsis();
					continue;
				}

				showRunFailure(
					conversationId,
					`Unknown generation stream line type (dropped):\n${lineStr}`,
				);
			}
		}
		await onGenerationTerminal(conversationId, stream);
	} catch (err) {
		if (isAbortError(err)) {
			clearActiveStreamIf(stream);
			return;
		}
		showRunFailure(
			conversationId,
			`Generation stream read failed:\n${err instanceof Error ? err.message : String(err)}`,
		);
		clearActiveStreamIf(stream);
		setSendEnabled(JD.state.models.length > 0);
		window.renderConversationList();
	}
}

/**
 * @param {string} conversationId
 */
async function stopGeneration(conversationId) {
	let response;
	try {
		response = await jdFetch(
			window.api(`/conversations/${conversationId}/stop`),
			{ method: "POST" },
		);
	} catch (err) {
		showTransientError(
			`Failed to stop the generation:\n${err instanceof Error ? err.message : String(err)}`,
		);
		return;
	}
	if (response.status === 409) {
		const errMsg = await extractErrorMessage(response).catch(
			() => `HTTP ${response.status}`,
		);
		showTransientError(`Stop: ${errMsg}`);
		if (isOpenConv(conversationId)) {
			await syncConversation(conversationId);
		}
		setSendEnabled(JD.state.models.length > 0);
		window.renderConversationList();
		return;
	}
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response).catch(
			() => `HTTP ${response.status}`,
		);
		showTransientError(
			`Failed to stop the generation (HTTP ${response.status}):\n${errMsg}`,
		);
		return;
	}
	delete JD.state.activeGenerations[conversationId];
	// Stop is the authoritative end signal: clear the session bits the owning op's finally would clear on stream termination, so the sidebar indicator resolves immediately even if the stream lags; the op's finally re-deletes are no-ops.
	delete JD.state.inflightGenerations[conversationId];
	delete JD.state.activeGenerationRun[conversationId];
	clearRunFailureOnSuccess(conversationId);
	setSendEnabled(JD.state.models.length > 0);
	window.renderConversationList();
	window.refetchConversationsIfClosed(conversationId);
	if (isOpenConv(conversationId)) removeInProgressEllipsis();
}

window.discoverActiveGenerations = discoverActiveGenerations;
window.pollOnce = pollOnce;
window.pollGenerations = pollGenerations;
window.attachStream = attachStream;
window.stopGeneration = stopGeneration;
window.detachActiveStream = detachActiveStream;
window.openConversationId = openConversationId;
window.isConversationGenerating = isConversationGenerating;
window.isOpenConversationGenerating = isOpenConversationGenerating;
window.setActiveGenerationRun = setActiveGenerationRun;
