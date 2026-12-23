/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

import { CONVA, CONVB, setup } from "./error_guard_harness.js";
import {
	bubbleContains,
	expectNoRecord,
	expectRecordWith,
	hasErrorStatus,
	lastSendUWireRow,
	releaseHeldBranchComplete,
	releaseHeldComplete,
	releaseHeldContinueComplete,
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

Deno.test("0179 send-success: a successful send clears the held error record, and it stays cleared across navigation", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	const needle = "0179 send-facet op1 failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("0179 send facet op1");
	if (ok1 !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);
	if (!bubbleContains(needle)) {
		throw new Error("precondition: op1's 400 must bubble");
	}

	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("0179 send facet op2");
	await settle();
	const uWire = lastSendUWireRow();
	if (uWire === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[CONVA] = [uWire];

	releaseHeldComplete();
	const ok2 = await sendPromise;
	if (ok2 !== true) {
		throw new Error("the successful send must resolve true");
	}
	await settle();

	expectNoRecord(CONVA);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: the sidebar error status survived the successful send",
		);
	}
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the stale error bubble survived the successful send (the bug: held errors are infinitely persistent, never clear on success)",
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

Deno.test("0179 continue-success: a successful continue clears the held error record", async () => {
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

	const needle = "0179 continue-facet op1 failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("0179 continue facet op1");
	if (ok1 !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);
	if (!bubbleContains(needle)) {
		throw new Error("precondition: op1's 400 must bubble");
	}

	const continuePromise = window.continueRun("u1");
	await settle();
	releaseHeldContinueComplete();
	const ok2 = await continuePromise;
	if (ok2 !== true) {
		throw new Error("the successful continue must resolve true");
	}
	await settle();

	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the stale error bubble survived the successful continue",
		);
	}
});

Deno.test("0179 branch-success: a successful branch clears the held error record", async () => {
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

	const needle = "0179 branch-facet op1 failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("0179 branch facet op1");
	if (ok1 !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);
	if (!bubbleContains(needle)) {
		throw new Error("precondition: op1's 400 must bubble");
	}

	const branchPromise = window.branchMessage("a1");
	await settle();
	releaseHeldBranchComplete();
	await branchPromise;
	await settle();

	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the stale error bubble survived the successful branch",
		);
	}
});

Deno.test("0179 attach-success: a successful generation terminal on the attach stream clears the held error record", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	for (const k of Object.keys(JD.state.messageById)) {
		delete JD.state.messageById[k];
	}
	JD.state.activePath.length = 0;

	const needle = "0179 attach-facet seed failure";
	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({ details: needle });
	const ok1 = await window.sendMessage("0179 attach facet seed");
	if (ok1 !== false) {
		throw new Error("precondition: a 400 send must resolve false");
	}
	await settle();
	expectRecordWith(CONVA, needle, true);
	if (!bubbleContains(needle)) {
		throw new Error("precondition: the seed 400 must bubble");
	}

	st.midRunDetails[CONVA] = [uWireRow()];
	st.nextStreamLines = [
		`${JSON.stringify({
			conversation_id: CONVA,
			user_message_id: "u1",
			branch_viewed_child_variant: {},
			model_id: "m1",
		})}\n`,
	];
	await window.attachStream(CONVA, 0);
	await settle();

	expectNoRecord(CONVA);
	if (bubbleContains(needle)) {
		throw new Error(
			"FAIL: the stale error bubble survived the attach-stream success terminal",
		);
	}
});
