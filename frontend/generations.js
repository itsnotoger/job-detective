/// <reference path="./global.d.ts" />

const GENERATIONS_POLL_MS = 2000;

/** @type {number | null} the generations poll interval handle */
let generationsPollTimer = null;

/**
 * In-flight guard: true while a tick's pollOnce is still running. A tick
 * that fires mid-poll skips rather than overlapping it (serialization).
 */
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
 * Record the in-progress generation's run identity for a conversation.
 * First-learned wins: a no-op (does not overwrite) when the conversation
 * already has a run id — adoption is the first run id learned.
 * @param {string} conversationId
 * @param {string} runId
 */
function setActiveGenerationRun(conversationId, runId) {
	if (!JD.state.activeGenerationRun[conversationId]) {
		JD.state.activeGenerationRun[conversationId] = { runId };
	}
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

async function pollOnce() {
	let response;
	try {
		response = await jdFetch(window.api("/generations"));
	} catch (err) {
		// Silent count: the browser already logged the stackable
		// `GET <url> net::ERR_*` line at the fetch site; our line would break
		// its stack. The recovery line (recordRequestSuccess) carries the count.
		recordRequestFailure("GET /generations", "network error", err, true);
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
		return;
	}
	let data;
	try {
		data = await response.json();
	} catch (err) {
		recordRequestFailure("GET /generations", "non-JSON response", err, false);
		return;
	}
	recordRequestSuccess("GET /generations");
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
	// The anchor map is wholesale-replaced like activeGenerations: a
	// conversation that drops off the poll loses its anchor on the same pass
	// (strict identity - a missing anchor means no ellipsis, no shape
	// fallback).
	JD.state.activeGenerationAnchor = newAnchorMap;
	// The poll detects every start/stop (that is what `changed` means); it
	// re-renders the sidebar only when the active-generation set actually
	// changed (plan 0156, increment 1: no DOM churn on an unchanged tick).
	if (changed) window.renderConversationList();
	setSendEnabled(JD.state.models.length > 0);
	if (changed) window.fetchConversations();
}

/**
 * One tick of the generations poll: pollOnce, serialized by the in-flight
 * guard — a tick that fires while the previous poll is still running skips.
 */
async function pollTick() {
	if (generationsPollInFlight) return;
	generationsPollInFlight = true;
	try {
		await pollOnce();
	} finally {
		generationsPollInFlight = false;
	}
}

/**
 * Start the generations poll loop (idempotent — a second call is a no-op).
 * setInterval, not a self-perpetuating re-arming setTimeout: the interval
 * captures its async stack once at creation, so every tick runs in an
 * identical constant-depth context — identical stack traces (Chrome's
 * "Group similar messages" can stack the net::ERR lines) and no per-cycle
 * async-stack chain accumulation.
 */
function pollGenerations() {
	if (generationsPollTimer !== null) return;
	generationsPollTimer = setInterval(pollTick, GENERATIONS_POLL_MS);
}

async function discoverActiveGenerations() {
	await pollOnce();
	const openId = openConversationId();
	if (openId && JD.state.activeGenerations[openId] !== undefined) {
		// Sync to read the watermark, then attach (the attach protocol's sync
		// step). Skipped when this session already owns the generation.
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
 * The generation the attached stream belongs to just ended (a terminal line
 * — `stopped` / `error` / the type-less final — or the stream closed without
 * one). Reconcile: a final authoritative sync (types/conversation.d.ts
 * syncConversation) iff the conversation is still open, then drop it from
 * the server-active set and the run identity (state.js), refresh the button
 * + sidebar, and refetch the list iff it's now closed.
 * @param {string} conversationId
 * @param {JDActiveStream} stream
 */
async function onGenerationTerminal(conversationId, stream) {
	clearActiveStreamIf(stream);
	if (isOpenConv(conversationId)) {
		// State-only terminal — persist the user's CURRENT navigation before the
		// sync so a re-pointed stored view can't yank the viewport back to the
		// generating branch (covers the attached-stream terminals that bypass the
		// op-level paths).
		await window.persistViewNow(conversationId);
		await syncConversation(conversationId);
	}
	// The session bits (inflightGenerations / inflightOps) and the guard bubble
	// are NOT cleared here — the sole-deleter / ops-bit-lifetime discipline
	// lives in state.js (inflightGenerations, guardBubbleFor).
	// The generation is OVER (the server dropped it on exit) — drop it from the
	// server-active set NOW: the terminal's authoritative delete, so the button
	// reverts immediately instead of on the next poll tick (state.js
	// activeGenerations).
	delete JD.state.activeGenerations[conversationId];
	// Clear the run identity — the generation terminal is the reload-resume
	// deleter (state.js activeGenerationRun).
	delete JD.state.activeGenerationRun[conversationId];
	setSendEnabled(JD.state.models.length > 0);
	window.renderConversationList();
	window.refetchConversationsIfClosed(conversationId);
	if (isOpenConv(conversationId)) removeInProgressEllipsis();
}

/**
 * Attach to an in-flight generation's relay stream. `watermark` is the
 * caller's sync's `active_generation_seq` (every unit with `seq <= watermark`
 * is already in the snapshot); a 409 (the generation ended between discovery
 * and attach) is a STATE, not an error. The full line protocol lives in
 * types/generations.d.ts (attachStream).
 * @param {string} conversationId
 * @param {number} watermark — the sync's `active_generation_seq` (0 when null).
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
		// 409 — the generation ended between discovery and attach: a STATE, not an
		// error (types/generations.d.ts).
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
					await onGenerationTerminal(conversationId, stream);
					// The error bubble and the stopped hint are both appended AFTER
					// onGenerationTerminal's re-sync re-render (a stray data-msg-id="" bubble
					// must outlive the re-render), each only for its own line type: the
					// type-less final is already the committed message. The error is recorded
					// for ANY conversation (the sidebar is keyed by conversationId); the
					// stopped hint is open-conversation only.
					if (line.type === "error" && line.error) {
						showRunFailure(conversationId, `Generation error:\n${line.error}`);
					}
					if (line.type === "stopped" && isOpenConv(conversationId)) {
						// Hint (plan 0147): an explicit non-failure ending.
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

				// `message`: apply iff `seq > watermark`; same-id in-place updates
				// (provisional→promoted re-commit) must OVERWRITE the known row, not be
				// dropped — the id is stable across promotion (state.js activeGenerationRun).
				if (line.type === "message") {
					const row = line.message;
					if (typeof line.seq === "number" && line.seq > seqWatermark) {
						seqWatermark = line.seq;
						if (row && typeof row.id === "string") {
							// Reload-resume re-seed of the run identity (state.js activeGenerationRun).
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

				// `status`: the provider-activity signal (types/generations.d.ts); the "…"
				// is re-derived by the render-derived gate (types/tree.d.ts
				// reapplyInProgressEllipsis) — never appended blindly.
				if (line.type === "status") {
					if (typeof line.seq === "number" && line.seq > seqWatermark) {
						seqWatermark = line.seq;
					}
					// A node-carrying status line is a BRANCH run's provisional node (state.js
					// activeGenerationRun) — seed the run identity before the gate re-derives.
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
		// 409 — no active generation: a client-side race (a stale poll), surfaced
		// and re-synced, not swallowed.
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
	// Stopped: the server dropped the generation — drop it from the
	// server-active set NOW (the button reverts immediately; state.js
	// activeGenerations); the attached stream, if any, reconciles from the
	// terminal `stopped` line.
	delete JD.state.activeGenerations[conversationId];
	setSendEnabled(JD.state.models.length > 0);
	window.renderConversationList();
	window.refetchConversationsIfClosed(conversationId);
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
