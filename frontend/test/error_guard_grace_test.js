/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

import { CONVA, CONVB, setup } from "./error_guard_harness.js";
import {
	bubbleContains,
	expectNoRecord,
	expectRecord,
	heldErrorId,
	lastSendUWireRow,
	releaseHeldStopped,
	resetSurfaces,
	setOpenConversation,
	settle,
	wait,
} from "./error_guard_helpers.js";

const st = await setup();

Deno.test("U11 lock-in 1 (wiggle preserved): a repeated identical transient error wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	globalThis.showTransientError("LW transient");
	globalThis.showTransientError("LW transient");
	const matches = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === "LW transient");
	if (matches.length !== 1) {
		throw new Error(
			`FAIL: a repeated identical transient must yield exactly one bubble (got ${matches.length})`,
		);
	}
	if (!matches[0].classList.contains("shake-once")) {
		throw new Error(
			"FAIL: the duplicate transient must re-trigger shake-once on the existing bubble",
		);
	}
});

Deno.test("U11 lock-in 2 (wiggle preserved): a repeated identical hint wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	globalThis.showHint("LW hint");
	globalThis.showHint("LW hint");
	const matches = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === "LW hint");
	if (matches.length !== 1) {
		throw new Error(
			`FAIL: a repeated identical hint must yield exactly one bubble (got ${matches.length})`,
		);
	}
	if (!matches[0].classList.contains("shake-once")) {
		throw new Error(
			"FAIL: the duplicate hint must re-trigger shake-once on the existing bubble",
		);
	}
});

Deno.test("U11 lock-in 3 (wiggle preserved): a repeated identical validation error wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	globalThis.showTransientError("LW validation error");
	globalThis.showTransientError("LW validation error");
	const matches = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === "LW validation error");
	if (matches.length !== 1) {
		throw new Error(
			`FAIL: a repeated identical validation error must yield exactly one bubble (got ${matches.length})`,
		);
	}
	if (!matches[0].classList.contains("shake-once")) {
		throw new Error(
			"FAIL: the duplicate validation error must re-trigger shake-once on the existing bubble",
		);
	}
});

Deno.test("U11 Q1 (grace, issue B): the same failure across two ops wiggles the HELD bubble — no clear→reappear flash", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "Q1 same failure";

	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("Q1 op1");
	if (ok1 !== false) throw new Error("a 400 send resolves false");
	await settle();
	const matches1 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.includes(needle));
	if (matches1.length !== 1)
		throw new Error(
			`precondition: exactly one op1 transient expected (got ${matches1.length})`,
		);
	const X = matches1[0];
	if (!X.isConnected)
		throw new Error("precondition: the op1 transient is not in the DOM");

	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok2 = await window.sendMessage("Q1 op2");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	const matches2 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.includes(needle));
	if (matches2.length !== 1)
		throw new Error(
			`FAIL: the repeated failure must keep exactly one transient (got ${matches2.length})`,
		);
	if (matches2[0] !== X)
		throw new Error(
			"FAIL: the repeated failure must reuse the HELD element — a fresh element means the clear→reappear flash (issue B)",
		);
	if (!X.isConnected)
		throw new Error(
			"FAIL: the held element must still be in the DOM after the wiggle",
		);
	if (!X.classList.contains("shake-once"))
		throw new Error(
			"FAIL: the repeated failure must re-trigger shake-once on the held element",
		);
});

