/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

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

// The harness 404s unseeded GETs by design (facet C). Under the "transients
// are records" policy a failed sync is itself a transient record (latest-wins
// per convId), which would overwrite the record lifecycle these tests
// exercise. Seed empty detail overrides so the syncs succeed, mirroring
// production.
st.midRunDetails[CONVA] = [];
st.midRunDetails[CONVB] = [];

Deno.test("U11 A (not-open): an error for a non-open conversation is recorded (viewed=false) and shown on the sidebar, not bubbled", () => {
	setOpenConversation(CONVB);
	w.showRunFailure(CONVA, CONV_A_ERROR);

	expectRecord(CONVA, CONV_A_ERROR, false);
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
	if (bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: a not-open conversation's error must not bubble into the open one",
		);
	}
});

Deno.test("U11 B (open): an error for the open conversation bubbles now, is recorded viewed, and leaves the sidebar clean", () => {
	setOpenConversation(CONVB);
	w.showRunFailure(CONVB, CONV_B_ERROR);

	if (!bubbleContains(CONV_B_ERROR)) {
		throw new Error("FAIL: an open conversation's error must bubble now");
	}
	expectRecord(CONVB, CONV_B_ERROR, true);
	if (hasErrorStatus(CONVB)) {
		throw new Error(
			"FAIL: an error arriving while its conversation is the open one is viewed immediately — the sidebar must stay clean",
		);
	}
});

Deno.test("U11 C (render-on-open): opening a conversation with a record renders the bubble, marks it viewed (the sidebar error status clears), and KEEPS the record", async () => {
	expectRecord(CONVA, CONV_A_ERROR, false);
	setOpenConversation("");
	await window.showConversation(CONVA, "");

	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: opening convA must render the recorded error as a bubble",
		);
	}
	expectRecord(CONVA, CONV_A_ERROR, true);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: opening convA must clear its sidebar error status (unseen-dot semantics)",
		);
	}
});

Deno.test("U11 D (persists): the record survives navigate-away + re-open — the bubble re-renders on each open", async () => {
	expectRecord(CONVA, CONV_A_ERROR, true);
	expectRecord(CONVB, CONV_B_ERROR, true);

	await window.showConversation(CONVB, "");
	if (!bubbleContains(CONV_B_ERROR)) {
		throw new Error(
			"FAIL: re-opening convB must re-render its recorded error as a bubble (it persists across navigation)",
		);
	}
	expectRecord(CONVB, CONV_B_ERROR, true);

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
	expectRecord(CONVA, CONV_A_ERROR, true);
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error("precondition: convA's error bubble is not in the DOM");
	}
	await window.forkConversation("u1");

	expectRecord(CONVA, CONV_A_ERROR, true);
	if (!bubbleContains(CONV_A_ERROR)) {
		throw new Error(
			"FAIL: the op-start clear must HOLD the rendered record error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: a viewed record must not show a sidebar error status",
		);
	}
	expectRecord(CONVB, CONV_B_ERROR, true);

	await wait(500);
	expectNoRecord(CONVA);
	if (document.querySelector(".conversation-error-bubble") !== null) {
		throw new Error(
			"FAIL: after the grace window the op-start clear must leave no error bubble in the live DOM",
		);
	}
});

