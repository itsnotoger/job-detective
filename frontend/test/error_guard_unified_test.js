/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

import { CONVA, CONVB, setup } from "./error_guard_harness.js";
import {
	bubbleContains,
	expectNoRecord,
	expectRecord,
	expectRecordWith,
	hasErrorStatus,
	releaseHeldBranch,
	releaseHeldContinue,
	releaseHeldError,
	releaseHeldStopped,
	resetSurfaces,
	setOpenConversation,
	settle,
	w,
	wait,
} from "./error_guard_helpers.js";

const st = await setup();

Deno.test("U11 L (clear triggers): an authoritative op start clears ALL transient surfaces + the record, then a fresh failure re-records", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	const hint = "U11-L hint";
	const transient = "U11-L transient";
	const runFail = "U11-L run failure";

	w.showHint(hint);
	w.showTransientError(transient);
	w.showTransientError("U11-L 400", {
		label: "Show validation",
		title:
			"Inspect this conversation for violations (validate) and read their solutions",
		onclick: () => window.openValidation(),
	});
	await window.openValidation();
	w.showRunFailure(CONVA, runFail);

	if (!bubbleContains(hint))
		throw new Error("precondition: hint surface missing");
	if (!bubbleContains(transient))
		throw new Error("precondition: transient-error surface missing");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") ===
		null
	)
		throw new Error("precondition: the in-bubble validation action missing");
	if (!document.querySelector(".validation-panel"))
		throw new Error("precondition: validation panel missing");
	if (!bubbleContains(runFail))
		throw new Error("precondition: run-failure bubble missing");
	expectRecord(CONVA, runFail, true);

	st.nextSendConvId = CONVA;
	const sendPromise = window.sendMessage("U11-L trigger");
	await wait(500);
	if (bubbleContains(hint))
		throw new Error("FAIL: op start must clear the hint surface");
	if (bubbleContains(transient))
		throw new Error("FAIL: op start must clear the transient-error surface");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") !==
		null
	)
		throw new Error(
			"FAIL: op start must clear the in-bubble validation action",
		);
	if (document.querySelector(".validation-panel"))
		throw new Error("FAIL: op start must clear the validation panel");
	if (bubbleContains(runFail))
		throw new Error("FAIL: op start must clear the run-failure bubble");
	expectRecord(CONVA, runFail, true);

	await settle();
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();
	expectRecordWith(CONVA, "provider exploded: convA-boom", true);
	if (!bubbleContains("provider exploded: convA-boom"))
		throw new Error("FAIL: the fresh failure must re-render its bubble");

	await wait(500);
	if (bubbleContains(runFail))
		throw new Error("FAIL: the old run-failure bubble must not reappear");
	expectRecordWith(CONVA, "provider exploded: convA-boom", true);
});

Deno.test("U11 L2 (deleteMessage keeps records): transients are persistent records now - a non-generation op-start KEEPS the transient bubble, and the delete failure's record overwrites the run-failure record (latest wins)", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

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

	const transient = "U11-L2 transient";
	const hint = "U11-L2 hint";
	const runFail = "U11-L2 run failure";
	w.showTransientError(transient);
	w.showHint(hint);
	w.showRunFailure(CONVA, runFail);

	if (!bubbleContains(transient))
		throw new Error("precondition: transient-error surface missing");
	if (!bubbleContains(hint))
		throw new Error("precondition: hint surface missing");
	if (!bubbleContains(runFail))
		throw new Error("precondition: run-failure bubble missing");
	expectRecord(CONVA, runFail, true);

	window.confirm = () => true;
	await window.deleteMessage("u1");
	await wait(500);

	if (!bubbleContains(transient))
		throw new Error(
			"FAIL: deleteMessage must KEEP the transient bubble - transients are persistent records now",
		);
	if (bubbleContains(hint))
		throw new Error("FAIL: deleteMessage op start must clear the hint surface");
	expectRecordWith(CONVA, "Failed to delete message", true);
	if (!bubbleContains(runFail))
		throw new Error("FAIL: deleteMessage must KEEP the run-failure bubble");
});

