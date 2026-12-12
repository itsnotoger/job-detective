/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />

import { setup } from "./error_guard_harness.js";
import {
	heldErrorId,
	releaseHeldStopped,
	setOpenConversation,
	settle,
} from "./error_guard_helpers.js";

/**
 * @param {string} label
 * @param {string} convId
 */
function assertSidebarIdle(label, convId) {
	if (window.isConversationGenerating(convId)) {
		throw new Error(
			`FAIL: ${label} — isConversationGenerating(${convId}) must be false after a successful stop`,
		);
	}
	const li = /** @type {HTMLElement | null} */ (
		document.querySelector(`li[data-conv-id="${convId}"]`)
	);
	if (!li) {
		throw new Error(`precondition: no sidebar row for ${convId}`);
	}
	if (li.querySelector(".conv-status-spinner")) {
		throw new Error(
			`FAIL: ${label} — the sidebar row for ${convId} must not carry the spinner after a successful stop`,
		);
	}
	if (li.querySelector(".conv-stop")) {
		throw new Error(
			`FAIL: ${label} — the sidebar row for ${convId} must not carry a Stop button after a successful stop`,
		);
	}
}

Deno.test("0158: stopping a NEW chat's generation clears the sidebar generating indicator even while the POST / stream is still open", async () => {
	await setup();
	window.createNewConversation();
	await settle();

	const sendPromise = window.sendMessage("0158 new chat");
	await settle();
	const minted = heldErrorId();

	// Precondition: the generation is visibly in flight, keyed to the
	// ADOPTED minted id (not the captured empty id).
	if (!window.isConversationGenerating(minted)) {
		throw new Error(
			"precondition: the new chat's generation must read as generating while in flight",
		);
	}
	await window.fetchConversations();
	await settle();
	const li = /** @type {HTMLElement | null} */ (
		document.querySelector(`li[data-conv-id="${minted}"]`)
	);
	if (!li) {
		throw new Error("precondition: no sidebar row for the minted id");
	}
	if (!li.querySelector(".conv-status-spinner")) {
		throw new Error(
			"precondition: the sidebar row must carry the spinner while the generation is in flight",
		);
	}

	// The stop: the backend cancels the generation, but the frontend's
	// POST / stream is still open (the provider may never deliver a byte).
	// The sidebar indicator must clear NOW - it must not depend on the
	// stream's terminal line arriving.
	await window.stopGeneration(minted);
	await settle();

	assertSidebarIdle("new chat stop", minted);

	// Release the abandoned stream so the send promise settles.
	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
	assertSidebarIdle("new chat stop (after stream release)", minted);
});

Deno.test("0158: stopping an EXISTING conversation's generation clears the sidebar generating indicator even while the POST / stream is still open", async () => {
	await setup();
	setOpenConversation("convA");

	const sendPromise = window.sendMessage("0158 existing conv");
	await settle();

	if (!window.isConversationGenerating("convA")) {
		throw new Error(
			"precondition: the existing conversation's generation must read as generating while in flight",
		);
	}
	await window.fetchConversations();
	await settle();
	const li = /** @type {HTMLElement | null} */ (
		document.querySelector(`li[data-conv-id="convA"]`)
	);
	if (!li) {
		throw new Error("precondition: no sidebar row for convA");
	}
	if (!li.querySelector(".conv-status-spinner")) {
		throw new Error(
			"precondition: the sidebar row must carry the spinner while the generation is in flight",
		);
	}

	await window.stopGeneration("convA");
	await settle();

	assertSidebarIdle("existing conv stop", "convA");

	releaseHeldStopped(2);
	const ok = await sendPromise;
	if (ok !== false) throw new Error("a stopped run resolves false");
	await settle();
	assertSidebarIdle("existing conv stop (after stream release)", "convA");
});
