/// <reference path="./global.d.ts" />
/**
 * Generation lifecycle (plan 0111 Inc 4, D5/D6/D7): the server-driven
 * per-conversation generation status. Three concerns, all owned here:
 *
 * 1. The sidebar's STATUS poll (`GET /generations`) — the coarse,
 *    latency-tolerant source for the per-row spinners + the Send→Stop morph.
 *    It is the SERVER's active set (it survives reloads; the client's
 *    `inflightGenerations` only covers this session's GENERATION ops — plan
 *    0126 split the non-generation write ops off to `inflightOps`), so the
 *    two are OR-ed where they meet (a spinner is immediate on send AND
 *    survives a reload).
 *
 * 2. The view-ATTACHED relay stream (`GET /conversations/:id/stream`) — a
 *    single `activeStream` slot that FOLLOWS THE VIEWPORT: opening an
 *    in-flight conversation attaches it, navigating away drops it (no
 *    dangling readers). The attach protocol is sync (watermark) → attach →
 *    apply a line only if `seq > watermark` AND its id is unknown (id-dedup —
 *    overlap is expected and harmless); a `lagged` line re-syncs (fresh
 *    snapshot + watermark) and CONTINUES on the same receiver (never
 *    re-attach).
 *
 * 3. The explicit STOP (`POST /conversations/:id/stop`) — the morphed Send
 *    button (the open conversation) and the sidebar's per-row stop button
 *    (non-open active conversations) both call this.
 *
 * CONTENT never flows over the poll (D7): the poll drives status only; the
 * content is delivered by the attached stream (the open conversation) or by
 * the authoritative sync.
 */

// The poll interval (plan 0111 Inc 4: "a few seconds"). A local-first tool
// whose backend is always up — a tiny `GET /generations` every 2s is the
// server-driven status source (D7); content is never polled.
const GENERATIONS_POLL_MS = 2000;

/** @type {number | null} the re-arming poll timer handle */
let generationsPollTimer = null;

/**
 * The id of the currently open conversation (the #current-conversation-id
 * input), or null when none / the input is absent.
 * @returns {string | null}
 */
function openConversationId() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	return convIdInput?.value ? convIdInput.value : null;
}

/**
 * True iff `conversationId` is the currently open conversation.
 * @param {string} conversationId
 * @returns {boolean}
 */
function isOpenConv(conversationId) {
	const openId = openConversationId();
	return openId !== null && openId === conversationId;
}

/**
 * True iff the conversation has a GENERATION in flight — the SERVER's active
 * set (survives reloads) OR this session's generation-ops bit (immediate on
 * send / continue / branch, before the next poll catches up). Plan
 * 0126 narrowed the session disjunct to generation-starting ops: the split
 * inflightOps bit covers the non-generation write ops (edit / delete), which
 * no longer make a conversation "generating" (no phantom Stop morph, no
 * ghost ellipsis). This is the single source for the per-row spinner, the
 * Send→Stop morph, the sidebar stop button, and the in-pane ellipsis gate,
 * so the four never disagree.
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
 * Plan 0131 (DD1): record the in-progress generation's run identity — the
 * runId the ellipsis gate discriminates on (WHICH run is generating, not
 * just whether the conversation is). First-learned wins: once set it stays
 * for the generation's life (the runId is stable across promotion — the
 * backend reuses the node id at persist_head). Setters: the op's adoption
 * sites (branch: adoptBranchNode — the provisional node carries the run id;
 * chat / continue: the first relayed row carrying a run id) and the
 * attach-replay (reload-resume — the ring's message / node-carrying status
 * lines re-seed it). Deleters (plan 0113 R1 discipline): the generation
 * terminal (onGenerationTerminal — the reload-resume path) and the owning
 * op's finally (the in-session path); the poll never touches it.
 * @param {string} conversationId
 * @param {string} runId
 */
function setActiveGenerationRun(conversationId, runId) {
	if (!JD.state.activeGenerationRun[conversationId]) {
		JD.state.activeGenerationRun[conversationId] = { runId };
	}
}

/**
 * True iff the OPEN conversation has a generation in flight (drives the
 * Send→Stop morph).
 * @returns {boolean}
 */