Deno.test("U11 Q2 (grace expiry): a held transient fades out after CLEAR_GRACE_MS + fade — element and registry clean", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const T = "Q2 grace transient";
	globalThis.showTransientError(T);
	const matches0 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches0.length !== 1)
		throw new Error(
			`precondition: exactly one T bubble (got ${matches0.length})`,
		);
	const X = matches0[0];

	globalThis.clearRunFailure(CONVA);
	if (!X.isConnected)
		throw new Error(
			"FAIL: a held transient must stay in the DOM within the grace window",
		);

	globalThis.armHoldExpiry(CONVA);
	globalThis.showTransientError(T);
	const wiggleCount = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T).length;
	if (wiggleCount !== 1)
		throw new Error(
			`FAIL: the registry must still list the held transient within grace (a same-text re-show must wiggle, not append — got ${wiggleCount} bubbles)`,
		);
	if (!X.classList.contains("shake-once"))
		throw new Error(
			"FAIL: the wiggle must re-trigger shake-once on the held element",
		);
	if (!X.isConnected)
		throw new Error("FAIL: the wiggle must target the held element");

	globalThis.clearRunFailure(CONVA);
	if (!X.isConnected)
		throw new Error("FAIL: the re-hold must keep the element in the DOM");
	globalThis.armHoldExpiry(CONVA);
	await wait(500);
	if (X.isConnected)
		throw new Error(
			"FAIL: the expired held transient must be removed from the DOM after grace + fade",
		);

	globalThis.showTransientError(T);
	const matches1 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches1.length !== 1)
		throw new Error(
			`FAIL: exactly one fresh T bubble after expiry (got ${matches1.length})`,
		);
	if (matches1[0] === X)
		throw new Error(
			"FAIL: the registry must be clean after expiry — re-show must not reuse the expired element",
		);
});

Deno.test("U11 Q3 (grace scoping): a different failure appends fresh; the held T fades on its own clock", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const T = "Q3 held transient";
	const T2 = "Q3 fresh failure";
	globalThis.showTransientError(T);
	const matches0 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches0.length !== 1)
		throw new Error(
			`precondition: exactly one T bubble (got ${matches0.length})`,
		);
	const X = matches0[0];

	globalThis.clearRunFailure(CONVA);
	globalThis.armHoldExpiry(CONVA);
	globalThis.showTransientError(T2);
	const t2s = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T2);
	if (t2s.length !== 1) throw new Error("FAIL: exactly one T2 bubble expected");
	const Y = t2s[0];
	if (!X.isConnected)
		throw new Error(
			"FAIL: a different failure must not evict the held T before its own grace",
		);

	await wait(500);
	if (X.isConnected)
		throw new Error("FAIL: T must fade on its own clock after grace + fade");
	if (!Y.isConnected)
		throw new Error("FAIL: a never-held fresh surface must persist");
});

Deno.test("U11 Q4 (grace precedence): the owner's removal of a held surface is immediate — no fade", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	globalThis.showInflightGuard(CONVA);
	const guard = document.querySelector(".inflight-guard-bubble");
	if (!guard)
		throw new Error("precondition: the inflight guard bubble is missing");

	globalThis.clearTransientSurfaces(CONVA);
	if (!guard.isConnected)
		throw new Error(
			"precondition: the held guard must stay in the DOM within grace",
		);

	globalThis.clearInflightGuard(CONVA);
	if (guard.isConnected)
		throw new Error(
			"FAIL: the owner's removal must be immediate (no grace, no fade)",
		);
});

Deno.test("U11 send-nav (issue A): navigating away from an in-flight send and back re-derives the in-progress ellipsis — the send learns no run record before the first real message", async () => {
	resetSurfaces();

	setOpenConversation(CONVA);
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	JD.state.activePath.length = 0;
	JD.state.bvcv = {};
	window.buildTree();

	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("send nav");
	await settle();
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight send's ellipsis is not in the DOM",
		);
	}

	const uWire = lastSendUWireRow();
	if (uWire === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[CONVA] = [uWire];
	JD.state.activeGenerationAnchor[CONVA] = uWire.id;

	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();

	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"FAIL (issue A): the in-flight send's in-progress ellipsis is lost on navigate-away + back — the send learned no run record before the first real message (the U row's run_id is NULL), so the render-derived gate must re-derive the provisional from reload-surviving data (the path ending at the send's anchor U + the server's active-generation set)",
		);
	}

	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
	delete st.midRunDetails[CONVA];
	delete JD.state.activeGenerationAnchor[CONVA];

	window.createNewConversation();
	await settle();
	const sendPromise2 = window.sendMessage("send nav new chat");
	await settle();
	const minted = heldErrorId();
	const uWire2 = lastSendUWireRow();
	if (uWire2 === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[minted] = [uWire2];
	JD.state.activeGenerationAnchor[minted] = uWire2.id;
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight new-chat send's ellipsis is not in the DOM",
		);
	}

	await window.showConversation(CONVA, "");
	await settle();
	await window.showConversation(minted, "");
	await settle();

	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"FAIL (issue A, new chat): the in-flight new-chat send's in-progress ellipsis is lost on navigate-away + back — the send learned no run record before the first real message (the U row's run_id is NULL), so the render-derived gate must re-derive the provisional from reload-surviving data (the path ending at the send's anchor U + the server's active-generation set)",
		);
	}

	releaseHeldStopped(2);
	const ok2 = await sendPromise2;
	if (ok2 !== false) throw new Error("a stopped run resolves false");
	await settle();
	delete st.midRunDetails[minted];
	delete JD.state.activeGenerationAnchor[minted];
});

