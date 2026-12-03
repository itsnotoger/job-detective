/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { CONVA, current } from "./error_guard_harness.js";

/**
 * error_guard_helpers.js — the shared helpers for the error-guard test family
 * (plans 0147/0150; extracted from the former u11_error_guard_test.js).
 *
 * These operate on the harness state of the most recent setup() (the `current`
 * live binding from error_guard_harness.js) and on the globals setup() installs
 * (window / document / JD). A consuming test file does `const st = await setup();`
 * at its top and then imports the helpers it needs. The state-referencing
 * helpers read `current` (=== the st of the most recent setup() in this worker),
 * so they always target the active harness. `w` is the untyped accessor for the
 * plan-0147 meaning-class API (see its doc below).
 *
 * Not a test file (no `_test` suffix) — Deno's collector ignores it; it is
 * imported by the four concern test files. Run via those: `deno task --cwd
 * frontend validate`.
 */

// --- State access ----------------------------------------------------------------

/**
 * The active harness state (the st the most recent setup() produced in this
 * worker). A live read of the current binding from the harness module; throws
 * if setup() has not yet been called (a helper must never run before setup).
 */
function requireSt() {
	const s = current;
	if (!s) throw new Error("harness: setup() has not been called");
	return s;
}

/**
 * The UNTYPED accessor for the NEW meaning-class API (plan 0147). The new
 * names (showRunFailure, showTransientError, showHint, clearRunFailure,
 * clearTransientSurfaces, rerenderRunFailure, registerTransientSurface) are
 * not yet in types/notices.d.ts (agent 2's file), so referencing them through
 * the typed `window` would hit a TYPECHECK wall before the tests could fail on
 * their genuine assertions. Routing through an `any` accessor keeps the red
 * phase lint/typecheck-clean: the new facets fail on a real TypeError (an
 * undefined name) or a genuine assertion — never a compile error.
 *
 * `globalThis` (which === `window` once setup() has run) is used rather than
 * `window` so this module is safe to import before any setup() has run —
 * `window` may not exist yet at module-load time, but `globalThis` always does.
 */
export const w = /** @type {any} */ (globalThis);

// --- The helpers -----------------------------------------------------------------

/**
 * The committed U-node row the POST / stub streamed for the most recent send
 * (null before any send) — see the harness stub for the `u_${convId}_${seq}` id
 * scheme.
 * @returns {JDWireMessage | null}
 */
export function lastSendUWireRow() {
	const s = requireSt();
	return s.lastSendUWire;
}

/**
 * Set the open conversation (the #current-conversation-id input the guard and
 * the render-on-open path read). "" = none open.
 * @param {string} value
 */
export function setOpenConversation(value) {
	const input = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	if (!input) throw new Error("precondition: #current-conversation-id missing");
	input.value = value;
}

/**
 * @param {string} needle
 * @returns {boolean} whether any stray (data-msg-id="") bubble in #messages
 * contains the needle text.
 */
export function bubbleContains(needle) {
	const bubbles = [...document.querySelectorAll('#messages [data-msg-id=""]')];
	return bubbles.some((el) => el.textContent.includes(needle));
}

/**
 * The sidebar row's status span for a conversation (throws if the row is
 * missing — the conversation list must have rendered).
 * @param {string} convId
 * @returns {HTMLElement}
 */
export function statusOf(convId) {
	const li = /** @type {HTMLElement | null} */ (
		document.querySelector(`li[data-conv-id="${convId}"]`)
	);
	if (!li) throw new Error(`precondition: no sidebar row for ${convId}`);
	const status = /** @type {HTMLElement | null} */ (
		li.querySelector(".conv-status")
	);
	if (!status) {
		throw new Error(`precondition: no .conv-status in row for ${convId}`);
	}
	return status;
}

/**
 * @param {string} convId
 * @returns {boolean} whether the sidebar row carries the conv-status-error class.
 */
export function hasErrorStatus(convId) {
	return statusOf(convId).classList.contains("conv-status-error");
}

/**
 * Assert the live-only record for convId is exactly { text, viewed } (throws
 * on any mismatch, including the record being absent).
 * @param {string} convId
 * @param {string} text
 * @param {boolean} viewed
 */
export function expectRecord(convId, text, viewed) {
	const rec = JD.state.conversationErrors[convId];
	if (!rec || rec.text !== text || rec.viewed !== viewed) {
		throw new Error(
			`FAIL: record for ${convId} mismatch (got ${JSON.stringify(rec)}, want ${JSON.stringify({ text, viewed })})`,
		);
	}
}

/** Assert there is no live-only record for convId. @param {string} convId */
export function expectNoRecord(convId) {
	if (JD.state.conversationErrors[convId] !== undefined) {
		throw new Error(
			`FAIL: record for ${convId} should be absent (got ${JSON.stringify(JD.state.conversationErrors[convId])})`,
		);
	}
}

/**
 * Assert the live-only record for convId exists, its text contains the
 * needle, and its viewed flag matches (throws on any mismatch, including the
 * record being absent).
 * @param {string} convId
 * @param {string} needle
 * @param {boolean} viewed
 */
export function expectRecordWith(convId, needle, viewed) {
	const rec = JD.state.conversationErrors[convId];
	if (
		rec === undefined ||
		!rec.text.includes(needle) ||
		rec.viewed !== viewed
	) {
		throw new Error(
			`FAIL: record for ${convId} mismatch (got ${JSON.stringify(rec)}, want text containing ${JSON.stringify(needle)}, viewed=${viewed})`,
		);
	}
}

/**
 * The held run's minted id (throws if no run is in flight). A function read of
 * the active harness state (the stub's closure assigns s.heldError, which
 * defeats a narrowed direct read).
 * @returns {string}
 */
