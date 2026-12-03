/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

/**
 * error_guard_record_test.js — U11 record facets A-K + the
 * STOP-path a/b/c: the live-only record lifecycle (record,
 * show-on-open, clear on the next edit in the conversation).
 */

import {
	CONV_A_ERROR,
	CONV_B_ERROR,
	CONVA,
	CONVB,
	setup,
} from "./error_guard_harness.js";
import {
	bubbleContains,
	expectNoRecord,
	expectRecord,
	expectRecordWith,
	hasErrorStatus,
	heldErrorId,
	releaseHeldError,
	releaseHeldStopped,
	setOpenConversation,
	settle,
	statusOf,
	w,
	wait,
} from "./error_guard_helpers.js";

const st = await setup();

Deno.test("U11 A (not-open): an error for a non-open conversation is recorded (viewed=false) and shown on the sidebar, not bubbled", () => {
	// convB is open; the error belongs to convA (not open).
	setOpenConversation(CONVB);
	w.showRunFailure(CONVA, CONV_A_ERROR);

	// Recorded in shared state (the live-only record, not viewed yet).
	expectRecord(CONVA, CONV_A_ERROR, false);
	// The sidebar row shows the error status, with the raw text as a tooltip.
	const status = statusOf(CONVA);
	if (!status.classList.contains("conv-status-error")) {
		throw new Error(
			`FAIL: convA's sidebar row should show the error status (classes: ${status.className})`,
		);
	}
	if (status.title !== CONV_A_ERROR) {
		throw new Error(
			`FAIL: the tooltip carries the raw error text (got ${JSON.stringify(status.title)})`,
		);
	}
	// No bubble dropped into the (convB) open conversation.
	if (bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: a not-open conversation's error must not bubble into the open one",
		);
	}
});

Deno.test("U11 B (open): an error for the open conversation bubbles now, is recorded viewed, and leaves the sidebar clean", () => {
	// convB is open; the error belongs to convB (open) → render now AND record.
	setOpenConversation(CONVB);
	w.showRunFailure(CONVB, CONV_B_ERROR);

	// Rendered as a red bubble in the open conversation.
	if (!bubbleContains(CONV_B_ERROR)) {
		throw new Error("FAIL: an open conversation's error must bubble now");
	}
	// ALSO recorded — and marked viewed immediately (the user is looking at
	// it, so the sidebar stays clean: unseen-dot semantics).
	expectRecord(CONVB, CONV_B_ERROR, true);
	if (hasErrorStatus(CONVB)) {
		throw new Error(
			"FAIL: an error arriving while its conversation is the open one is viewed immediately — the sidebar must stay clean",
		);
	}
});

Deno.test("U11 C (render-on-open): opening a conversation with a record renders the bubble, marks it viewed (the sidebar error status clears), and KEEPS the record", async () => {
	// Precondition: facet A recorded convA's error (not viewed; never cleared).
	expectRecord(CONVA, CONV_A_ERROR, false);
	// Unselect (no conversation open), then open convA through the REAL path.
	setOpenConversation("");
	await window.showConversation(CONVA, "");

	// The recorded error was rendered as a bubble (the rerenderRunFailure path).
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: opening convA must render the recorded error as a bubble",
		);
	}
	// The record is KEPT (the error persists across navigation) and now
	// viewed (opening counts as viewed — unseen-dot semantics).
	expectRecord(CONVA, CONV_A_ERROR, true);
	// The sidebar error status CLEARED on open (the user is looking at it).
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: opening convA must clear its sidebar error status (unseen-dot semantics)",
		);
	}
});

Deno.test("U11 D (persists): the record survives navigate-away + re-open — the bubble re-renders on each open", async () => {
	// Preconditions: convA is open (facet C) with its record kept (viewed);
	// convB has its record from facet B (recorded while convB was open).
	expectRecord(CONVA, CONV_A_ERROR, true);
	expectRecord(CONVB, CONV_B_ERROR, true);

	// Navigate away (convA → convB): convB's recorded error — which happened
	// while convB was open — must re-render as a bubble on this open.
	await window.showConversation(CONVB, "");
	if (!bubbleContains(CONV_B_ERROR)) {
		throw new Error(
			"FAIL: re-opening convB must re-render its recorded error as a bubble (it persists across navigation)",
		);
	}
	// Opening convB did not delete convB's record.
	expectRecord(CONVB, CONV_B_ERROR, true);

	// Navigate back (convB → convA): convA's bubble re-renders on re-open, and
	// BOTH records still exist — navigation never clears.
	await window.showConversation(CONVA, "");
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: re-opening convA must re-render its recorded error as a bubble (it persists across navigation)",
		);
	}
	expectRecord(CONVA, CONV_A_ERROR, true);
	expectRecord(CONVB, CONV_B_ERROR, true);
});