Deno.test("U11 M (the repro end-to-end): the 7-step validation repro - transients are records now, the record persists across navigation, step 7 symmetric", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1]);

	st.nextSendConvId = CONVA;
	const p1 = window.sendMessage("M step1 send");
	await settle();
	releaseHeldStopped(2);
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a stopped run resolves false");
	await settle();
	if (!bubbleContains("Generation stopped"))
		throw new Error("FAIL: step1 — the stopped arm must show the gray hint");

	st.nextSendStatus = 400;
	st.nextSendBody = JSON.stringify({
		details: "childless U: no leaf to branch from",
	});
	const ok2 = await window.sendMessage("M step2 send");
	if (ok2 !== false) throw new Error("a 400 send resolves false");
	await settle();
	if (!bubbleContains("childless U"))
		throw new Error("FAIL: step2 — the 400 rejection must bubble");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") ===
		null
	)
		throw new Error(
			"FAIL: step2 — the 400 must carry the in-bubble validation action",
		);
	expectRecordWith(CONVA, "childless U", true);

	const p3 = window.continueRun("u1");
	await settle();
	if (!document.querySelector(".in-progress"))
		throw new Error(
			"FAIL: step3 — the continue must show the in-progress ellipsis",
		);
	if (!bubbleContains("childless U"))
		throw new Error(
			"FAIL: step3 — the held 400 bubble must persist mid-op (un-armed)",
		);
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") ===
		null
	)
		throw new Error(
			"FAIL: step3 — the in-bubble validation action must persist mid-op",
		);

	releaseHeldContinue("provider exploded: M-continue-boom");
	const ok3 = await p3;
	if (ok3 !== false) throw new Error("a failed continue resolves false");
	await settle();
	if (!bubbleContains("provider exploded: M-continue-boom"))
		throw new Error("FAIL: step4 — the failed continue must bubble");
	expectRecordWith(CONVA, "provider exploded: M-continue-boom", true);
	await wait(500);
	if (bubbleContains("childless U"))
		throw new Error(
			"FAIL: step4 — the held 400 bubble must expire after settle + grace",
		);

	// Seeded ids 404 by design (harness): a failed sync is itself a transient
	// error and records latest-wins, which would mask the persistence under
	// test. Seed the detail override so the return sync succeeds. The wire row
	// id must be "u1": a successful sync wipes and rebuilds messageById, and
	// step7's continueRun("u1") needs u1 back in it.
	/** @type {JDWireMessage} */
	const mWire = {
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
	st.midRunDetails[CONVA] = [mWire];
	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	delete st.midRunDetails[CONVA];
	if (!bubbleContains("provider exploded: M-continue-boom"))
		throw new Error(
			"FAIL: step5 — the recorded bubble must re-render on re-open",
		);
	if (bubbleContains("childless U"))
		throw new Error("FAIL: step5 — the cleared transient must NOT re-render");

	await window.openValidation();
	await settle();
	if (!document.querySelector(".validation-panel"))
		throw new Error("FAIL: step6 — the validation panel must open");

	const p7 = window.continueRun("u1");
	await settle();
	if (!document.querySelector(".validation-panel"))
		throw new Error(
			"FAIL: step7 — the held panel must persist mid-op (un-armed)",
		);
	releaseHeldContinue("M step7 held release");
	await p7;
	await settle();
	await wait(500);
	if (document.querySelector(".validation-panel"))
		throw new Error("FAIL: step7 — op start must clear the validation panel");
	if (
		document.querySelector(".conversation-error-bubble .error-action-btn") !==
		null
	)
		throw new Error(
			"FAIL: step7 — op start must clear the in-bubble validation action",
		);
});

