/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

import { CONVA, CONVB, setup } from "./error_guard_harness.js";
import {
	bubbleContains,
	expectNoRecord,
	expectRecordWith,
	hasErrorStatus,
	lastSendUWireRow,
	releaseHeldBranchStopped,
	releaseHeldContinueStopped,
	releaseHeldStopped,
	resetSurfaces,
	setOpenConversation,
	settle,
} from "./error_guard_helpers.js";

const st = await setup();

/** @returns {JDWireMessage} */
function uWireRow() {
	return {
		id: "u1",
		conversation_id: CONVA,
		role: "user",
		content: [{ type: "text", text: "hi" }],
		created_at: "2026-11-30T00:00:00Z",
		parent_message_id: null,
		variant: 1,
		branch_viewed_child_variant: 1,
		run_id: null,
		stop_reason: null,
		provisional: false,
		unseen: false,
	};
}

Deno.test("0179 stopped send: a stopped send clears the held error record, and it stays cleared across navigation", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	const needle = "0179 stopped-send seed failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const seedOk = await window.sendMessage("0179 stopped-send seed");
	if (seedOk !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);

	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("0179 stopped-send op2");
	await settle();
	const uWire = lastSendUWireRow();
	if (uWire === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[CONVA] = [uWire];

	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) {
		throw new Error("the stopped send must resolve false");
	}
	await settle();

	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error("FAIL: the sidebar error badge survived the stopped send");
	}
	if (bubbleContains(needle)) {
		throw new Error("FAIL: the stale error bubble survived the stopped send");
	}

	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the error record resurrected after navigate-away + back",
		);
	}
});

Deno.test("0179 stopped continue: a stopped continue clears the held error record", async () => {
	resetSurfaces();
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
	st.midRunDetails[CONVA] = [uWireRow()];

	const needle = "0179 stopped-continue seed failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const seedOk = await window.sendMessage("0179 stopped-continue seed");
	if (seedOk !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);

	const continuePromise = window.continueRun("u1");
	await settle();
	releaseHeldContinueStopped(2);
	const ok = await continuePromise;
	if (ok !== false) {
		throw new Error("the stopped continue must resolve false");
	}
	await settle();

	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sidebar error badge survived the stopped continue",
		);
	}
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the stale error bubble survived the stopped continue",
		);
	}

	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the error record resurrected after navigate-away + back",
		);
	}
});

Deno.test("0179 stopped branch: a stopped branch clears the held error record", async () => {
	resetSurfaces();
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
	st.midRunDetails[CONVA] = [uWireRow()];

	const needle = "0179 stopped-branch seed failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const seedOk = await window.sendMessage("0179 stopped-branch seed");
	if (seedOk !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);

	const branchPromise = window.branchMessage("a1");
	await settle();
	releaseHeldBranchStopped(2);
	await branchPromise;
	await settle();

	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sidebar error badge survived the stopped branch",
		);
	}
	if (bubbleContains(needle)) {
		throw new Error("FAIL: the stale error bubble survived the stopped branch");
	}

	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the error record resurrected after navigate-away + back",
		);
	}
});

Deno.test("0179 stopped attach terminal: a stopped line on the attach stream clears the held error record", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	JD.state.activePath.length = 0;

	const needle = "0179 stopped-attach seed failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const seedOk = await window.sendMessage("0179 stopped-attach seed");
	if (seedOk !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);

	st.midRunDetails[CONVA] = [uWireRow()];
	st.nextStreamLines = [`${JSON.stringify({ type: "stopped", seq: 2 })}\n`];
	await window.attachStream(CONVA, 0);
	await settle();

	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sidebar error badge survived the attach stopped terminal",
		);
	}
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the stale error bubble survived the attach stopped terminal",
		);
	}

	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the error record resurrected after navigate-away + back",
		);
	}
});

Deno.test("0179 stop press: stopping a background conversation clears the held error record and its sidebar badge", async () => {
	resetSurfaces();
	setOpenConversation(CONVB);
	st.midRunDetails[CONVA] = [uWireRow()];

	const needle = "0179 stop-press boom";
	st.nextStreamLines = [
		`${JSON.stringify({
			type: "error",
			error: needle,
			conversation_id: CONVA,
			seq: 2,
		})}\n`,
	];
	await window.attachStream(CONVA, 0);
	await settle();

	expectRecordWith(CONVA, needle, false);
	if (!hasErrorStatus(CONVA)) {
		throw new Error(
			"precondition: the unviewed error must badge the sidebar row",
		);
	}

	await window.stopGeneration(CONVA);
	await settle();

	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error("FAIL: the sidebar error badge survived the stop press");
	}

	await window.showConversation(CONVA, "");
	await settle();
	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the error record resurrected after navigate-away + back",
		);
	}
});