Deno.test("U11 E (edit-op clear): the next edit operation in the conversation (real forkConversation) clears the record, the rendered bubble, and the sidebar - held at op start, faded after the grace window", async () => {
	// Precondition: convA is open (facet D) with its record kept (viewed) and
	// its error rendered as a live bubble.
	expectRecord(CONVA, CONV_A_ERROR, true);
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error("precondition: convA's error bubble is not in the DOM");
	}
	// Drive the REAL fork entry point (an edit operation in convA). The
	// operation-start clear HOLDS the record bubble (it is not destroyed - a
	// same-op failure re-emit would wiggle it in place); the fork then 404s
	// on the stub (its response arms the held clocks, event (a); HTTP
	// rejection - showError only, no re-record), so the held record fades
	// after the grace window and its record is deleted with it.
	await window.forkConversation("u1");

	// The record SURVIVES the op start (held, not destroyed) - the wiggle
	// contract: a same-op failure re-emit must find it.
	expectRecord(CONVA, CONV_A_ERROR, true);
	// The rendered RECORD error bubble (CONV_A_ERROR) is STILL in the live
	// DOM (held, not destroyed).
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: the op-start clear must HOLD the rendered record error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}
	// The sidebar error status stays clean (the record is viewed).
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: a viewed record must not show a sidebar error status",
		);
	}
	// The clear is scoped to the operated-on conversation: convB's record
	// survives.
	expectRecord(CONVB, CONV_B_ERROR, true);

	// The held record (and the held transient-errors from the facet-D opens)
	// fade after the grace window (the fork's 404 response armed the clocks,
	// event (a)); the record is deleted with its bubble. After grace the
	// live DOM carries no .conversation-error-bubble at all.
	await wait(500);
	expectNoRecord(CONVA);
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: after the grace window the op-start clear must leave no error bubble in the live DOM",
		);
	}
});