Deno.test("U11 D1 (send-nav sibling): the provisional ellipsis does NOT follow navigation into a sibling branch — it stays anchored to the send's own branch tail", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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
	/** @type {Message} */
	const a2 = {
		id: "a2",
		role: "assistant",
		content: [{ type: "text", text: "answer two" }],
		run_id: "r_a2",
		stop_reason: "end_turn",
		variant: 2,
		parent_id: "u1",
		provisional: false,
		unseen: false,
	};
	JD.state.messageById.u1 = u1;
	JD.state.messageById.a1 = a1;
	JD.state.messageById.a2 = a2;
	JD.state.bvcv = { u1: 1 };
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1], ["a1", 1]);
	window.buildTree();
	window.renderTree();

	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("D1 send");
	await settle();
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight send's ellipsis is not on the send branch",
		);
	}

	window.navigateBranch("a1", 1);
	const last = JD.state.activePath.at(-1);
	if (last?.[0] !== "a2" || last[1] !== 2) {
		throw new Error(
			`precondition: navigateBranch did not switch to the sibling (activePath tail: ${JSON.stringify(last)})`,
		);
	}
	if (document.querySelector("#messages .in-progress") !== null) {
		throw new Error(
			"FAIL (D1): the provisional ellipsis FOLLOWED navigation into the sibling branch — the send's provisional is a pure function of the send's own branch tail (its U node), so a render on the sibling must not re-derive it there",
		);
	}

	window.cancelViewFlush();
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 D2 (repeated 400): one error bubble with one in-bubble action — element identity stable across repeated 400s, the wiggle re-triggers shake-once on the same element", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const needle = "D2 childless U";

	/** @type {HTMLElement | null} */
	let bubble1 = null;
	/** @type {number} */
	let shakeAdds = 0;

	/**
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubbleOneAction = (stage) => {
		const bubbles = [
			...document.querySelectorAll("#messages .conversation-error-bubble"),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (D2 ${stage}): expected exactly ONE error bubble for the 400 (count=${bubbles.length})`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		const btns = b.querySelectorAll(".error-action-btn");
		if (btns.length !== 1) {
			throw new Error(
				`FAIL (D2 ${stage}): the bubble must contain exactly ONE in-bubble action (count=${btns.length})`,
			);
		}
		if (!btns[0].textContent?.includes("Show validation")) {
			throw new Error(
				`FAIL (D2 ${stage}): the in-bubble action must be the "Show validation" slot`,
			);
		}
		if (stage !== "op1" && b !== bubble1) {
			throw new Error(
				`FAIL (D2 ${stage}): the bubble element CHANGED identity — the same-text re-issue must wiggle the SAME held element, not re-create one`,
			);
		}
		return b;
	};

	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("D2 op1");
	if (ok1 !== false) throw new Error("a 400 send resolves false");
	await settle();
	if (!bubbleContains(needle))
		throw new Error("precondition: op1's 400 must bubble");
	bubble1 = assertOneBubbleOneAction("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) if (t === "shake-once") shakeAdds++;
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok2 = await window.sendMessage("D2 op2");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	await wait(500);
	if (!bubbleContains(needle))
		throw new Error(
			"FAIL (D2 op2): the repeated 400's error bubble is gone — it must be wiggled (un-held), not faded",
		);
	assertOneBubbleOneAction("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (D2 op2): the wiggle must re-trigger shake-once exactly once on the SAME element (adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);

	const shakesAfterOp2 = shakeAdds;
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok3 = await window.sendMessage("D2 op3");
	if (ok3 !== false) throw new Error("a 400 send resolves false");
	await settle();
	await wait(500);
	assertOneBubbleOneAction("op3");
	if (shakeAdds !== shakesAfterOp2 + 1)
		throw new Error(
			`FAIL (D2 op3): the wiggle must re-trigger shake-once exactly once more on the SAME element (adds ${shakesAfterOp2} -> ${shakeAdds})`,
		);
});

Deno.test("U11 LB (wiggle key): a same-text re-issue wiggles by the STORED text — a surface that gains a child after registration does not duplicate", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	window.renderTree();
	const probe = "U11 LB probe";
	window.showTransientError(probe);
	const first = /** @type {Element | null} */ (
		document.querySelector('#messages [data-msg-id=""]')
	);
	if (!first)
		throw new Error(
			"precondition: the transient error bubble is not in the DOM",
		);
	if (document.querySelectorAll('#messages [data-msg-id=""]').length !== 1)
		throw new Error("precondition: exactly one stray bubble expected");

	const extra = document.createElement("span");
	extra.textContent = " (extra child)";
	first.appendChild(extra);

	window.showTransientError(probe);
	const count = document.querySelectorAll('#messages [data-msg-id=""]').length;
	if (count !== 1)
		throw new Error(
			`FAIL (LB): a same-text re-issue DUPLICATED the bubble (count=${count}) — the wiggle key must be the STORED registration text (s.text), not the rendered text (s.el.textContent), which diverges once the element gains a child`,
		);
	if (!first.isConnected)
		throw new Error(
			"FAIL (LB): the original bubble was removed instead of wiggled",
		);
});