function isOpenConversationGenerating() {
	const openId = openConversationId();
	return openId !== null && isConversationGenerating(openId);
}

/**
 * Order-insensitive change check between two conversation-id sets (the active
 * set). Compares the SET of keys, not the seqs — seq advances on every relay
 * unit and would over-trigger the conversation-list refetch.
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

/**
 * One poll iteration: fetch `GET /generations`, replace the active set
 * wholesale, re-render the sidebar (spinners + stop buttons) and re-evaluate
 * the Send button, and — iff the active SET changed (a conversation started
 * or finished) — refetch `GET /conversations` so the list gets fresh
 * dots/ordering. A transient failure is logged (and retried on the next tick)
 * — a status poll must never spam the user with an error bubble.
 */
async function pollOnce() {
	let response;
	try {
		response = await fetch(window.api("/generations"));
	} catch (err) {
		console.error("GET /generations poll failed:", err);
		return;
	}
	if (!response.ok) {
		const errMsg = await extractErrorMessage(response).catch(
			() => `HTTP ${response.status}`,
		);
		console.error(`GET /generations failed (HTTP ${response.status}):`, errMsg);
		return;
	}
	let data;
	try {
		data = await response.json();
	} catch (err) {
		console.error("GET /generations returned a non-JSON body:", err);
		return;
	}
	const items =
		data && Array.isArray(data.generations)
			? /** @type {Array<{conversation_id: string, seq: number}>} */ (
					data.generations
				)
			: [];
	const newSet = /** @type {Record<string, boolean>} */ ({});
	for (const g of items) {
		if (g && typeof g.conversation_id === "string") {
			newSet[g.conversation_id] = true;
		}
	}
	const changed = activeSetChanged(JD.state.activeGenerations, newSet);
	// Wholesale-replace the active set (no partial merge).
	JD.state.activeGenerations = newSet;
	window.renderConversationList();
	setSendEnabled(JD.state.models.length > 0);
	if (changed) window.fetchConversations();
}

/**
 * Re-arm the continuous status poll (D7: the sidebar's status is a poll). It
 * runs every tick regardless of whether anything is active — a local-first
 * tool with an always-up backend, and a tiny `GET /generations` is the
 * robust, hook-free way to keep the spinners fresh and catch a generation
 * finishing (starting the poll on demand would race background starts).
 */
function pollGenerations() {
	if (generationsPollTimer !== null) clearTimeout(generationsPollTimer);
	generationsPollTimer = setTimeout(async () => {
		generationsPollTimer = null;
		await pollOnce();
		pollGenerations();
	}, GENERATIONS_POLL_MS);
}

/**
 * Boot discovery (plan 0111 Inc 4): the first `GET /generations` (spinners
 * for every active conversation) and the start of the continuous poll. If a
 * conversation is open AND active, attach its stream (future-proofing for a
 * restored open conversation; at a cold boot no conversation is open, so this
 * is a no-op — opening one later attaches it via showConversation).
 */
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
 * True for an abort (navigation dropped the stream) — distinguishable from a
 * network/read error (which must surface).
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

/**
 * Drop the current view-attached stream (navigation away, or a fresh
 * attach replacing it). Aborting the fetch releases the reader (no dangling
 * reader); the generation CONTINUES server-side (D6) — a later re-attach
 * catches up via the replay ring.
 */
function detachActiveStream() {
	const stream = JD.state.activeStream;
	if (stream) {
		stream.controller.abort();
		JD.state.activeStream = null;
	}
}

/**
 * Clear the activeStream slot iff `stream` is still the current one (a newer
 * attach may have replaced it — never clear a replacement).
 * @param {JDActiveStream} stream
 */
function clearActiveStreamIf(stream) {
	if (JD.state.activeStream === stream) {
		JD.state.activeStream = null;
	}
}

