/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { CONVA, current } from "./error_guard_harness.js";

// Shared helpers for the error-guard test family. Not a test file (no `_test`
// suffix): imported by the concern test files (grace/unified/late/record/
// send-success) and stop_generation_test.
// Operates on the most recent setup()'s harness state via the `current` live
// binding from error_guard_harness.js.

function requireSt() {
	const s = current;
	if (!s) throw new Error("harness: setup() has not been called");
	return s;
}

// Untyped accessor for the meaning-class API (showTransientError/showHint/
// showRunFailure/...): keeps the red phase typecheck-clean; the names are
// declared in types/notices.d.ts. globalThis rather than window, so importing
// this module before any setup() has run is safe (window may not exist yet).
export const w = /** @type {any} */ (globalThis);

/**
 * @returns {JDWireMessage | null}
 */
export function lastSendUWireRow() {
	const s = requireSt();
	return s.lastSendUWire;
}

/**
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
 * @returns {boolean}
 */
export function bubbleContains(needle) {
	const bubbles = [...document.querySelectorAll('#messages [data-msg-id=""]')];
	return bubbles.some((el) => el.textContent.includes(needle));
}

/**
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

/** @param {string} convId */
export function expectNoRecord(convId) {
	if (JD.state.conversationErrors[convId] !== undefined) {
		throw new Error(
			`FAIL: record for ${convId} should be absent (got ${JSON.stringify(JD.state.conversationErrors[convId])})`,
		);
	}
}

/**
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
 * @returns {string}
 */
export function heldErrorId() {
	const s = requireSt();
	if (!s.heldError) throw new Error("test: no held error line to read");
	return s.heldError.id;
}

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
 * Completes the held send stream with the production SUCCESS terminal: a
 * typeless final line (no `type` field), which readRunResponse resolves as
 * the chat response, driving sendMessage's success tail. The line carries the
 * fields sendMessage reads off the final line: conversation_id,
 * user_message_id (the streamed U node's id), branch_viewed_child_variant,
 * model_id.
 */
export function releaseHeldComplete() {
	const s = requireSt();
	if (!s.heldError) throw new Error("test: no held terminal line to release");
	const uWire = s.lastSendUWire;
	if (!uWire) {
		throw new Error("test: no U node wire to build the success terminal from");
	}
	const { id, controller } = s.heldError;
	s.heldError = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(
			`${JSON.stringify({
				conversation_id: id,
				user_message_id: uWire.id,
				branch_viewed_child_variant: {},
				model_id: "m1",
			})}\n`,
		),
	);
	controller.close();
}

/**
 * @returns {Promise<void>}
 */
export function settle() {
	return new Promise((r) => setTimeout(r, 10));
}

/**
 * @param {string} detail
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
 * Releases the held continue stream with a stopped terminal line
 * (`{"type":"stopped","seq":N}`), which readRunResponse raises as a
 * RunStoppedError - the same terminal shape releaseHeldStopped feeds the send
 * stream, addressed at the continue stream instead.
 *
 * @param {number} seq
 */
export function releaseHeldContinueStopped(seq) {
	const s = requireSt();
	if (!s.heldContinue)
		throw new Error("test: no held continue stream to release");
	const controller = s.heldContinue;
	s.heldContinue = null;
	const encoder = new TextEncoder();
	controller.enqueue(
		encoder.encode(`${JSON.stringify({ type: "stopped", seq })}\n`),
	);
	controller.close();
}

/**
 * @param {string} detail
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
 * Completes the held branch stream with a typeless final line, which
 * readRunResponse resolves (final !== null) so branchMessage's success tail
 * runs. The tail discards the resolved value, so the line carries nothing.
 */
export function releaseHeldBranchComplete() {
	const s = requireSt();
	if (!s.heldBranch) throw new Error("test: no held branch stream to release");
	const controller = s.heldBranch;
	s.heldBranch = null;
	const encoder = new TextEncoder();
	controller.enqueue(encoder.encode("{}\n"));
	controller.close();
}

/**
 * @param {number} ms
 * @returns {Promise<void>}
 */
export function wait(ms) {
	return new Promise((r) => setTimeout(r, ms));
}

export function resetSurfaces() {
	const s = requireSt();
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}
	window.renderConversationList();
	// Clearing these prevents a facet that threw mid-op from leaking
	// inflightOps[CONVA], which would make the next facet's ops early-return
	// at the inflight guards (conversation.js / branching.js:85) before any
	// fetch.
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
	s.nextViewFailStatus = null;
	s.nextViewFailBody = null;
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
		} catch {}
		s.heldHang = null;
	}
}