Deno.test("U11 S (attachStream error terminal): the run-failure bubble is appended AFTER the terminal re-sync re-render (it survives), and the record is set viewed for the open conversation", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	JD.state.activePath.length = 0;
	/** @type {JDWireMessage} the relayed U row (the full persisted row). */
	const u1Wire = {
		id: "u1",
		conversation_id: CONVA,
		role: "user",
		content: [{ type: "text", text: "hi" }],
		created_at: "2026-11-01T00:00:00Z",
		parent_message_id: null,
		variant: 1,
		branch_viewed_child_variant: 1,
		run_id: null,
		stop_reason: null,
		provisional: false,
		unseen: false,
	};
	st.midRunDetails[CONVA] = [u1Wire];
	st.nextStreamLines = [
		`${JSON.stringify({ type: "message", message: u1Wire, seq: 1 })}\n`,
		`${JSON.stringify({
			type: "error",
			error: `provider exploded: ${CONVA}-boom`,
			conversation_id: CONVA,
			seq: 2,
		})}\n`,
	];
	await window.attachStream(CONVA, 0);
	await settle();

	if (!document.querySelector(`[data-msg-id="u1"]`))
		throw new Error(
			"precondition: the terminal re-sync did not re-render the U card",
		);
	if (!bubbleContains("Generation error:"))
		throw new Error(
			"FAIL (S): the run-failure bubble was wiped by the terminal re-sync re-render; it must be appended AFTER onGenerationTerminal (the stopped hint already does)",
		);
	expectRecord(
		CONVA,
		`Generation error:\nprovider exploded: ${CONVA}-boom`,
		true,
	);
});