Deno.test("U11 F (DOM clear): clearRunFailure HOLDS the rendered error bubble (grace); other stray bubble types are untouched; after the grace window the bubble fades and the record is deleted with it", async () => {
	// Precondition: facet E cleared convA's record.
	expectNoRecord(CONVA);
	setOpenConversation(CONVA);

	// Seed the live DOM with three stray bubble types: the gray neutral
	// notice, a render diagnostic, and (via the public path) the red error.
	const gray = "U11-F gray notice";
	w.showHint(gray);
	window.appendTurnDiagnostic([["n1", 1]], new Error("diag-boom-F"));
	const err = "Generation error: convA-boom-F";
	w.showRunFailure(CONVA, err);

	// All three stray types are present; the error was recorded viewed (open).
	if (!bubbleContains(gray)) {
		throw new Error("precondition: the gray notice stray is missing");
	}
	const diag = /** @type {HTMLElement | null} */ (
		document.querySelector(".render-diagnostic")
	);
	if (!diag?.textContent.includes("diag-boom-F")) {
		throw new Error("precondition: the render-diagnostic stray is missing");
	}
	if (!bubbleContains(err)) {
		throw new Error("precondition: the error bubble is missing");
	}
	expectRecord(CONVA, err, true);

	// Clear through the public entry point: the record bubble is HELD, not
	// destroyed (a same-op failure re-emit must find it); the record
	// survives with it; the other stray types are untouched.
	w.clearRunFailure(CONVA);

	if (!bubbleContains(err)) {
		throw new Error(
			"FAIL: clearRunFailure must HOLD the rendered error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}
	expectRecord(CONVA, err, true);
	// The other stray types are UNTOUCHED.
	if (!bubbleContains(gray)) {
		throw new Error("FAIL: the gray notice stray must survive the clear");
	}
	if (document.querySelector(".render-diagnostic") === null) {
		throw new Error("FAIL: the render-diagnostic stray must survive the clear");
	}

	// The hold is armed when the re-emission is ruled out (here: directly,
	// as the op's settle would do - event (b)); the held record then fades
	// after the grace window, and its record is deleted with it (the state
	// follows the surface's lifecycle).
	w.armHoldExpiry(CONVA);
	await wait(500);
	if (bubbleContains(err)) {
		throw new Error(
			"FAIL: the held record bubble must fade after the grace window",
		);
	}
	expectNoRecord(CONVA);
	// The gray hint was never held by clearRunFailure (it is not a record);
	// it must still be here, untouched.
	if (!bubbleContains(gray)) {
		throw new Error(
			"FAIL: the gray notice stray must survive the record clear + grace",
		);
	}
	if (document.querySelector(".render-diagnostic") === null) {
		throw new Error(
			"FAIL: the render-diagnostic stray must survive the record clear + grace",
		);
	}
});

Deno.test("U11 G (re-show): a new error for a not-yet-viewed conversation (re)shows the sidebar error status", () => {
	// Precondition: facet F cleared convA's record.
	expectNoRecord(CONVA);
	// convA is not the open one anymore.
	setOpenConversation(CONVB);
	const err = "Generation error: convA-boom-G";
	w.showRunFailure(CONVA, err);

	// Recorded not-viewed (convA is not open) → the sidebar status shows again.
	expectRecord(CONVA, err, false);
	const status = statusOf(CONVA);
	if (!status.classList.contains("conv-status-error")) {
		throw new Error(
			`FAIL: a new error for a not-yet-viewed conversation must (re)show the sidebar error status (classes: ${status.className})`,
		);
	}
	if (status.title !== err) {
		throw new Error(
			`FAIL: the tooltip carries the raw error text (got ${JSON.stringify(status.title)})`,
		);
	}
	// Not open → no bubble.
	if (bubbleContains(err)) {
		throw new Error("FAIL: a not-open conversation's error must not bubble");
	}
});

Deno.test("U11 H (sibling switch): navigateBranch (the real entry point) clears the record, the rendered bubble, and the sidebar - held at the switch, armed immediately, faded after the grace window - scoped to the switched conversation", async () => {
	// Seed a two-sibling assistant tree under user node u1. The sync 404s in
	// this harness, so messageById is empty — seeding is safe wholesale.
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

	// convA is the open conversation.
	setOpenConversation(CONVA);
	window.renderTree();

	// convA (open) has a recorded error rendered as a bubble; convB (not
	// open) has a fresh unviewed one (sidebar status shown) — the scoping
	// witness that must survive the switch.
	const errA = "Generation error: convA-boom-H";
	w.showRunFailure(CONVA, errA);
	const errB = "Generation error: convB-boom-H";
	w.showRunFailure(CONVB, errB);
	expectRecord(CONVA, errA, true);
	expectRecord(CONVB, errB, false);
	if (!bubbleContains(errA)) {
		throw new Error("precondition: convA's error bubble is not in the DOM");
	}
	if (!hasErrorStatus(CONVB)) {
		throw new Error("precondition: convB's unviewed error status is missing");
	}

	// Drive the REAL entry point: switch a1 → a2 (the next sibling).
	window.navigateBranch("a1", 1);

	// The switch actually happened (a2 is now the active leaf).
	const last = JD.state.activePath.at(-1);
	if (last?.[0] !== "a2" || last[1] !== 2) {
		throw new Error(
			`FAIL: navigateBranch did not switch to the sibling (activePath tail: ${JSON.stringify(last)})`,
		);
	}

	// The switch HOLDS the record bubble (not destroyed) and the record
	// survives - the wiggle contract: a same-op failure re-emit must find it.
	expectRecord(CONVA, errA, true);
	if (!bubbleContains(errA)) {
		throw new Error(
			"FAIL: the sibling switch must HOLD the rendered record error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}

	// Scoped: convB's unviewed record + status survive the switch.
	expectRecord(CONVB, errB, false);
	if (statusOf(CONVB).title !== errB) {
		throw new Error(
			`FAIL: the sibling switch must not touch convB's sidebar status (got ${JSON.stringify(statusOf(CONVB).title)})`,
		);
	}

	// Neutralize the debounced view persist (500 ms PUT, which 404s on the
	// stub) BEFORE the wait below, so its stray error bubble cannot land
	// mid-wait.
	window.cancelViewFlush();

	// navigateBranch arms the held clocks immediately (no op follows), so
	// after the grace window: the bubble is gone, the record deleted with it,
	// the sidebar status clean.
	await wait(500);
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: after the grace window the sibling switch must leave no error bubble in the live DOM",
		);
	}
	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sibling switch must clear the switched conversation's sidebar error status",
		);
	}
	// convB's unviewed status still shows after the grace window.
	if (statusOf(CONVB).title !== errB) {
		throw new Error(
			`FAIL: the sibling switch must not touch convB's sidebar status after the grace window (got ${JSON.stringify(statusOf(CONVB).title)})`,
		);
	}
});