/**
 * The generation the attached stream belongs to just ended (a terminal line —
 * `stopped` / `error` / the type-less final — or the stream closed without
 * one). Reconcile: a final authoritative sync (wholesale-replaces bvcv +
 * messageById, re-renders, and wipes the in-progress ellipsis) iff the
 * conversation is still open, then the generation-finally housekeeping
 * (clear the in-flight bit if this session set it, clear the guard bubble,
 * refresh the button + sidebar, and refetch the list iff it's now closed —
 * the open one's entry was patched by the final sync's response).
 * @param {string} conversationId
 * @param {JDActiveStream} stream
 */
async function onGenerationTerminal(conversationId, stream) {
	clearActiveStreamIf(stream);
	if (isOpenConv(conversationId)) {
		// Plan 0123 Inc 3 (item C): state-only terminal — persist the user's
		// CURRENT navigation before the sync. This also covers attached-stream
		// terminals (reload-resume completion/stop) that bypass the op-level
		// paths, so a re-pointed stored view can't yank the viewport back to
		// the generating branch.
		await window.persistViewNow(conversationId);
		await syncConversation(conversationId);
	}
	// The session bits (inflightGenerations / inflightOps) and the guard
	// bubble are NOT cleared here (plan 0113 R1): the owning op's finally is
	// the SOLE deleter of its own bits — the bubble's lifetime is the ops
	// bit's lifetime (cleared where the ops bit is deleted) — and the
	// reload-resume case (this session didn't start the generation) never
	// set them in the first place.
	// The generation is OVER — the server cleared its registry entry on the
	// generation's exit (GenerationGuard Drop), so drop it from the
	// server-active set NOW: the morphed button reverts immediately instead
	// of waiting for the next 2s poll tick (plan 0111 Inc 4, D7). This
	// delete is the terminal's AUTHORITATIVE end signal — the poll
	// wholesale-replaces the set, and op finallys never delete it
	// (plan 0113 R1).
	delete JD.state.activeGenerations[conversationId];
	// Plan 0131 (DD1): the terminal is the generation's authoritative end
	// signal — clear the run identity here (the reload-resume path; the
	// in-session generation is cleared by the owning op's finally —
	// idempotent, disjoint paths).
	delete JD.state.activeGenerationRun[conversationId];
	setSendEnabled(JD.state.models.length > 0);
	window.renderConversationList();
	window.refetchConversationsIfClosed(conversationId);
	// The success path's syncConversation re-render already wiped the
	// in-progress "…" (clearMessages); this removes the stale one a mid-run
	// failure left behind (that path's sync is a no-op when the conversation
	// is no longer open). Per-viewport, so guard on the open conversation.
	if (isOpenConv(conversationId)) removeInProgressEllipsis();
}

