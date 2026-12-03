/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

/**
 * error_guard_grace_test.js — the grace-mechanism facets
 * (lock-in 1-3, Q1-4, send-nav, D1, D2, LB, S, NC, NCD):
 * hold / wiggle / fade of the clear-once bubbles.
 */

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
	w,
	wait,
} from "./error_guard_helpers.js";

const st = await setup();

Deno.test("U11 lock-in 1 (wiggle preserved): a repeated identical transient error wiggles, never duplicates", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("LW transient");
	w.showTransientError("LW transient");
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
	w.showHint("LW hint");
	w.showHint("LW hint");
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
	w.showTransientError("LW validation error");
	w.showTransientError("LW validation error");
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

	// op1: a 400 send → a red transient (no record).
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

	// op2: the SAME 400 → op start HOLDS X (no immediate removal), and the
	// same-text re-show wiggles the held element in place — no clear→reappear.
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
	w.showTransientError(T);
	const matches0 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches0.length !== 1)
		throw new Error(
			`precondition: exactly one T bubble (got ${matches0.length})`,
		);
	const X = matches0[0];

	// clearTransientSurfaces HOLDS the transient (no immediate removal;
	// armed but NOT ticking).
	w.clearTransientSurfaces(CONVA);
	if (!X.isConnected)
		throw new Error(
			"FAIL: a held transient must stay in the DOM within the grace window",
		);

	// The op's first response arrives (event (a)): the hold expiry clock
	// arms. A same-text re-show before the clock fires wiggles the held
	// element (un-holding it and releasing the clock) instead of appending
	// a duplicate.
	w.armHoldExpiry(CONVA);
	w.showTransientError(T);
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

	// Re-hold (a second op start) → the element stays in the DOM again
	// (armed but not ticking); the op settles (event (b)), then it fades on
	// its own clock.
	w.clearTransientSurfaces(CONVA);
	if (!X.isConnected)
		throw new Error("FAIL: the re-hold must keep the element in the DOM");
	w.armHoldExpiry(CONVA);
	await wait(500);
	if (X.isConnected)
		throw new Error(
			"FAIL: the expired held transient must be removed from the DOM after grace + fade",
		);

	// After expiry the registry is clean: a re-show appends fresh (does not
	// reuse the expired element).
	w.showTransientError(T);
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
	w.showTransientError(T);
	const matches0 = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T);
	if (matches0.length !== 1)
		throw new Error(
			`precondition: exactly one T bubble (got ${matches0.length})`,
		);
	const X = matches0[0];

	// Hold T (armed but not ticking), the op's first response arrives
	// (event (a): the clock arms), then a DIFFERENT failure is re-emitted
	// (appends fresh; does not evict T).
	w.clearTransientSurfaces(CONVA);
	w.armHoldExpiry(CONVA);
	w.showTransientError(T2);
	const t2s = [
		...document.querySelectorAll('#messages [data-msg-id=""]'),
	].filter((el) => el.textContent.trim() === T2);
	if (t2s.length !== 1) throw new Error("FAIL: exactly one T2 bubble expected");
	const Y = t2s[0];
	if (!X.isConnected)
		throw new Error(
			"FAIL: a different failure must not evict the held T before its own grace",
		);

	// T fades on its own clock; the never-held fresh Y persists.
	await wait(500);
	if (X.isConnected)
		throw new Error("FAIL: T must fade on its own clock after grace + fade");
	if (!Y.isConnected)
		throw new Error("FAIL: a never-held fresh surface must persist");
});

Deno.test("U11 Q4 (grace precedence): the owner's removal of a held surface is immediate — no fade", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showInflightGuard(CONVA);
	const guard = document.querySelector(".inflight-guard-bubble");
	if (!guard)
		throw new Error("precondition: the inflight guard bubble is missing");

	// clearTransientSurfaces HOLDS the guard (it is a registered non-record
	// surface).
	w.clearTransientSurfaces(CONVA);
	if (!guard.isConnected)
		throw new Error(
			"precondition: the held guard must stay in the DOM within grace",
		);

	// The owner's own removal (clearInflightGuard) takes precedence — immediate,
	// no grace, no fade.
	w.clearInflightGuard(CONVA);
	if (guard.isConnected)
		throw new Error(
			"FAIL: the owner's removal must be immediate (no grace, no fade)",
		);
});