Deno.test("U11 I (new chat, navigated away): a failed NEW chat records (viewed=false) against the REAL minted id — sidebar error status, no bubble in the different open viewport", async () => {
	// The real new-conversation entry point: #current-conversation-id empty,
	// the tree reset, the request body's conversation_id null.
	window.createNewConversation();
	await settle();
	if (st.heldError !== null) {
		throw new Error("precondition: no run in flight before the send");
	}

	// Send from the new-conversation state through the REAL entry point. The
	// stub mints the id and streams the U node immediately, holding the
	// ERROR line.
	const sendPromise = window.sendMessage("hello new chat");
	await settle();
	const minted = heldErrorId(); // throws if the stub has not started the run
	st.firstMintedId = minted;

	// Navigate to a DIFFERENT conversation before the error line arrives —
	// the viewport at error-line processing time is not the new chat.
	await window.showConversation(CONVA, "");

	// Now the run fails.
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle(); // the finally's refetch chain (the sidebar row appears)

	// (a) The U11 record exists keyed to the REAL minted id (not the empty
	// captured id), not viewed (the user is not looking at the new chat).
	expectRecordWith(minted, `provider exploded: ${minted}-boom`, false);
	expectNoRecord("");

	// (b) NO bubble in the (CONVA) open viewport: the error text must not be
	// in the DOM (the old bug dropped it into the then-current view).
	if (bubbleContains(`${minted}-boom`)) {
		throw new Error(
			"FAIL: a failed new chat's error must not bubble into a different open viewport",
		);
	}

	// The sidebar row for the minted conversation shows the RECORD-ERROR
	// status — it takes precedence over the row's unseen (blue) dot.
	if (!hasErrorStatus(minted)) {
		throw new Error(
			`FAIL: the minted conversation's sidebar row must show the recorded-error status over the unseen dot (classes: ${statusOf(minted).className})`,
		);
	}
});

Deno.test("U11 J (new chat, stay put): a failed NEW chat adopts the minted id into the viewport, bubbles the error there, and records viewed", async () => {
	// The real new-conversation entry point again (facet I left CONVA open).
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("hello again");
	await settle();
	const minted = heldErrorId(); // throws if the stub has not started the run

	// STAY PUT: no navigation between the U node and the error line — the
	// new view is still the open viewport at error-line time.
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();

	// The catch arm ADOPTED the minted id into the viewport (the
	// success-path adoption's mirror).
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput.value !== minted) {
		throw new Error(
			`FAIL: the viewport must adopt the minted id (got ${JSON.stringify(convIdInput.value)}, want ${JSON.stringify(minted)})`,
		);
	}
	// (d) The error bubbled into the (adopted) new viewport…
	if (!bubbleContains(`${minted}-boom`)) {
		throw new Error(
			"FAIL: a failed new chat's error must bubble into the new conversation's viewport (the adopted one)",
		);
	}
	// …and the record exists, viewed (the user is looking at it).
	expectRecordWith(minted, `provider exploded: ${minted}-boom`, true);
	// Viewed → the sidebar error status is absent (the row's unseen dot shows
	// instead — the record no longer takes precedence).
	if (hasErrorStatus(minted)) {
		throw new Error(
			"FAIL: a viewed record must not show the sidebar error status",
		);
	}
});