/**
 * Attach to an in-flight generation's relay stream (plan 0111 Inc 4, D7). The
 * caller has ALREADY synced — `watermark` is that sync's `active_generation_seq`
 * (every unit with `seq <= watermark` is guaranteed in the snapshot). We
 * `GET /conversations/:id/stream` and apply a line only if `seq > watermark`
 * AND (for message lines) the id is unknown — id-dedup makes the expected
 * overlap (ring replay ∩ live) harmless. A `lagged` line (the ring trimmed
 * lines before this attach) re-syncs — fresh snapshot + new watermark — and
 * CONTINUES on the same receiver (never re-attach). Terminal (stopped /
 * error / the type-less final) or a stream that simply closes reconciles via
 * a final sync. A 409 (the generation ended between discovery and attach) is
 * a STATE, not an error: treat it as terminal (re-sync the open conversation).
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
		response = await fetch(
			window.api(`/conversations/${conversationId}/stream`),
			{ signal: stream.controller.signal },
		);
	} catch (err) {
		if (isAbortError(err)) {
			// Navigation dropped the stream — do nothing (the generation
			// continues server-side, D6).
			clearActiveStreamIf(stream);
			return;
		}
		appendError(
			`Failed to attach to the generation stream for ${conversationId}:\n${err instanceof Error ? err.message : String(err)}`,
		);
		clearActiveStreamIf(stream);
		window.renderConversationList();
		return;
	}

	if (response.status === 409) {
		// The generation ended between discovery and attach: a STATE, not an
		// error (plan 0111 Inc 4, D7) — no error bubble. Terminal handling:
		// drop the (never-established) stream, re-sync the open conversation
		// so the view catches up, and drop the conversation from the
		// server-active set (it's over — the button must revert NOW, not on
		// the next poll tick).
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
		appendError(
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
					// Never swallow a malformed line silently — surface it (the
					// stream is ours; a parse failure is a real bug).
					appendError(
						`Malformed generation stream line (dropped):\n${lineStr}`,
					);
					continue;
				}

				// Terminal lines: `stopped` (D5), `error` (mid-run failure),
				// or the type-less FINAL line (the full response JSON verbatim —
				// absence of `type` is the completion marker). Reconcile + drop.
				if (
					line.type === "stopped" ||
					line.type === "error" ||
					line.type === undefined
				) {
					if (line.type === "error" && line.error) {
						appendError(`Generation error:\n${line.error}`);
					}
					await onGenerationTerminal(conversationId, stream);
					// An explicit stop (plan 0111 Inc 4, D5): the SERVER-OWNED
					// (reload-resumed) generation ended at a resumable leaf —
					// the same neutral notice the owned-run catch paths show.
					// Appended AFTER onGenerationTerminal's re-sync re-render
					// (a stray data-msg-id="" bubble must outlive the
					// re-render), and only while this is still the open
					// conversation (D1 — the viewport may have moved during
					// the sync's await). NOT for the other terminals: the
					// type-less final is already rendered as the committed
					// message, and the error already bubbled above. No input
					// lifecycle here (the attached path never populates the
					// input).
					if (line.type === "stopped" && isOpenConv(conversationId)) {
						appendInfo(
							"Generation stopped — the run ended at a resumable leaf (Continue resumes it).",
						);
					}
					return;
				}

				// `lagged` (no seq): the ring trimmed lines we don't have.
				// Re-sync (fresh snapshot + new watermark) and CONTINUE on the
				// same receiver — never re-attach.
				if (line.type === "lagged") {
					const resync = await syncConversation(conversationId);
					if (resync && resync.active_generation_seq != null) {
						seqWatermark = resync.active_generation_seq;
					} else {
						// The re-sync aborted (navigation away) or the
						// conversation is now idle (active_generation_seq null —
						// the generation ended in the window): reconcile.
						await onGenerationTerminal(conversationId, stream);
						return;
					}
					continue;
				}

				// `message` (a committed run node): apply iff `seq > watermark`.
				// The monotonic watermark check ALONE bounds the ring-replay /
				// live overlap: any line with `seq > watermark` was relayed
				// after the sync snapshot and carries the node's newest
				// committed form — including same-id in-place updates (the
				// quiet-branch provisional→promoted re-commit), which must
				// OVERWRITE the known row, not be dropped. Bump the watermark
				// whenever we've seen a higher seq (monotonic), applied or not.
				if (line.type === "message") {
					const row = line.message;
					if (typeof line.seq === "number" && line.seq > seqWatermark) {
						seqWatermark = line.seq;
						if (row && typeof row.id === "string") {
							// Plan 0131 (DD1): the run identity — reload-resume
							// re-seed (the row carries the run's id; first-learned
							// wins). Per-conversation, NOT per-viewport: seed even
							// while another conversation is open.
							if (row.run_id) {
								setActiveGenerationRun(conversationId, row.run_id);
							}
							// D1: place only while THIS conversation is still the
							// open one (the stream follows the viewport; this is
							// the async-window safety net).
							if (isOpenConv(conversationId)) {
								window.placeRelayedRow(row);
							}
						}
					}
					continue;
				}

				// `status` (plan 0114 Inc 1, D2/D3; plan 0123 Inc 2 item 5):
				// the provider-activity signal — the provider call is in
				// flight / started (the dispatch has been pending ≥
				// PROMPT_START_HINT_MS without a response). NEVER terminal
				// (the generation may still be running). It is seq'd (stamped
				// by the backend's publish, in the replay ring), so bump the
				// watermark exactly like the `message` branch (LIVE here, or
				// REPLAYED on re-attach — the reconnection confirmation), and
				// show the in-pane "…" (the provider-confirmed-active,
				// no-content-yet case) — routed through the render-derived,
				// location-aware gate (plan 0123 Inc 6, X6) so a re-attach
				// replaying the provider-activity signal re-derives the
				// ellipsis from the current render + location instead of
				// appending blindly (the openConv/generating guard is
				// internal to the gate).
				if (line.type === "status") {
					if (typeof line.seq === "number" && line.seq > seqWatermark) {
						seqWatermark = line.seq;
					}
					// Plan 0131 (DD1): a node-carrying status line is a BRANCH
					// run's provisional node (the only shape that carries a
					// node) — the pre-first-row adoption on reload-resume: seed
					// the run identity before the gate re-derives below.
					if (line.node?.run_id) {
						setActiveGenerationRun(conversationId, line.node.run_id);
					}
					reapplyInProgressEllipsis();
					continue;
				}

				// Unknown line type — surface it (never swallow); do not treat
				// it as terminal (the generation may still be running).
				appendError(
					`Unknown generation stream line type (dropped):\n${lineStr}`,
				);
			}
		}
		// The stream closed without an explicit terminal line: the generation
		// ended (the last Sender dropped → the live receiver saw Closed).
		// Reconcile.
		await onGenerationTerminal(conversationId, stream);
	} catch (err) {
		if (isAbortError(err)) {
			// Navigation detached the stream — do nothing (the generation
			// continues server-side, D6).
			clearActiveStreamIf(stream);
			return;
		}
		appendError(
			`Generation stream read failed:\n${err instanceof Error ? err.message : String(err)}`,
		);
		clearActiveStreamIf(stream);
		setSendEnabled(JD.state.models.length > 0);
		window.renderConversationList();
	}
}

/**
 * Explicitly stop a conversation's generation (plan 0111 Inc 4, D5). Called by
 * the morphed Send button (the open conversation) and the sidebar's per-row
 * stop button (non-open active conversations). The server aborts the in-flight
 * LLM call, commits nothing of it, ends the run at its current leaf (a
 * resumable state), and emits a terminal `stopped` line on the attached stream
 * (the open conversation's stream reconciles from it). A 409 (no active
 * generation) is a client-side race (the poll was stale, or the generation
 * ended between the poll and the click) — surfaced, and the view re-synced,
 * not swallowed.
 * @param {string} conversationId
 */
