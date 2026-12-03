/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

/**
 * error_guard_unified_test.js — the plan 0147 error-bubble
 * unification facets (L, L2, M, D3, N-*, P1-3): the
 * meaning-class API, test-first RED/GREEN.
 */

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

// --- Plan 0147 (error-bubble unification) test-first facets ---------------------
// These facets are RED on current code (no unified framework exists yet) and
// GREEN-correct once agent 2 implements the meaning-class API. New API names
// are routed through the untyped `w` accessor (see its JSDoc above) so the red
// phase fails on a real TypeError / genuine assertion — never a compile error.

Deno.test("U11 L (clear triggers): an authoritative op start clears ALL transient surfaces + the record, then a fresh failure re-records", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	const hint = "U11-L hint";
	const transient = "U11-L transient";
	const runFail = "U11-L run failure";

	// Seed every transient surface type + a run-failure record. The 400
	// surface is a transient-error bubble carrying the in-bubble validation
	// action (the one-surface 400: the action lives INSIDE the bubble).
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

	// Precondition: every surface is present.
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

	// Trigger an op start (send). The op-start clear HOLDS the transient
	// surfaces (grace window, issue B) AND the record (run-failure) surface
	// (grace window, Inc 8). The 2xx acceptance does NOT arm the expiry
	// clocks (event-based grace, Inc 10 - the relay can still fail later and
	// must find the held surface to wiggle it), so the hold is armed only at
	// the op settle (the finally): the record PERSISTS through the op. The
	// BUBBLES, however, are gone already: the relayed U node's renderTree
	// wipes the stray bubbles (detached, still held in the registry).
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
	// The record PERSISTS mid-op (un-armed until the settle): the late relay
	// re-emit must still find it and wiggle its held bubble in place.
	expectRecord(CONVA, runFail, true);

	// Let the op run, then fail it: the fresh failure re-records (clear-then-
	// re-record intact).
	await settle();
	releaseHeldError();
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a failed run resolves false");
	await settle();
	expectRecordWith(CONVA, "provider exploded: convA-boom", true);
	if (!bubbleContains("provider exploded: convA-boom"))
		throw new Error("FAIL: the fresh failure must re-render its bubble");

	// The settle (the finally) armed the held surfaces' expiry clocks: wait
	// past the window and assert the NEWER cross-op re-record survived the
	// OLD record surface's expiry (the text guard - a held record surface
	// only deletes the record when its text still matches).
	await wait(500);
	if (bubbleContains(runFail))
		throw new Error("FAIL: the old run-failure bubble must not reappear");
	expectRecordWith(CONVA, "provider exploded: convA-boom", true);
});

Deno.test("U11 L2 (deleteMessage clears transients, keeps the record): a non-generation op-start clears the transients but KEEPS the run-failure record", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);

	// Seed a user leaf u1 (a deletable message).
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

	// Precondition: every surface is present.
	if (!bubbleContains(transient))
		throw new Error("precondition: transient-error surface missing");
	if (!bubbleContains(hint))
		throw new Error("precondition: hint surface missing");
	if (!bubbleContains(runFail))
		throw new Error("precondition: run-failure bubble missing");
	expectRecord(CONVA, runFail, true);

	// deleteMessage prompts via confirm (not stubbed in the harness) — stub it.
	window.confirm = () => true;
	await window.deleteMessage("u1");
	// The op-start clear HOLDS the transients (grace, issue B) — wait past the
	// window (grace + fade) before asserting they are gone.
	await wait(500);

	// The transients are cleared (deleteMessage is a transient-clear moment)...
	if (bubbleContains(transient))
		throw new Error(
			"FAIL: deleteMessage op start must clear the transient-error surface",
		);
	if (bubbleContains(hint))
		throw new Error("FAIL: deleteMessage op start must clear the hint surface");
	// ...but the run-failure record is KEPT (deleteMessage is NOT a record-clear
	// moment — only send/continue/branch/fork op-start + sibling switch clear it).
	expectRecord(CONVA, runFail, true);
	if (!bubbleContains(runFail))
		throw new Error(
			"FAIL: deleteMessage must KEEP the run-failure record + bubble",
		);
});