Deno.test("U11 D3 (cycle guard): a cyclic parent chain in a relayed row must THROW — the raw cycle path is recorded and the path is not advanced", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	/** @type {JDWireMessage} */
	const selfParent = {
		id: "u_sp",
		conversation_id: CONVA,
		role: "assistant",
		content: [{ type: "text", text: "cycle" }],
		created_at: "2026-11-30T00:00:00Z",
		parent_message_id: "u_sp",
		variant: 1,
		branch_viewed_child_variant: 1,
		run_id: null,
		stop_reason: null,
		provisional: false,
		unseen: false,
	};
	st.midRunDetails[CONVA] = [selfParent];
	await window.showConversation(CONVA, "");
	await settle();
	if (JD.state.messageById.u_sp?.parent_id !== "u_sp") {
		throw new Error("precondition: the self-parent row was not planted");
	}
	const savedPath = /** @type {Array<[string, number]>} */ (
		JD.state.activePath.slice()
	);
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u_sp", 1]);

	const before = Object.keys(JD.state.messageById).length;
	st.nextSendConvId = CONVA;
	const p = window.sendMessage("D3 cycle send");
	await settle();
	expectRecordWith(
		CONVA,
		"Error: placeRelayedRow: revisit of node u_sp (walked: u_sp -> u_convA_1 -> u_sp) — a parent cycle in the message graph",
		true,
	);
	if (!bubbleContains("placeRelayedRow: revisit of node u_sp")) {
		throw new Error(
			"FAIL (D3): the raw cycle path must surface in the open conversation's bubble",
		);
	}
	const ok = await p;
	if (ok !== false) throw new Error("a thrown relay resolves false");
	await settle();
	const after = Object.keys(JD.state.messageById).length;
	if (after !== before + 1) {
		throw new Error(
			`FAIL (D3): the relayed U node was not stored (messageById ${before} -> ${after})`,
		);
	}
	const tail = JD.state.activePath.at(-1);
	if (tail?.[0] !== "u_sp") {
		throw new Error(
			"FAIL (D3): the active path moved — the throw must precede the path update",
		);
	}
	if (document.querySelector("#messages .in-progress") !== null) {
		throw new Error(
			"FAIL (D3): a thrown relay must not leave an in-progress ellipsis",
		);
	}
	delete st.midRunDetails[CONVA];
	delete JD.state.messageById.u_sp;
	delete JD.state.messageById[`u_${CONVA}_1`];
	JD.state.activePath.length = 0;
	JD.state.activePath.push(...savedPath);
});