export function heldErrorId() {
	const s = requireSt();
	if (!s.heldError) throw new Error("test: no held error line to read");
	return s.heldError.id;
}

/**
 * Release the held error line of the in-flight chat run: the stream's ERROR
 * line (carrying the minted conversation_id) is enqueued and the stream
 * closes.
 */
export function releaseHeldError() {
	const s = requireSt();
	if (!s.heldError) throw new Error("test: no held error line to release");
	const { id, controller } = s.heldError;
	s.heldError = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				type: "error",
				error: `provider exploded: ${id}-boom`,
				conversation_id: id,
				seq: 2,
			})}\n`,
		),
	);
	controller.close();
}

/**
 * Release the held terminal of the in-flight chat run as a STOPPED line (an
 * explicit user Stop — the run ended at a resumable leaf): the stream's
 * `{type:"stopped", seq}` line is enqueued and the stream closes, so
 * readRunResponse throws a RunStoppedError and sendMessage's stopped arm runs.
 * @param {number} seq
 */
export function releaseHeldStopped(seq) {
	const s = requireSt();
	if (!s.heldError) throw new Error("test: no held terminal line to release");
	const { controller } = s.heldError;
	s.heldError = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(`${JSON.stringify({ type: "stopped", seq })}\n`),
	);
	controller.close();
}

/**
 * One macrotask tick: drains every pending microtask chain (the stub's
 * immediately-resolving fetches and their follow-on state updates).
 * @returns {Promise<void>}
 */
export function settle() {
	return new Promise((r) => setTimeout(r, 10));
}

/**
 * Release the held terminal of the in-flight CONTINUE run as an ERROR line:
 * the stream's `{type:"error", error: detail}` line is enqueued and the stream
 * closes, so readRunResponse throws a RunFailedError(detail) and continueRun's
 * catch arm records it (keyed to the captured id, CONVA).
 * @param {string} detail the error line's detail (becomes the RunFailedError's
 * "run failed: <detail>" message body).
 */
export function releaseHeldContinue(detail) {
	const s = requireSt();
	if (!s.heldContinue)
		throw new Error("test: no held continue line to release");
	const controller = s.heldContinue;
	s.heldContinue = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				type: "error",
				error: detail,
				conversation_id: CONVA,
				seq: 2,
			})}\n`,
		),
	);
	controller.close();
}

/**
 * Release the held terminal of the in-flight BRANCH run as an ERROR line (the
 * branch is not adopted — it simply fails): the stream's `{type:"error",
 * error: detail}` line is enqueued and the stream closes, so readRunResponse
 * throws a RunFailedError(detail) and branchMessage's catch arm records it
 * (keyed to the captured id, CONVA).
 * @param {string} detail the error line's detail.
 */
export function releaseHeldBranch(detail) {
	const s = requireSt();
	if (!s.heldBranch) throw new Error("test: no held branch line to release");
	const controller = s.heldBranch;
	s.heldBranch = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				type: "error",
				error: detail,
				conversation_id: CONVA,
				seq: 2,
			})}\n`,
		),
	);
	controller.close();
}

/**
 * A longer macrotask wait (for the streaming idle-timer timeout facet, where
 * the JDTimeoutError fires after REQUEST_TIMEOUT_SECS, not on a microtask).
 * @param {number} ms
 * @returns {Promise<void>}
 */
export function wait(ms) {
	return new Promise((r) => setTimeout(r, ms));
}

/**
 * Isolation reset for the plan-0147 facets: clear every U11 record, refresh
 * the sidebar, and reset the one-shot stub controls (so a facet's opt-in stub
 * mode cannot leak into the next). The seeded CONVA/CONVB rows and the minted
 * new-chat rows from I–K / a–c are left alone (they are the sidebar's
 * pre-existing rows; the new facets key on CONVA/CONVB).
 */
export function resetSurfaces() {
	const s = requireSt();
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}
	window.renderConversationList();
	// Clear the in-flight op/generation guards. A facet that throws mid-op in
	// the RED phase (e.g. M's step-3 continueRun, left in-flight because it
	// threw before releasing its held line) would otherwise leak
	// inflightOps[CONVA] and make the NEXT facet's sendMessage/continueRun/
	// branchMessage early-return at the inflight guard (conversation.js)
	// without ever reaching the fetch — surfacing as a spurious "no held line
	// to release". The leaked op's dangling stream is left open on purpose
	// (consistent with the null-without-close of heldError/Continue/Branch
	// below): never read to completion, it never settles, so it cannot
	// pollute the next facet's shared state.
	for (const k of Object.keys(JD.state.inflightOps)) {
		delete JD.state.inflightOps[k];
	}
	for (const k of Object.keys(JD.state.inflightGenerations)) {
		delete JD.state.inflightGenerations[k];
	}
	for (const k of Object.keys(JD.state.activeGenerationRun)) {
		delete JD.state.activeGenerationRun[k];
	}
	s.nextSendConvId = null;
	s.nextSendStatus = null;
	s.nextSendBody = null;
	s.nextSendHang = false;
	s.nextSendThrowMsg = null;
	s.nextSendThrowDelayMs = 0;
	s.nextContinueThrowMsg = null;
	s.nextContinueThrowDelayMs = 0;
	s.nextBranchThrowMsg = null;
	s.nextBranchThrowDelayMs = 0;
	for (const k of Object.keys(s.midRunDetails)) {
		delete s.midRunDetails[k];
	}
	s.uNodeSeq = 0;
	s.lastSendUWire = null;
	s.heldError = null;
	s.heldContinue = null;
	s.heldBranch = null;
	s.nextStreamLines = null;
	if (s.heldHang) {
		try {
			s.heldHang.close();
		} catch {
			// already closed/errored by the timeout — nothing to do
		}
		s.heldHang = null;
	}
}