Deno.test("U11 K (new chat, render-on-open): opening the failed NEW chat renders the recorded bubble, marks it viewed, and clears the sidebar error status", async () => {
	if (!st.firstMintedId) {
		throw new Error("precondition: facet I must have minted a conversation");
	}
	// The record is unviewed (facet I: the user had navigated away).
	expectRecordWith(
		st.firstMintedId,
		`provider exploded: ${st.firstMintedId}-boom`,
		false,
	);

	// Open the new conversation through the REAL path.
	await window.showConversation(st.firstMintedId, "");
	await settle();

	// (c) The recorded error rendered as a bubble…
	if (!bubbleContains(`${st.firstMintedId}-boom`)) {
		throw new Error(
			"FAIL: opening the failed new chat must render its recorded error as a bubble",
		);
	}
	// …viewed now (the sidebar error status CLEARS — unseen-dot semantics)…
	expectRecordWith(
		st.firstMintedId,
		`provider exploded: ${st.firstMintedId}-boom`,
		true,
	);
	if (hasErrorStatus(st.firstMintedId)) {
		throw new Error(
			"FAIL: opening the conversation must clear its sidebar error status",
		);
	}
});

// --- The STOP-path facets (eager adoption, stay put) -------------------------
// For a NEW chat the captured id is ""; the minted id only surfaces on the
// relayed U node (row.conversation_id). These facets drive the run far enough
// that the U node is relayed (so the eager adoption fires in onMessage) but the
// terminal line is still held, and assert the minted id was adopted into the
// viewport — the precondition for the Stop path working on a new chat.

Deno.test("U11 a (stay put): a NEW chat ADOPTS the minted id into the viewport as soon as the U node is relayed (before any terminal line)", async () => {
	window.createNewConversation();
	await settle();
	if (st.heldError !== null) {
		throw new Error("precondition: no run in flight before the send");
	}

	const sendPromise = window.sendMessage("stay put a");
	await settle(); // the U node is relayed → onMessage (eager adoption)
	const minted = heldErrorId(); // throws if the stub has not started the run

	// The minted id was adopted into the viewport (the input the Stop path
	// reads via openConversationId). RED before the fix: the input is still "".
	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput.value !== minted) {
		throw new Error(
			`FAIL: the viewport must eagerly adopt the minted id on the U node (got ${JSON.stringify(convIdInput.value)}, want ${JSON.stringify(minted)})`,
		);
	}

	// Cleanup: resolve the run (the stopped arm) so the finally's state
	// teardown runs before the next facet.
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 b (stay put): a NEW chat shows the Stop button (the in-flight generation is keyed to the adopted id)", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("stay put b");
	await settle(); // the U node is relayed → onMessage (eager adoption)

	// The Stop button is visible and clickable: openConversationId() returns the
	// adopted (non-null) id and isConversationGenerating(adopted) is true (the
	// in-flight generation was remapped onto it). RED before the fix: the
	// button reads "Send" (open id is "" → null → not generating).
	const sendBtn = /** @type {HTMLButtonElement} */ (
		document.getElementById("send-btn")
	);
	if (sendBtn.innerText !== "Stop" || sendBtn.disabled !== false) {
		throw new Error(
			`FAIL: a new chat in flight must show an enabled Stop button (got text=${JSON.stringify(sendBtn.innerText)}, disabled=${sendBtn.disabled})`,
		);
	}

	// Cleanup.
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 c (stay put): stopping a NEW chat syncs the ADOPTED (minted) id, not the captured empty id", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("stay put c");
	await settle(); // the U node is relayed → onMessage (eager adoption)
	const minted = heldErrorId();
	const syncCountBefore = st.syncRequests.length;

	// Stop through the REAL entry point (the Stop button's handler): the
	// backend drops the generation, the stream's `stopped` line arrives (held
	// until releaseHeldStopped), and sendMessage's stopped arm syncs the
	// conversation.
	await window.stopGeneration(minted);
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();

	// The stopped arm's sync hit the ADOPTED (minted) id — not the captured ""
	// (which would issue a buggy GET /conversations/ and fail to sync). RED
	// before the fix: the syncs contain "" (the captured id), not the minted id.
	// Note: each sync pushes BOTH the detail id and the applications sub-fetch id
	// (e.g. "<id>" and "<id>/applications"), so assert membership, not at(-1).
	if (st.syncRequests.length <= syncCountBefore) {
		throw new Error(
			"FAIL: the stopped arm issued no /conversations/:id sync (the run's terminal did not reach the stopped arm)",
		);
	}
	if (!st.syncRequests.includes(minted)) {
		throw new Error(
			`FAIL: the stopped arm must sync the adopted minted id (syncs: ${JSON.stringify(st.syncRequests)}, want to include ${JSON.stringify(minted)})`,
		);
	}
});