Deno.test("U11 M (the repro end-to-end): the 7-step validation repro — transients cleared at op start, the record persists across navigation, step 7 symmetric", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	// Seed a user leaf u1 so continueRun can address a run.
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
	// Seed the active path wholesale (the established pattern): the send's
	// parent is the active tail — u1, not a prior facet's residual leaf (a
	// residual leaf would re-parent the re-minted U node onto its own stale
	// row — the corrupt shape the cycle guard must throw on, which would mask
	// this facet's own arm).
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u1", 1]);

	// step1: send → release held `stopped` line (gray hint).
	st.nextSendConvId = CONVA;
	const p1 = window.sendMessage("M step1 send");
	await settle();
	releaseHeldStopped(2);
	const ok1 = await p1;
	if (ok1 !== false) throw new Error("a stopped run resolves false");
	await settle();
	if (!bubbleContains("Generation stopped"))
		throw new Error("FAIL: step1 — the stopped arm must show the gray hint");

	// step2: send again → 400 (red transient bubble carrying the in-bubble
	// validation action, no record).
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
	expectNoRecord(CONVA);

	// step3: Continue → op start HOLDS the transients (repro step 3, inverted)
	// and the ellipsis is present. The 2xx acceptance does NOT arm the expiry
	// clocks (event-based grace, Inc 10 - the relay can still fail later and
	// must find the held surface to wiggle it), so the held 400 bubble (with
	// its in-bubble action) PERSISTS mid-op (the known accepted side effect);
	// the op settle arms it.
	const p3 = window.continueRun("u1");
	await settle();
	if (!document.querySelector(".in-progress"))
		throw new Error(
			"FAIL: step3 — the continue must show the in-progress ellipsis",
		);
	// Mid-op: the held 400 bubble (with its in-bubble action) is STILL
	// present (un-armed until the settle).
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

	// step4: release the held error line (RunFailedError → record + bubble).
	releaseHeldContinue("provider exploded: M-continue-boom");
	const ok3 = await p3;
	if (ok3 !== false) throw new Error("a failed continue resolves false");
	await settle();
	if (!bubbleContains("provider exploded: M-continue-boom"))
		throw new Error("FAIL: step4 — the failed continue must bubble");
	expectRecordWith(CONVA, "provider exploded: M-continue-boom", true);
	// The settle armed the held 400 surface's expiry clock: it fades out
	// after CLEAR_GRACE_MS (the known accepted side effect - the old bubble
	// stays visible during the run, fades right after the op resolves).
	await wait(500);
	if (bubbleContains("childless U"))
		throw new Error(
			"FAIL: step4 — the held 400 bubble must expire after settle + grace",
		);

	// step5: navigate to a sibling and back → ONLY the recorded bubble
	// re-renders (the cleared transient does not come back).
	await window.showConversation(CONVB, "");
	await settle();
	await window.showConversation(CONVA, "");
	await settle();
	if (!bubbleContains("provider exploded: M-continue-boom"))
		throw new Error(
			"FAIL: step5 — the recorded bubble must re-render on re-open",
		);
	if (bubbleContains("childless U"))
		throw new Error("FAIL: step5 — the cleared transient must NOT re-render");

	// step6: openValidation → panel.
	await window.openValidation();
	await settle();
	if (!document.querySelector(".validation-panel"))
		throw new Error("FAIL: step6 — the validation panel must open");

	// step7: Continue again → op start HOLDS the panel (repro step 7, now
	// symmetric). The 2xx acceptance does NOT arm the expiry clocks (Inc 10),
	// so the held panel PERSISTS mid-op; the op settle arms it and it is
	// cleared after settle + grace.
	const p7 = window.continueRun("u1");
	await settle();
	// Mid-op: the held panel is STILL present (un-armed until the settle).
	if (!document.querySelector(".validation-panel"))
		throw new Error(
			"FAIL: step7 — the held panel must persist mid-op (un-armed)",
		);
	releaseHeldContinue("M step7 held release");
	await p7;
	await settle();
	// The settle armed the held panel's expiry clock: it fades out after
	// CLEAR_GRACE_MS.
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

	// Plant a DORMANT cycle: a detail whose single row is its own parent
	// (corrupt backend data — the real backend cannot mint a self-parent, but
	// the walk must terminate on ANY data). The mid-run detail override serves
	// it wholesale; the EMPTY selected path means the sync renders nothing, so
	// the cycle sits dormant in messageById until a walk reaches it.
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
	// Seed the active path onto the cycle (the established wholesale-seed
	// pattern) — the send's parent is the active tail. The prior path is
	// saved for the teardown (the next facet must not inherit the cycle).
	const savedPath = /** @type {Array<[string, number]>} */ (
		JD.state.activePath.slice()
	);
	JD.state.activePath.length = 0;
	JD.state.activePath.push(["u_sp", 1]);

	// Send: the relayed U node is parented at the current leaf (u_sp), so the
	// placeRelayedRow parent walk reaches the self-parent. A silent break
	// (truncating the walk) would hide the corrupt data — the guard must
	// THROW the raw cycle path; the throw propagates to sendMessage's catch,
	// which records it as a run failure (the "Error: " prefix marks it as a
	// non-run error).
	const before = Object.keys(JD.state.messageById).length;
	st.nextSendConvId = CONVA;
	const p = window.sendMessage("D3 cycle send");
	await settle();
	// Assert the record BEFORE awaiting the send: a non-throwing walk leaves
	// the stream held and the send pending, so this fails fast (RED) instead
	// of hanging.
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
	// The node WAS stored (the store precedes the walk) ...
	const after = Object.keys(JD.state.messageById).length;
	if (after !== before + 1) {
		throw new Error(
			`FAIL (D3): the relayed U node was not stored (messageById ${before} -> ${after})`,
		);
	}
	// ... but the active path was NOT advanced (the throw precedes the path
	// update) and no ellipsis was derived (the throw precedes the render).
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
	// The held stream is dangling (the reader was abandoned at the throw) —
	// nothing to release (the established dangling-stream pattern); the next
	// test's resetSurfaces nulls the hold without closing it.
	delete st.midRunDetails[CONVA];
	// Teardown: remove the test-created rows (the planted self-parent and the
	// minted relay node the store-before-walk left behind) and restore the
	// active path — the next facet must not inherit the planted cycle (a
	// re-minted U node parented at a residual leaf would re-walk it).
	delete JD.state.messageById.u_sp;
	delete JD.state.messageById[`u_${CONVA}_1`];
	JD.state.activePath.length = 0;
	JD.state.activePath.push(...savedPath);
});