Deno.test("U11 NC (new chat, backend down): a repeated failed send wiggles the SAME transient bubble (no stacking) - the no-open-conversation view registers under the empty key, and the next new-chat op start sweeps it per hold/grace semantics", async () => {
	resetSurfaces();
	setOpenConversation("");
	if (window.openConversationId() !== null)
		throw new Error(
			"precondition: the new-chat view must have no open conversation id",
		);
	const needle = "Failed to fetch";

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;

	/**
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (NC ${stage}): expected exactly ONE error bubble for the failed new-chat send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (NC ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one`,
			);
		}
		return b;
	};

	st.nextSendThrowMsg = "Failed to fetch";
	const p1 = window.sendMessage("NC send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectNoRecord("");
	bubble1 = assertOneBubble("op1");
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) if (t === "shake-once") shakeAdds++;
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	st.nextSendThrowMsg = "Failed to fetch";
	const p2 = window.sendMessage("NC send two");
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (NC op2): the wiggle must re-trigger shake-once exactly once on the SAME element (adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (NC op2): the repeated failure must re-trigger shake-once on the existing bubble",
		);
	await wait(500);
	assertOneBubble("op2-survive");

	globalThis.clearTransientSurfaces("");
	if (!bubble1.isConnected)
		throw new Error(
			"FAIL (NC clear): a held new-chat transient must stay in the DOM within the grace window",
		);
	globalThis.clearInflightGuard("");
	await wait(500);
	if (bubble1.isConnected)
		throw new Error(
			"FAIL (NC clear): the expired held new-chat transient must be removed from the DOM after grace + fade (clearTransientSurfaces('') must sweep the empty key)",
		);
});

Deno.test("U11 NCD (new chat, backend down, LATE rejection): a repeated failure whose rejection arrives AFTER the fixed grace window still wiggles the SAME bubble in place (event-based grace)", async () => {
	resetSurfaces();
	setOpenConversation("");
	if (window.openConversationId() !== null)
		throw new Error(
			"precondition: the new-chat view must have no open conversation id",
		);
	const needle = "Failed to fetch";
	const LATE_MS = 500; // LATE_MS 500 > CLEAR_GRACE_MS (200): a fixed clock would have expired before this late rejection arrived; the mechanism is event-based, so the hold survives

	/** @type {HTMLElement | null} send 1's bubble - the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on send 1's bubble. */
	let shakeAdds = 0;
	/** @type {number} fade-out-once adds on send 1's bubble (the flash detector). */
	let fadeAdds = 0;

	/**
	 * @param {string} stage
	 * @returns {HTMLElement} the asserted bubble.
	 */
	const assertOneBubble = (stage) => {
		const bubbles = [
			...document.querySelectorAll('#messages [data-msg-id=""]'),
		].filter((el) => el.textContent?.includes(needle));
		if (bubbles.length !== 1) {
			throw new Error(
				`FAIL (NCD ${stage}): expected exactly ONE error bubble for the failed new-chat send (count=${bubbles.length}) - a repeated failure must wiggle the existing bubble, never stack a duplicate`,
			);
		}
		const b = /** @type {HTMLElement} */ (bubbles[0]);
		if (bubble1 !== null && b !== bubble1) {
			throw new Error(
				`FAIL (NCD ${stage}): the bubble element CHANGED identity - the same-text re-issue must wiggle the SAME element, not re-create one (the old bubble faded out and a new one was appended: the clear->reappear flash)`,
			);
		}
		return b;
	};

	st.nextSendThrowMsg = needle;
	st.nextSendThrowDelayMs = LATE_MS;
	const p1 = window.sendMessage("NCD send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectNoRecord("");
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

	st.nextSendThrowMsg = needle;
	st.nextSendThrowDelayMs = LATE_MS;
	const p2 = window.sendMessage("NCD send two");
	const ok2 = await p2;
	if (ok2 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	assertOneBubble("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (NCD op2): the late re-emission must wiggle the held bubble (shake-once exactly once on the SAME element; adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (NCD op2): the held bubble FADED before the late re-emission (fade-out-once adds: ${fadeAdds}) - the hold must survive until the re-emission is ruled out (the op settles or its first response arrives), never a fixed clock`,
		);
	if (!bubble1.classList.contains("shake-once"))
		throw new Error(
			"FAIL (NCD op2): the late re-emission must re-trigger shake-once on the existing bubble",
		);
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (NCD op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
});
