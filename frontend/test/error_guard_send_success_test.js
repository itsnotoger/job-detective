/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

import { CONVA, setup } from "./error_guard_harness.js";
import {
	bubbleContains,
	expectRecordWith,
	lastSendUWireRow,
	releaseHeldBranchComplete,
	releaseHeldComplete,
	releaseHeldContinueStopped,
	resetSurfaces,
	setOpenConversation,
	settle,
} from "./error_guard_helpers.js";

const st = await setup();

Deno.test("lever B (0105): send-success tail with failing PUT /view keeps the persist-failure record visible in the open conversation", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	// Consume-once failure for the view flush: production 400s a PUT
	// /view whose bvcv is missing branching-point entries.
	st.nextViewFailStatus = 400;
	st.nextViewFailBody = JSON.stringify({
		error:
			"branch_viewed_child_variant is missing entries for branching-point node(s)",
	});

	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("lever B probe");
	await settle();

	// Seed the mid-run detail so the tail's syncConversation GET succeeds
	// and renders the path: renderTree's clearMessages is the wipe under
	// test. An unseeded GET 404s and syncConversation early-returns
	// before the wipe, which would mask the exposure.
	const uWire = lastSendUWireRow();
	if (uWire === null) {
		throw new Error(
			"precondition: the stub has not streamed the send's U node",
		);
	}
	st.midRunDetails[CONVA] = [uWire];

	releaseHeldComplete();
	const ok = await sendPromise;
	if (ok !== true) {
		throw new Error(
			"precondition: the successful send must resolve true (the success tail must run)",
		);
	}

	// The record itself is written regardless of the bubble:
	// showTransientError records against the open conversation,
	// viewed:true.
	expectRecordWith(
		CONVA,
		"Failed to persist branch navigation (HTTP 400)",
		true,
	);

	// THE EXPOSURE (lever B): the tail's syncConversation renders the
	// authoritative tree, and renderTree's clearMessages wipes the bubble
	// the failing PUT /view appended. While the conversation stays open,
	// the viewed:true record suppresses the sidebar status, so the bubble
	// is the only signal - it must survive the success tail, not be
	// silently dropped.
	if (!bubbleContains("Failed to persist branch navigation (HTTP 400)")) {
		throw new Error(
			"FAIL: the persist-failure bubble is absent from the DOM after the send-success tail - the tail's syncConversation renderTree wipe destroyed it and nothing re-emitted the viewed:true record",
		);
	}
});

/**
 * The U-node wire row served as the seeded mid-run detail. Production
 * carries the U node (run_id null) in the detail mid-run; seeding it makes
 * each tail's syncConversation GET succeed and render the path, so
 * renderTree's clearMessages runs - that wipe is the exposure under test.
 * An unseeded GET 404s and syncConversation early-returns before the wipe,
 * which would mask the exposure.
 *
 * @returns {JDWireMessage}
 */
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

Deno.test("lever B (0105): continue-stopped tail with failing PUT /view keeps the persist-failure record visible in the open conversation", async () => {
	resetSurfaces();
	// Seed a user leaf so continueRun can address the run to continue (the
	// late-test seeding pattern: a U node with run_id null is continuable).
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

	// Consume-once failure for the view flush: production 400s a PUT
	// /view whose bvcv is missing branching-point entries.
	st.nextViewFailStatus = 400;
	st.nextViewFailBody = JSON.stringify({
		error:
			"branch_viewed_child_variant is missing entries for branching-point node(s)",
	});

	const continuePromise = window.continueRun("u1");
	await settle();

	// Release the stopped terminal: readRunResponse raises RunStoppedError,
	// driving the catch's persist-first tail.
	releaseHeldContinueStopped(2);
	const ok = await continuePromise;
	if (ok !== false) {
		throw new Error(
			"precondition: the stopped continue must resolve false (the RunStoppedError catch must run)",
		);
	}

	// The record itself is written regardless of the bubble:
	// showTransientError records against the open conversation, viewed:true.
	expectRecordWith(
		CONVA,
		"Failed to persist branch navigation (HTTP 400)",
		true,
	);

	// THE EXPOSURE (lever B): the catch's syncConversation renders the
	// authoritative tree, and renderTree's clearMessages wipes the bubble
	// the failing PUT /view appended. The viewed:true record suppresses the
	// sidebar status, so the bubble is the only signal - it must survive.
	if (!bubbleContains("Failed to persist branch navigation (HTTP 400)")) {
		throw new Error(
			"FAIL: the persist-failure bubble is absent from the DOM after the continue-stopped tail - the catch's syncConversation renderTree wipe destroyed it and nothing re-emitted the viewed:true record",
		);
	}
});

Deno.test("lever B (0105): branch-success tail with failing PUT /view keeps the persist-failure record visible in the open conversation", async () => {
	resetSurfaces();
	// Seed a user node + one assistant leaf (with a run) so branchMessage
	// can address the run to branch from (the late-test seeding pattern).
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

	// Consume-once failure for the view flush: production 400s a PUT
	// /view whose bvcv is missing branching-point entries.
	st.nextViewFailStatus = 400;
	st.nextViewFailBody = JSON.stringify({
		error:
			"branch_viewed_child_variant is missing entries for branching-point node(s)",
	});

	const branchPromise = window.branchMessage("a1");
	await settle();

	// Complete the branch stream with the typeless terminal: readRunResponse
	// resolves it, driving branchMessage's success tail.
	releaseHeldBranchComplete();
	await branchPromise;

	// The record itself is written regardless of the bubble:
	// showTransientError records against the open conversation, viewed:true.
	expectRecordWith(
		CONVA,
		"Failed to persist branch navigation (HTTP 400)",
		true,
	);

	// THE EXPOSURE (lever B): the tail's syncConversation renders the
	// authoritative tree, and renderTree's clearMessages wipes the bubble
	// the failing PUT /view appended. The viewed:true record suppresses the
	// sidebar status, so the bubble is the only signal - it must survive.
	if (!bubbleContains("Failed to persist branch navigation (HTTP 400)")) {
		throw new Error(
			"FAIL: the persist-failure bubble is absent from the DOM after the branch-success tail - the tail's syncConversation renderTree wipe destroyed it and nothing re-emitted the viewed:true record",
		);
	}
});
