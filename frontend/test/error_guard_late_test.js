/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

/**
 * error_guard_late_test.js — the LATE-rejection facets
 * (XCD-send/continue/branch + XAF-send/continue/branch): a
 * late failure re-emission wiggles the HELD record bubble in
 * place.
 */

import { CONVA, setup } from "./error_guard_harness.js";
import {
	expectRecord,
	releaseHeldBranch,
	releaseHeldContinue,
	releaseHeldError,
	resetSurfaces,
	setOpenConversation,
	settle,
	wait,
} from "./error_guard_helpers.js";

const st = await setup();

Deno.test("U11 XCD-send (existing chat, backend down, LATE rejection): a repeated failed SEND in an EXISTING conversation wiggles the SAME record bubble in place (hold + grace)", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "Failed to fetch (XCD-send)";
	const recordText = `Error: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a fixed clock cannot outlast it

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on send 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XCD-send ${stage}): expected exactly ONE error bubble for the failed send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XCD-send ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble was destroyed at op start and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Send 1: the backend is down and the transport rejection arrives LATE
	// (no response ever arrives, so event (a) never fires). The op's catch
	// re-emit records against the EXISTING conversation id (kind "record").
	st.nextSendConvId = CONVA;
	st.nextSendThrowMsg = needle;
	st.nextSendThrowDelayMs = LATE_MS;
	const p1 = window.sendMessage("XCD-send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME late failure on the SAME conversation. The op-start
	// clear must HOLD the record bubble (not destroy it); the late re-emission
	// must WIGGLE the held element in place (event (b) only fires at settle,
	// AFTER the catch re-emit, so no clock has been armed yet).
	st.nextSendConvId = CONVA;
	st.nextSendThrowMsg = needle;
	st.nextSendThrowDelayMs = LATE_MS;
	const p2 = window.sendMessage("XCD-send two");
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XCD-send op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-send op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out, never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XCD-send op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-send op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XCD-continue (existing chat, backend down, LATE rejection): a repeated failed CONTINUE in an EXISTING conversation wiggles the SAME record bubble in place (hold + grace)", async () => {
	resetSurfaces();
	// Seed a single childless user leaf so continueRun can address a run.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	/** @type {Message} */
	const u1 = {
		id: "u1",
		role: "user",
		content: [{ type: "text", text: "hi" }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	JD.state.messageById.u1 = u1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "Failed to fetch (XCD-continue)";
	const recordText = `Continue: Error: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a fixed clock cannot outlast it

	/** @type {HTMLElement | null} continue 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on continue 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on continue 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XCD-continue ${stage}): expected exactly ONE error bubble for the failed continue (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XCD-continue ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble was destroyed at op start and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Continue 1: the backend is down and the transport rejection arrives
	// LATE (no response ever arrives, so event (a) never fires). The op's
	// catch re-emit records against the EXISTING conversation id (kind
	// "record"), prefixed with the operation name.
	st.nextContinueThrowMsg = needle;
	st.nextContinueThrowDelayMs = LATE_MS;
	const p1 = window.continueRun("u1");
	const ok1 = await p1;
	if (ok1 !== false)
		throw new Error("a network-throwing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Continue 2: the SAME late failure. The op-start clear must HOLD the
	// record bubble (not destroy it); the late re-emission must WIGGLE the
	// held element in place (event (b) only fires at settle, AFTER the catch
	// re-emit, so no clock has been armed yet).
	st.nextContinueThrowMsg = needle;
	st.nextContinueThrowDelayMs = LATE_MS;
	const p2 = window.continueRun("u1");
	const ok2 = await p2;
	if (ok2 !== false)
		throw new Error("a network-throwing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XCD-continue op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-continue op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out, never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XCD-continue op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-continue op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XCD-branch (existing chat, backend down, LATE rejection): a repeated failed BRANCH in an EXISTING conversation wiggles the SAME record bubble in place (hold + grace)", async () => {
	resetSurfaces();
	// Seed a user node + one assistant leaf (with a run) so branchMessage can
	// address the run to branch from.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	/** @type {Message} */
	const u1 = {
		id: "u1",
		role: "user",
		content: [{ type: "text", text: "hi" }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	/** @type {Message} */
	const a1 = {
		id: "a1",
		role: "assistant",
		content: [{ type: "text", text: "answer one" }],
		run_id: "r_a1",
		stop_reason: "end_turn",
		variant: 1,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "Failed to fetch (XCD-branch)";
	const recordText = `Branch: Error: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a fixed clock cannot outlast it

	/** @type {HTMLElement | null} branch 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on branch 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on branch 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XCD-branch ${stage}): expected exactly ONE error bubble for the failed branch (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XCD-branch ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble was destroyed at op start and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Branch 1: the backend is down and the transport rejection arrives LATE
	// (no response ever arrives, so event (a) never fires). The op's catch
	// re-emit records against the EXISTING conversation id (kind "record"),
	// prefixed with the operation name.
	st.nextBranchThrowMsg = needle;
	st.nextBranchThrowDelayMs = LATE_MS;
	const p1 = window.branchMessage("a1");
	await p1;
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Branch 2: the SAME late failure. The op-start clear must HOLD the
	// record bubble (not destroy it); the late re-emission must WIGGLE the
	// held element in place (event (b) only fires at settle, AFTER the catch
	// re-emit, so no clock has been armed yet).
	st.nextBranchThrowMsg = needle;
	st.nextBranchThrowDelayMs = LATE_MS;
	const p2 = window.branchMessage("a1");
	await p2;
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XCD-branch op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-branch op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out, never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XCD-branch op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XCD-branch op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

// --- Inc 10 (plan 0150): 2xx-accepted-then-relay-failure wiggle (XAF) --------
// The three streaming run ops return 200 at ACCEPTANCE; the provider failure
// arrives LATER as a relayed error line (RunFailedError). The 2xx acceptance
// must NOT arm the grace (the relay can still fail): the grace arms only on a
// NON-2xx response (synchronous failure) or at op settle. A same-text
// re-failure must wiggle the SAME bubble in place (hold + grace), including
// across the mid-op full re-render that relaying the U node triggers (the
// held element is re-attached - same DOM element identity, no fade, no fresh
// append).

Deno.test("U11 XAF-send (existing chat, 2xx accepted, LATE relay failure): a repeated failed SEND wiggles the SAME record bubble in place (the 2xx acceptance never arms the grace)", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "provider exploded: convA-boom";
	const recordText = `run failed: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a 2xx-armed clock would fire first

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on send 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XAF-send ${stage}): expected exactly ONE error bubble for the failed send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XAF-send ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the held bubble was destroyed at the 2xx acceptance and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Send 1: the 200 acceptance arrives (the U node is relayed, holding the
	// stream open); the provider failure is relayed LATE (past CLEAR_GRACE_MS,
	// so a grace clock armed at the 2xx would have expired the held record by
	// then). The op's catch re-emit records against the EXISTING conversation
	// id (kind "record").
	st.nextSendConvId = CONVA;
	const p1 = window.sendMessage("XAF-send one");
	await settle();
	if (!st.heldError)
		throw new Error(
			"XAF-send op1: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldError();
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a relay-failing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME late relay failure. The op-start clear HOLDS the record
	// bubble; the 200 acceptance must NOT arm the grace (the relay can still
	// fail); the late re-emission must WIGGLE the held element in place -
	// re-attaching it across the mid-op full re-render the relayed U node
	// triggers (same DOM element identity, no fade, no fresh append).
	st.nextSendConvId = CONVA;
	const p2 = window.sendMessage("XAF-send two");
	await settle();
	if (!st.heldError)
		throw new Error(
			"XAF-send op2: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldError();
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a relay-failing send resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XAF-send op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-send op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the 2xx acceptance must never arm the grace (the relay can still fail)`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XAF-send op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-send op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XAF-continue (existing chat, 2xx accepted, LATE relay failure): a repeated failed CONTINUE wiggles the SAME record bubble in place (the 2xx acceptance never arms the grace)", async () => {
	resetSurfaces();
	// Seed a single childless user leaf so continueRun can address a run.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	/** @type {Message} */
	const u1 = {
		id: "u1",
		role: "user",
		content: [{ type: "text", text: "hi" }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	JD.state.messageById.u1 = u1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "provider exploded: xaf-continue-boom";
	const recordText = `Continue: run failed: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a 2xx-armed clock would fire first

	/** @type {HTMLElement | null} continue 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on continue 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on continue 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XAF-continue ${stage}): expected exactly ONE error bubble for the failed continue (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XAF-continue ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the held bubble was destroyed at the 2xx acceptance and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Continue 1: the 200 acceptance arrives (only the status line is relayed
	// before the hold - no re-render); the provider failure is relayed LATE.
	// The op's catch re-emit records against the EXISTING conversation id
	// (kind "record"), prefixed with the operation name.
	const p1 = window.continueRun("u1");
	await settle();
	if (!st.heldContinue)
		throw new Error(
			"XAF-continue op1: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldContinue(needle);
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a relay-failing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Continue 2: the SAME late relay failure. The op-start clear HOLDS the
	// record bubble; the 200 acceptance must NOT arm the grace; the late
	// re-emission must WIGGLE the held element in place.
	const p2 = window.continueRun("u1");
	await settle();
	if (!st.heldContinue)
		throw new Error(
			"XAF-continue op2: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldContinue(needle);
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a relay-failing continue resolves false");
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XAF-continue op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-continue op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the 2xx acceptance must never arm the grace (the relay can still fail)`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XAF-continue op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-continue op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});

Deno.test("U11 XAF-branch (existing chat, 2xx accepted, LATE relay failure): a repeated failed BRANCH wiggles the SAME record bubble in place (the 2xx acceptance never arms the grace)", async () => {
	resetSurfaces();
	// Seed a user node + one assistant leaf (with a run) so branchMessage can
	// address the run to branch from.
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	/** @type {Message} */
	const u1 = {
		id: "u1",
		role: "user",
		content: [{ type: "text", text: "hi" }],
		run_id: null,
		stop_reason: null,
		variant: 1,
		parent_id: null,
		provisional: false,
		unseen: false,
	};
	/** @type {Message} */
	const a1 = {
		id: "a1",
		role: "assistant",
		content: [{ type: "text", text: "answer one" }],
		run_id: "r_a1",
		stop_reason: "end_turn",
		variant: 1,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;
	window.buildTree();
	setOpenConversation(CONVA);
	const needle = "provider exploded: xaf-branch-boom";
	const recordText = `Branch: run failed: ${needle}`;
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): a 2xx-armed clock would fire first

	/** @type {HTMLElement | null} branch 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on branch 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on branch 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * Assert exactly one stray bubble containing the needle; when bubble1 is
	 * set, check element identity against it.
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (XAF-branch ${stage}): expected exactly ONE error bubble for the failed branch (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (XAF-branch ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the held bubble was destroyed at the 2xx acceptance and a new one appended: the flash)`,
			);
		}
		return b;
	};

	// Branch 1: the 200 acceptance arrives (the stream holds immediately - no
	// status line, no rows: the branch is never adopted); the provider failure
	// is relayed LATE. The op's catch re-emit records against the EXISTING
	// conversation id (kind "record"), prefixed with the operation name.
	const p1 = window.branchMessage("a1");
	await settle();
	if (!st.heldBranch)
		throw new Error(
			"XAF-branch op1: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldBranch(needle);
	await p1;
	await settle();
	expectRecord(CONVA, recordText, true);
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) {
			if (t === "shake-once") shakeAdds++;
			if (t === "fade-out-once") fadeAdds++;
		}
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Branch 2: the SAME late relay failure. The op-start clear HOLDS the
	// record bubble; the 200 acceptance must NOT arm the grace; the late
	// re-emission must WIGGLE the held element in place.
	const p2 = window.branchMessage("a1");
	await settle();
	if (!st.heldBranch)
		throw new Error(
			"XAF-branch op2: the accepted run never held its terminal line (no 2xx acceptance)",
		);
	await wait(LATE_MS);
	releaseHeldBranch(needle);
	await p2;
	await settle();
	expectRecord(CONVA, recordText, true);
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (XAF-branch op2): the late re-emission must wiggle the held record bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-branch op2): the held record bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the 2xx acceptance must never arm the grace (the relay can still fail)`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (XAF-branch op2): the late re-emission must re-trigger shake-once on the existing record bubble",
		);
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window,
	// and the record stays consistent with it.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (XAF-branch op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
	expectRecord(CONVA, recordText, true);
});