Deno.test("U11 N-send (honest label): a failed send's record starts with 'run failed:' and carries the raw detail — never 'connecting to backend'", async () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	// Seed the send's parent leaf wholesale (the established pattern): the
	// send's parent is the active tail — u1, not a prior facet's residual
	// leaf (a residual leaf would re-parent the re-minted U node onto its own
	// stale row — the corrupt shape the cycle guard must throw on, which would
	// mask this facet's own failure line).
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

Deno.test("U11 P1 (persistence by meaning): only a run-failure creates a record — transient + hint do not", () => {
	resetSurfaces();
	setOpenConversation(CONVA);
	w.showTransientError("P1 transient");
	w.showHint("P1 hint");
	if (Object.keys(JD.state.conversationErrors).length !== 0) {
		throw new Error(
			`FAIL: transient + hint must NOT create a record (got ${JSON.stringify(JD.state.conversationErrors)})`,
		);
	}
	if (hasErrorStatus(CONVA)) {
		throw new Error(
			"FAIL: a transient + hint must NOT show the sidebar error status",
		);
	}
	w.showRunFailure(CONVA, "P1 run failure");
	if (JD.state.conversationErrors[CONVA] === undefined) {
		throw new Error("FAIL: a run-failure MUST create a record");
	}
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

	// Append a RAW unregistered bubble (simulating a bypass of the registry).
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

	// Event-based grace: the hold is armed but NOT ticking until the
	// re-emission is ruled out - simulate the op settling here (event (b)),
	// which arms the hold expiry clocks. The held registered transient AND
	// the held record (run-failure, held by clearRunFailure - Inc 8) then
	// fade after the grace + fade window; the record is deleted with its
	// bubble. Wait past the grace window before asserting they are gone.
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