async function stopGeneration(conversationId) {
	let response;
	try {
		response = await fetch(
			window.api(`/conversations/${conversationId}/stop`),
			{ method: "POST" },
		);
	} catch (err) {
		appendError(
			`Failed to stop the generation:\n${err instanceof Error ? err.message : String(err)}`,
		);
		return;
	}
	if (response.status === 409) {
		// No active generation — a race. Surface the raw detail, re-sync the
		// open conversation (the view catches up), and refresh the button +
		// sidebar (the poll corrects the active set on its next tick).
		const errMsg = await extractErrorMessage(response).catch(
			() => `HTTP ${response.status}`,
		);
		appendError(`Stop: ${errMsg}`);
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
		appendError(
			`Failed to stop the generation (HTTP ${response.status}):\n${errMsg}`,
		);
		return;
	}
	// Stopped. The open conversation's attached stream receives the terminal
	// `stopped` line (onGenerationTerminal reconciles it). A background
	// conversation has no attached stream — the poll catches its end and
	// refetches the list; refetch now (iff it's not the open one) for
	// responsiveness. The server cleared its registry entry on the stop, so
	// drop the conversation from the server-active set NOW — the morphed
	// button reverts immediately (plan 0111 Inc 4, D7). Refresh the button +
	// sidebar immediately.
	delete JD.state.activeGenerations[conversationId];
	setSendEnabled(JD.state.models.length > 0);
	window.renderConversationList();
	window.refetchConversationsIfClosed(conversationId);
}

window.discoverActiveGenerations = discoverActiveGenerations;
window.attachStream = attachStream;
window.stopGeneration = stopGeneration;
window.detachActiveStream = detachActiveStream;
window.openConversationId = openConversationId;
window.isConversationGenerating = isConversationGenerating;
window.isOpenConversationGenerating = isOpenConversationGenerating;
window.setActiveGenerationRun = setActiveGenerationRun;