Deno.test("U11 send-nav (issue A): navigating away from an in-flight send and back re-derives the in-progress ellipsis — the send learns no run record before the first real message", async () => {
	resetSurfaces();

	// --- Part 1: an existing-conversation send --------------------------------
	setOpenConversation(CONVA);
	// Wholesale seed (the sync 404s in this harness): an empty tree, so the
	// send's relayed U node lands on the current branch and its provisional
	// ellipsis appears on the relay.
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

	// The mid-run detail: the send's committed U node (run_id null — the run
	// identity is learned only on the first assistant message), served on the
	// return navigation's sync — exactly the row the stub streamed (the
	// backend mints a fresh id per message row), so the sync re-renders the
	// node the relay committed.
	const uWire = lastSendUWireRow();
	if (uWire === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[CONVA] = [uWire];
	// The poll's anchor_node: the send's committed U node (uWire) IS the
	// anchor. The identity gate re-derives the ellipsis from it on the return
	// navigation - the send learns no run record before the first real
	// message, so the gate is the !record identity path (tail.id === anchor).
	JD.state.activeGenerationAnchor[CONVA] = uWire.id;

	// Navigate AWAY before the first real message (the held stream guarantees
	// none arrives), then BACK — the return's sync re-renders the committed U
	// node, and the render-derived gate must re-derive the ellipsis.
	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();

	// THE ASSERTION (issue A): the in-progress ellipsis is back.
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"FAIL (issue A): the in-flight send's in-progress ellipsis is lost on navigate-away + back — the send learned no run record before the first real message (the U row's run_id is NULL), so the render-derived gate must re-derive the provisional from reload-surviving data (the path ending at the send's anchor U + the server's active-generation set)",
		);
	}

	// Teardown: settle the held run as an explicit stop (the stopped arm's
	// sync re-renders while the bit is still set, then the op's finally clears
	// the bit + the ellipsis).
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
	delete st.midRunDetails[CONVA];
	delete JD.state.activeGenerationAnchor[CONVA];

	// --- Part 2: a new-chat send (the inflight bit remapped "" → minted) ------
	window.createNewConversation();
	await settle();
	const sendPromise2 = window.sendMessage("send nav new chat");
	await settle();
	const minted = heldErrorId(); // throws if the stub has not started the run
	// The U node's relay already ADOPTED the minted id into the viewport (the
	// inflight bit remapped from the captured "" to it); the mid-run detail
	// now serves the committed U node for that id — exactly the row the stub
	// streamed (the backend mints a fresh id per message row), so the sync
	// re-renders the node the relay committed.
	const uWire2 = lastSendUWireRow();
	if (uWire2 === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[minted] = [uWire2];
	// The poll's anchor_node for the new-chat send: the committed U node
	// (uWire2) IS the anchor. The identity gate re-derives the ellipsis from
	// it on the return navigation - the send learns no run record before the
	// first real message, so the gate is the !record identity path.
	JD.state.activeGenerationAnchor[minted] = uWire2.id;
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight new-chat send's ellipsis is not in the DOM",
		);
	}

	// Navigate away (CONVA's detail still 404s in this harness — the DOM wipe
	// is what matters) and back to the minted conversation.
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
	// Seed a two-sibling assistant tree under user node u1 (the sync 404s in
	// this harness, so messageById is seeded wholesale). The active path is
	// u1 → a1; the send will commit its U node under a1 (the active leaf).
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

	// Send: the U node commits under a1 (the active leaf) and its provisional
	// ellipsis appears there — the send learns no run record before the first
	// real message, so its provisional is client-only DOM.
	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("D1 send");
	await settle();
	if (document.querySelector("#messages .in-progress") === null) {
		throw new Error(
			"precondition: the in-flight send's ellipsis is not on the send branch",
		);
	}

	// Navigate to the sibling (a1 → a2). The render-derived gate must NOT
	// re-derive the send's provisional on the sibling's tail — the ellipsis
	// position is a pure function of the send's OWN branch tail (its U node),
	// not the currently-viewed branch.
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

	// Neutralize the debounced view persist (navigateBranch is fully
	// synchronous — the assertions above have all run), then settle the held
	// run as an explicit stop (the op's finally clears the bits + ellipsis).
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

	/** @type {HTMLElement | null} op1's bubble — the identity reference. */
	let bubble1 = null;
	/** @type {number} shake-once re-triggers observed on op1's bubble. */
	let shakeAdds = 0;

	/**
	 * Assert exactly one error bubble FOR THIS FAILURE (scoped on the needle
		— unrelated residue from earlier facets may share #messages)
	 * containing exactly one in-bubble action; when op1's bubble is set,
	 * check element identity against it.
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

	// op1: a 400 → exactly one error bubble, exactly one in-bubble action.
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("D2 op1");
	if (ok1 !== false) throw new Error("a 400 send resolves false");
	await settle();
	if (!bubbleContains(needle))
		throw new Error("precondition: op1's 400 must bubble");
	bubble1 = assertOneBubbleOneAction("op1");
	// Spy on op1's bubble's classList.add to count shake-once re-triggers
	// (the wiggle's classList.add("shake-once")).
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) if (t === "shake-once") shakeAdds++;
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// op2: the SAME 400. The op-start clear HOLDS the bubble (the in-bubble
	// action included); the same-text re-issue must WIGGLE the held element —
	// un-holding it (so it survives this and future clears) and re-triggering
	// shake-once — instead of letting it fade out at expiry.
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok2 = await window.sendMessage("D2 op2");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	await wait(500); // past the 200ms grace + 200ms fade
	if (!bubbleContains(needle))
		throw new Error(
			"FAIL (D2 op2): the repeated 400's error bubble is gone — it must be wiggled (un-held), not faded",
		);
	assertOneBubbleOneAction("op2");
	if (shakeAdds !== shakesAfterOp1 + 1)
		throw new Error(
			`FAIL (D2 op2): the wiggle must re-trigger shake-once exactly once on the SAME element (adds ${shakesAfterOp1} -> ${shakeAdds})`,
		);

	// op3: a third 400 — the same bubble, the same action, one more shake
	// (no odd/even flicker, no re-creation).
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
	window.renderTree(); // wipes #messages (clearMessages)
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

	// Simulate the latent-bug trigger: the element gains a child after
	// registration, so its RENDERED text diverges from the STORED text.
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
	// Clean tree: an empty messageById/activePath puts the relayed U row ON
	// the current branch (placeRelayedRow's onCurrentBranch), and the
	// terminal re-sync's detail (midRunDetails below) re-renders and wipes
	// #messages for real. A premature error bubble (appended BEFORE
	// onGenerationTerminal) is exactly what that re-render wipes.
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
	// The terminal re-sync's detail: the relayed U row, so the sync SUCCEEDS
	// and re-renders (without it the harness 404s the seeded CONVA and
	// syncConversation would not re-render, hiding the wipe).
	st.midRunDetails[CONVA] = [u1Wire];
	// The relay: the U row (seq 1, above the attach's watermark of 0), then
	// the terminal ERROR line.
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

	// Precondition: the terminal re-sync re-rendered the U card (the re-render
	// happened, so a premature bubble would be gone).
	if (!document.querySelector(`[data-msg-id="u1"]`))
		throw new Error(
			"precondition: the terminal re-sync did not re-render the U card",
		);
	// The run-failure bubble SURVIVED the re-render: it must be appended
	// AFTER onGenerationTerminal (mirroring the stopped hint's ordering).
	if (!bubbleContains("Generation error:"))
		throw new Error(
			"FAIL (S): the run-failure bubble was wiped by the terminal re-sync re-render; it must be appended AFTER onGenerationTerminal (the stopped hint already does)",
		);
	// The record is set for ANY conversation, viewed=true (CONVA is open).
	expectRecord(
		CONVA,
		`Generation error:\nprovider exploded: ${CONVA}-boom`,
		true,
	);
});

Deno.test("U11 NC (new chat, backend down): a repeated failed send wiggles the SAME transient bubble (no stacking) - the no-open-conversation view registers under the empty key, and the next new-chat op start sweeps it per hold/grace semantics", async () => {
	resetSurfaces();
	setOpenConversation("");
	// Precondition: a genuine new-chat view (no open conversation id at all -
	// openConversationId() is null, not an empty string).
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

	// Send 1: the backend is down (a pre-stream network throw - no minted id,
	// no relayed U node, no adoption; the captured id stays ""). The degraded
	// transient bubble must be registered under the empty key (the new-chat
	// view IS the open view), so the framework can wiggle and sweep it.
	st.nextSendThrowMsg = "Failed to fetch";
	const p1 = window.sendMessage("NC send one");
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a network-throwing send resolves false");
	await settle();
	expectNoRecord("");
	bubble1 = assertOneBubble("op1");
	// Spy on send 1's bubble's classList.add to count shake-once re-triggers
	// (the wiggle's classList.add("shake-once")).
	const originalAdd = bubble1.classList.add.bind(bubble1.classList);
	bubble1.classList.add = (...tokens) => {
		for (const t of tokens) if (t === "shake-once") shakeAdds++;
		return originalAdd(...tokens);
	};
	const shakesAfterOp1 = shakeAdds;

	// Send 2: the SAME failure. The op-start clear (beginAuthoritativeOp("")
	// -> clearTransientSurfaces("")) HOLDS the bubble; the same-text re-issue
	// must WIGGLE the held element - un-holding it (so it survives past the
	// grace window) and re-triggering shake-once - instead of stacking a
	// second bare bubble.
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
	// The wiggle UN-HOLDS the bubble: it must survive past the grace + fade
	// window (a wiggle that fails to un-hold lets the expiry clock fade it).
	await wait(500); // past the 200ms grace + 200ms fade
	assertOneBubble("op2-survive");

	// The op-start clear path for the empty key: a new-chat op start performs
	// clearTransientSurfaces("") which HOLDS the bubble (armed but not
	// ticking); the op settles (event (b), clearInflightGuard) and the clock
	// arms, and the held bubble fades out (the same hold/grace semantics
	// that sweep real-conversation transients).
	w.clearTransientSurfaces("");
	if (!bubble1.isConnected)
		throw new Error(
			"FAIL (NC clear): a held new-chat transient must stay in the DOM within the grace window",
		);
	w.clearInflightGuard("");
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
	const LATE_MS = 500; // > CLEAR_GRACE_MS (200): the fixed clock cannot outlast it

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

	// Send 1: the backend is down and the transport rejection arrives LATE
	// (after CLEAR_GRACE_MS). The degraded transient bubble registers under
	// the empty key (the new-chat view IS the open view).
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

	// Send 2: the SAME late failure. The op-start clear HOLDS the bubble;
	// the re-emission arrives LATE (past any fixed grace window) and must
	// still WIGGLE the held element - un-holding it and re-triggering
	// shake-once - instead of the held bubble having faded and a fresh one
	// being appended (the flash).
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
	// The wiggle UN-HOLDS the bubble: it persists well past any grace window.
	await wait(300);
	assertOneBubble("op2-survive");
	if (fadeAdds !== 0)
		throw new Error(
			`FAIL (NCD op2-survive): the un-held wiggled bubble must never fade (fade-out-once adds: ${fadeAdds})`,
		);
});