Deno.test("U11 N-send (honest label): a failed send's record starts with 'run failed:' and carries the raw detail — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1]);
	st.nextSendConvId = CONVA;
	const p = window.sendMessage("N send");
	await settle();
	releaseHeldError();
	const ok = await p;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the failed send must record for the captured conversation",
		);
	if (!rec.text.startsWith("run failed:")) {
		throw new Error(
			`FAIL: the honest send label must start with 'run failed:' (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (!rec.text.includes("provider exploded: convA-boom")) {
		throw new Error(
			`FAIL: the record must carry the raw provider detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing")) {
		throw new Error(
			`FAIL: the record must not carry the continue label (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-continue (honest label): a failed continue's record starts with 'Continue: run failed:' — never 'Error continuing run'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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

	const p = window.continueRun("u1");
	await settle();
	releaseHeldContinue("provider exploded: N-continue-boom");
	const ok = await p;
	if (ok !== false) throw new Error("a failed continue resolves false");
	await settle();
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the failed continue must record for the captured conversation",
		);
	if (!rec.text.startsWith("Continue: run failed:")) {
		throw new Error(
			`FAIL: the honest continue label must start with 'Continue: run failed:' (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (!rec.text.includes("provider exploded: N-continue-boom")) {
		throw new Error(
			`FAIL: the record must carry the raw provider detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing run")) {
		throw new Error(
			`FAIL: the retired 'Error continuing run' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-branch (honest label): a failed branch's record starts with 'Branch: run failed:' — never 'Failed to branch message'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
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

	const p = window.branchMessage("a1");
	await settle();
	releaseHeldBranch("provider exploded: N-branch-boom");
	await p;
	await settle();
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the failed branch must record for the captured conversation",
		);
	if (!rec.text.startsWith("Branch: run failed:")) {
		throw new Error(
			`FAIL: the honest branch label must start with 'Branch: run failed:' (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (!rec.text.includes("provider exploded: N-branch-boom")) {
		throw new Error(
			`FAIL: the record must carry the raw provider detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Failed to branch message")) {
		throw new Error(
			`FAIL: the retired 'Failed to branch message' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-timeout (honest label): a timed-out send's record carries the raw 'timed out after' detail — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	const orig = w.REQUEST_TIMEOUT_SECS;
	w.REQUEST_TIMEOUT_SECS = 0.05;
	st.nextSendConvId = CONVA;
	st.nextSendHang = true;
	const p = window.sendMessage("N timeout");
	await wait(150);
	const ok = await p;
	await settle();
	w.REQUEST_TIMEOUT_SECS = orig;
	if (ok !== false) throw new Error("a timed-out send resolves false");
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the timed-out send must record for the captured conversation",
		);
	if (!rec.text.includes("timed out after")) {
		throw new Error(
			`FAIL: the timeout record must carry the raw timeout detail (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing")) {
		throw new Error(
			`FAIL: the record must not carry the continue label (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 N-network (honest label): a network-throwing send's record carries the raw 'Error: Failed to fetch' — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	st.nextSendConvId = CONVA;
	st.nextSendThrowMsg = "Failed to fetch";
	const p = window.sendMessage("N network");
	await settle();
	const ok = await p;
	await settle();
	if (ok !== false) throw new Error("a network-throwing send resolves false");
	const rec = JD.state.conversationErrors[CONVA];
	if (rec === undefined)
		throw new Error(
			"FAIL: the network-throwing send must record for the captured conversation",
		);
	if (!rec.text.includes("Error: Failed to fetch")) {
		throw new Error(
			`FAIL: the network record must carry the raw throw (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("connecting to backend")) {
		throw new Error(
			`FAIL: the retired 'connecting to backend' label must be gone (got ${JSON.stringify(rec.text)})`,
		);
	}
	if (rec.text.includes("Error continuing")) {
		throw new Error(
			`FAIL: the record must not carry the continue label (got ${JSON.stringify(rec.text)})`,
		);
	}
});

Deno.test("U11 P1 (persistence by meaning): every transient error creates a record (latest wins per convId); a hint does not", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("P1 transient");
	expectRecord(CONVA, "P1 transient", true);
	w.showHint("P1 hint");
	expectRecord(CONVA, "P1 transient", true);
	w.showTransientError("P1 second transient");
	expectRecord(CONVA, "P1 second transient", true);
	w.showRunFailure(CONVA, "P1 run failure");
	expectRecord(CONVA, "P1 run failure", true);
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: a record for the open conversation is viewed immediately - the sidebar must stay clean",
		);
	}
});

Deno.test("U11 T1 (transient becomes a record): a transient error records against the open conversation - latest wins per convId, and the record survives a re-render (navigate away + back)", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	w.showTransientError("T1 first");
	expectRecord(CONVA, "T1 first", true);
	if (!bubbleContains("T1 first"))
		throw new Error(
			"precondition: the transient bubble must render while open",
		);

	w.showTransientError("T1 second");
	expectRecord(CONVA, "T1 second", true);

	// Seeded ids 404 by design (harness): a failed sync is itself a transient
	// error and records latest-wins, which would mask the persistence under
	// test. Seed the detail override so the return sync succeeds.
	/** @type {JDWireMessage} */
	const t1Wire = {
		id: "u_t1",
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
	st.midRunDetails[CONVA] = [t1Wire];
	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	delete st.midRunDetails[CONVA];
	if (!bubbleContains("T1 second"))
		throw new Error(
			"FAIL: the transient record must survive navigate-away + re-open (re-render)",
		);
	if (bubbleContains("T1 first"))
		throw new Error(
			"FAIL: latest wins - the overwritten transient record must not re-render",
		);
});

Deno.test("U11 P2 (API contract): the old U11 names are removed from the public API", () => {
	resetSurfaces();
	const oldNames = [
		"appendError",
		"appendConversationError",
		"appendInfo",
		"recordConversationError",
		"clearConversationError",
	];
	for (const name of oldNames) {
		if (w[name] !== undefined) {
			throw new Error(
				`FAIL: the old name ${name} must be removed from the public API in the unified framework`,
			);
		}
	}
});

Deno.test("U11 P3 (identity-based clearing): the registry is the sole clear source — an unregistered raw bubble survives clearRunFailure + clearTransientSurfaces", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("P3 transient");
	w.showRunFailure(CONVA, "P3 run failure");

	const messagesEl = /** @type {HTMLElement | null} */ (
		document.getElementById("messages")
	);
	if (!messagesEl) throw new Error("precondition: #messages missing");
	const raw = document.createElement("div");
	raw.className = "message assistant conversation-error-bubble";
	raw.setAttribute("data-msg-id", "");
	raw.textContent = "P3 raw unregistered";
	messagesEl.appendChild(raw);

	w.clearRunFailure(CONVA);
	w.clearTransientSurfaces(CONVA);

	w.clearInflightGuard(CONVA);
	await wait(500);
	if (bubbleContains("P3 transient"))
		throw new Error(
			"FAIL: clearTransientSurfaces must remove the registered transient",
		);
	if (bubbleContains("P3 run failure"))
		throw new Error(
			"FAIL: clearRunFailure must remove the registered run-failure bubble",
		);
	expectNoRecord(CONVA);
	if (!bubbleContains("P3 raw unregistered")) {
		throw new Error(
			"FAIL: an unregistered raw bubble must SURVIVE the identity-based clears (clearing must not be class-based)",
		);
	}
});