Deno.test("U11 F (DOM clear): clearRunFailure HOLDS the rendered error bubble (grace); other stray bubble types are untouched; after the grace window the bubble fades and the record is deleted with it", async () => {
	expectNoRecord(CONVA);
	setOpenConversation(CONVA);

	const gray = "U11-F gray notice";
	w.showHint(gray);
	window.appendTurnDiagnostic([["n1", 1]], new Error("diag-boom-F"));
	const err = "Generation error: convA-boom-F";
	w.showRunFailure(CONVA, err);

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

	w.clearRunFailure(CONVA);

	if (!bubbleContains(err)) {
		throw new Error(
			"FAIL: clearRunFailure must HOLD the rendered error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}
	expectRecord(CONVA, err, true);
	if (!bubbleContains(gray)) {
		throw new Error("FAIL: the gray notice stray must survive the clear");
	}
	if (document.querySelector(".render-diagnostic") === null) {
		throw new Error("FAIL: the render-diagnostic stray must survive the clear");
	}

	w.armHoldExpiry(CONVA);
	await wait(500);
	if (bubbleContains(err)) {
		throw new Error(
			"FAIL: the held record bubble must fade after the grace window",
		);
	}
	expectNoRecord(CONVA);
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
	expectNoRecord(CONVA);
	setOpenConversation(CONVB);
	const err = "Generation error: convA-boom-G";
	w.showRunFailure(CONVA, err);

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
	if (bubbleContains(err)) {
		throw new Error("FAIL: a not-open conversation's error must not bubble");
	}
});

Deno.test("U11 H (sibling switch): navigateBranch (the real entry point) clears the record, the rendered bubble, and the sidebar - held at the switch, armed immediately, faded after the grace window - scoped to the switched conversation", async () => {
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

	setOpenConversation(CONVA);
	window.renderTree();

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

	window.navigateBranch("a1", 1);

	const last = JD.state.activePath.at(-1);
	if (last?.[0] !== "a2" || last[1] !== 2) {
		throw new Error(
			`FAIL: navigateBranch did not switch to the sibling (activePath tail: ${JSON.stringify(last)})`,
		);
	}

	expectRecord(CONVA, errA, true);
	if (!bubbleContains(errA)) {
		throw new Error(
			"FAIL: the sibling switch must HOLD the rendered record error bubble (not destroy it) - a same-op failure re-emit must wiggle it in place",
		);
	}

	expectRecord(CONVB, errB, false);
	if (statusOf(CONVB).title !== errB) {
		throw new Error(
			`FAIL: the sibling switch must not touch convB's sidebar status (got ${JSON.stringify(statusOf(CONVB).title)})`,
		);
	}

	window.cancelViewFlush();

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
	if (statusOf(CONVB).title !== errB) {
		throw new Error(
			`FAIL: the sibling switch must not touch convB's sidebar status after the grace window (got ${JSON.stringify(statusOf(CONVB).title)})`,
		);
	}
});

Deno.test("U11 I (new chat, navigated away): a failed NEW chat records (viewed=false) against the REAL minted id — sidebar error status, no bubble in the different open viewport", async () => {
	window.createNewConversation();
	await settle();
	if (st.heldError !== null) {
		throw new Error("precondition: no run in flight before the send");
	}

	const sendPromise = window.sendMessage("hello new chat");
	await settle();
	const minted = heldErrorId();
	st.firstMintedId = minted;

	await window.showConversation(CONVA, "");

	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();

	expectRecordWith(minted, `provider exploded: ${minted}-boom`, false);
	expectNoRecord("");

	if (bubbleContains(`${minted}-boom`)) {
		throw new Error(
			"FAIL: a failed new chat's error must not bubble into a different open viewport",
		);
	}

	if (!hasErrorStatus(minted)) {
		throw new Error(
			`FAIL: the minted conversation's sidebar row must show the recorded-error status over the unseen dot (classes: ${statusOf(minted).className})`,
		);
	}
});

Deno.test("U11 J (new chat, stay put): a failed NEW chat adopts the minted id into the viewport, bubbles the error there, and records viewed", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("hello again");
	await settle();
	const minted = heldErrorId();

	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();

	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput.value !== minted) {
		throw new Error(
			`FAIL: the viewport must adopt the minted id (got ${JSON.stringify(convIdInput.value)}, want ${JSON.stringify(minted)})`,
		);
	}
	if (!bubbleContains(`${minted}-boom`)) {
		throw new Error(
			"FAIL: a failed new chat's error must bubble into the new conversation's viewport (the adopted one)",
		);
	}
	expectRecordWith(minted, `provider exploded: ${minted}-boom`, true);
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
	expectRecordWith(
		st.firstMintedId,
		`provider exploded: ${st.firstMintedId}-boom`,
		false,
	);

	await window.showConversation(st.firstMintedId, "");
	await settle();

	if (!bubbleContains(`${st.firstMintedId}-boom`)) {
		throw new Error(
			"FAIL: opening the failed new chat must render its recorded error as a bubble",
		);
	}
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

Deno.test("U11 a (stay put): a NEW chat ADOPTS the minted id into the viewport as soon as the U node is relayed (before any terminal line)", async () => {
	window.createNewConversation();
	await settle();
	if (st.heldError !== null) {
		throw new Error("precondition: no run in flight before the send");
	}

	const sendPromise = window.sendMessage("stay put a");
	await settle();
	const minted = heldErrorId();

	const convIdInput = /** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	);
	if (convIdInput.value !== minted) {
		throw new Error(
			`FAIL: the viewport must eagerly adopt the minted id on the U node (got ${JSON.stringify(convIdInput.value)}, want ${JSON.stringify(minted)})`,
		);
	}

	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 b (stay put): a NEW chat shows the Stop button (the in-flight generation is keyed to the adopted id)", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("stay put b");
	await settle();

	const sendBtn = /** @type {HTMLButtonElement} */ (
		document.getElementById("send-btn")
	);
	if (sendBtn.innerText !== "Stop" || sendBtn.disabled !== false) {
		throw new Error(
			`FAIL: a new chat in flight must show an enabled Stop button (got text=${JSON.stringify(sendBtn.innerText)}, disabled=${sendBtn.disabled})`,
		);
	}

	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
});

Deno.test("U11 c (stay put): stopping a NEW chat syncs the ADOPTED (minted) id, not the captured empty id", async () => {
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("stay put c");
	await settle();
	const minted = heldErrorId();
	const syncCountBefore = st.syncRequests.length;

	await window.stopGeneration(minted);
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();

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
