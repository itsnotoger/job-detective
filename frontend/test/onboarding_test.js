/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	Window as HappyDomWindow,
} from "happy-dom";

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);
// happy-dom's element classes are not installed on globalThis; onboarding.js
// uses `instanceof HTMLButtonElement` for its focus narrowing, so the harness
// must expose the same constructor the harness itself uses. The DOM lib's
// declared constructor shape differs from happy-dom's, hence the double cast.
globalThis.HTMLButtonElement = /** @type {typeof HTMLButtonElement} */ (
	/** @type {unknown} */ (HappyDomHTMLButtonElement)
);
Object.defineProperty(globalThis, "innerHeight", { value: 768 });
// Deterministic reduced motion: T() collapses to 0, so the choreography
// timers fire on the next macrotask instead of real delays.
globalThis.matchMedia = () =>
	/** @type {MediaQueryList} */ (/** @type {unknown} */ ({ matches: true }));

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

/** @type {Array<Record<string, unknown>>} */
const sentBodies = [];

/** @type {JDWireMessage} */
const uNode = {
	id: "u1",
	conversation_id: "c1",
	role: "user",
	content: /** @type {Array<JDContentBlock>} */ ([
		/** @type {Record<string, unknown>} */ ({
			type: "text",
			text: "hello\nworld",
		}),
	]),
	created_at: null,
	parent_message_id: null,
	variant: 0,
	branch_viewed_child_variant: 0,
	run_id: null,
	stop_reason: null,
	provisional: false,
	unseen: false,
};

/** @type {JDChatResponse} */
const chatCompletion = {
	reply: "ok",
	conversation_id: "c1",
	model_id: "m1",
	user_message_id: "u1",
	assistant_message_id: "u1",
	variant: 0,
	selected_path_variants: [["u1", 0]],
	branch_viewed_child_variant: {},
	new_messages: [],
};

/** @type {JDConversationDetail} */
const conversationDetail = {
	id: "c1",
	model_id: "m1",
	selected_path_variants: [["u1", 0]],
	messages: [uNode],
	branch_viewed_child_variant: {},
	last_seen_revision: 1,
	updated_at: "2026-12-02T00:00:00Z",
	active_generation_seq: null,
	just_seen: [],
};

/** @type {Response | null} */
let nextPostResponse = null;

/** @param {string[]} lines */
function runStreamResponse(lines) {
	const encoder = new TextEncoder();
	const body = new ReadableStream({
		/** @param {ReadableStreamDefaultController} ctrl */
		start(ctrl) {
			for (const line of lines) {
				ctrl.enqueue(encoder.encode(`${line}\n`));
			}
			ctrl.close();
		},
	});
	return new Response(body, {
		status: 200,
		headers: { "Content-Type": "application/x-ndjson" },
	});
}

/**
 * @param {string | Request | URL} input
 * @param {RequestInit | undefined} init
 * @returns {Promise<Response>}
 */
globalThis.fetch = (input, init) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	if (path === "/" && init?.method === "POST") {
		sentBodies.push(JSON.parse(/** @type {string} */ (init.body)));
		if (nextPostResponse !== null) {
			const override = nextPostResponse;
			nextPostResponse = null;
			return Promise.resolve(override);
		}
		return Promise.resolve(
			new Response("error", {
				status: 500,
				headers: { "Content-Type": "application/json" },
			}),
		);
	}
	const body =
		path === "/"
			? { status: "ok", provider: "test" }
			: path === "/models"
				? { models: [{ id: "m1", name: "Test Model" }] }
				: path === "/tools"
					? { bags: [] }
					: path === "/conversations"
						? []
						: path === "/conversations/c1"
							? conversationDetail
							: path === "/conversations/c1/applications"
								? []
								: path === "/applications"
									? []
									: path === "/generations"
										? { generations: [] }
										: {};
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status: 200,
			headers: { "Content-Type": "application/json" },
		}),
	);
};

const indexUrl = new URL("../index.html", import.meta.url);
const localSrcs = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)]
	.map((m) => m[1])
	.filter((src) => !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(src));
if (!localSrcs.some((src) => src.endsWith("/onboarding.js")))
	throw new Error("harness: onboarding.js missing from index.html");
const resolvedSrcs = localSrcs.map((src) => new URL(src, indexUrl));
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

/** @param {number} n */
function words(n) {
	return Array.from({ length: n }, (_, i) => `word${i}`).join(" ");
}

/** @param {EventTarget} target */
function click(target) {
	target.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("click", { bubbles: true }))
		),
	);
}

/** @param {EventTarget} target */
function fireInput(target) {
	target.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("input", { bubbles: true }))
		),
	);
}

/** @param {EventTarget} target */
function fireBlur(target) {
	target.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event("blur", { bubbles: false }))
		),
	);
}

/** @param {string} key */
function fireKeydown(key) {
	document.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.KeyboardEvent("keydown", {
					key,
					bubbles: true,
					cancelable: true,
				})
			)
		),
	);
}

/** @returns {HTMLFormElement} */
function sheetForm() {
	const form = /** @type {HTMLFormElement | null} */ (
		document.querySelector("#onboarding-sheet-form")
	);
	if (!form) throw new Error("harness: the sheet form is missing");
	return form;
}

/** @returns {HTMLTextAreaElement} */
function listing() {
	const ta = /** @type {HTMLTextAreaElement | null} */ (
		document.querySelector("#onboarding-listing")
	);
	if (!ta) throw new Error("harness: the listing textarea is missing");
	return ta;
}

/* ------------------------------------------------------------------ */
/* Pure validation (plan 0152 Q8)					*/
/* ------------------------------------------------------------------ */

Deno.test("onboarding validation: the 30-word minimum and the word count", () => {
	const ok = window.validateListingText(words(30));
	if (ok.status !== "ok" || ok.words !== 30)
		throw new Error(`30 words must be ok — got ${JSON.stringify(ok)}`);
	const thin = window.validateListingText(words(29));
	if (thin.status !== "too-short" || thin.words !== 29)
		throw new Error(`29 words must be too-short — got ${JSON.stringify(thin)}`);
	const empty = window.validateListingText("   \n  ");
	if (empty.status !== "too-short" || empty.words !== 0)
		throw new Error(
			`blank text must be too-short with 0 words — got ${JSON.stringify(empty)}`,
		);
});

Deno.test("onboarding validation: start-anchored URL reject; mid-text URLs are allowed", () => {
	const leading = [
		"https://example.com/jobs/123",
		"http://example.com/jobs/123",
		"www.example.com/jobs/123",
		"example.com/jobs/123",
		"  https://example.com/jobs/123",
	];
	for (const text of leading) {
		const r = window.validateListingText(`${text} ${words(40)}`);
		if (r.status !== "starts-with-url")
			throw new Error(
				`leading URL text must be rejected (${JSON.stringify(text)}) — got ${JSON.stringify(r)}`,
			);
	}
	// URLs mid-description are allowed (Q8): the reject is start-anchored.
	const mid = `${words(5)} see https://example.com/jobs/123 and www.example.com ${words(24)}`;
	const r = window.validateListingText(mid);
	if (r.status !== "ok")
		throw new Error(`mid-text URLs must be allowed — got ${JSON.stringify(r)}`);
});

Deno.test("onboarding validation: the 12,000-character cap, checked first", () => {
	const atCap = window.validateListingText("a".repeat(12000));
	if (atCap.status !== "too-short")
		throw new Error(
			`exactly 12,000 chars of one word must fall through to too-short, not too-long — got ${JSON.stringify(atCap)}`,
		);
	const over = window.validateListingText("a".repeat(12001));
	if (over.status !== "too-long")
		throw new Error(
			`12,001 chars must be too-long — got ${JSON.stringify(over)}`,
		);
	// Order: the cap beats the URL reject.
	const overUrl = window.validateListingText(
		`https://example.com ${"a".repeat(12001)}`,
	);
	if (overUrl.status !== "too-long")
		throw new Error(
			`too-long must be checked before starts-with-url — got ${JSON.stringify(overUrl)}`,
		);
});

/* ------------------------------------------------------------------ */
/* The gate and the landing						*/
/* ------------------------------------------------------------------ */

Deno.test("gate: the first-run landing mounts on the new-chat surface; the composer stays usable (Q7)", () => {
	const landing = document.getElementById("onboarding-landing");
	if (!landing)
		throw new Error(
			"FAIL: the onboarding landing is not mounted at boot (conversations=[])",
		);
	const messages = document.getElementById("messages");
	if (messages?.hidden !== true)
		throw new Error("FAIL: #messages must be hidden while the landing is up");
	const convView = document.getElementById("conversation-view");
	if (!convView?.classList.contains("active"))
		throw new Error(
			"FAIL: the boot view must be the conversation view on first run",
		);
	const input = document.getElementById("message-input");
	if (!input || input.hidden === true)
		throw new Error(
			"FAIL (Q7): the normal composer must stay usable alongside the landing",
		);
	const tags = document.querySelectorAll(".ob-tag");
	if (tags.length !== 3)
		throw new Error(`FAIL: expected 3 scene tags, got ${tags.length}`);
	if (document.querySelectorAll(".ob-fx .hit").length !== 3)
		throw new Error("FAIL: expected 3 fx hit polygons");
	// The staging fx elements must carry the unprefixed spotN/ringN classes
	// the CSS keys off (the manual-review mismatch: CSS said ob-spotN).
	for (const n of ["1", "2", "3"]) {
		if (!document.querySelector(`.ob-fx .spot${n}`))
			throw new Error(`FAIL: .spot${n} is missing from the fx layer`);
		if (!document.querySelector(`.ob-fx .ring${n}`))
			throw new Error(`FAIL: .ring${n} is missing from the fx layer`);
	}
	// The greet header was removed entirely (manual review finding 2).
	if (document.querySelector(".ob-greet") !== null)
		throw new Error("FAIL: the greet header must be gone");
	// The standalone header-bar reopen control is gone (plan 0152 round 2):
	// the hover-dwell favicon badge on the New Chat button is the only way
	// back into the scene.
	if (document.getElementById("onboarding-reopen-btn") !== null)
		throw new Error(
			"FAIL: the reopen control must be removed in favor of the badge",
		);
});

Deno.test("sheet: tag 1 opens the overlay; invalid submit shakes; Escape closes", () => {
	const tag1 = document.querySelector('.ob-tag[data-id="1"]');
	if (!tag1) throw new Error("harness: tag 1 is missing");
	click(tag1);
	const wrap = document.getElementById("onboarding-sheet");
	if (!wrap?.classList.contains("open"))
		throw new Error("FAIL: clicking tag 1 must open the sheet overlay");
	if (wrap.getAttribute("aria-hidden") !== "false")
		throw new Error("FAIL: the open sheet must be aria-hidden=false");
	const landing = document.getElementById("onboarding-landing");
	if (landing?.getAttribute("inert") !== "")
		throw new Error("FAIL: the landing must be inert while the sheet is open");

	const ta = listing();
	ta.value = words(10);
	fireInput(ta);
	const form = sheetForm();
	if (form.classList.contains("shake"))
		throw new Error("input alone must not shake");
	const stamp = document.querySelector("#onboarding-investigate");
	if (stamp?.getAttribute("aria-disabled") !== "true")
		throw new Error("FAIL: the stamp must stay aria-disabled on thin text");
	fireBlur(ta);
	const msg = document.getElementById("onboarding-listing-msg");
	if (!msg?.textContent?.includes("30 words"))
		throw new Error(
			`FAIL: blur must surface the thin-text flavor message — got ${JSON.stringify(msg?.textContent)}`,
		);

	const before = sentBodies.length;
	form.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.Event("submit", { bubbles: true, cancelable: true })
			)
		),
	);
	if (!form.classList.contains("shake"))
		throw new Error("FAIL: an invalid submit must shake the sheet");
	if (sentBodies.length !== before)
		throw new Error("FAIL: an invalid submit must not send anything");

	fireKeydown("Escape");
	if (wrap.classList.contains("open"))
		throw new Error("FAIL: Escape must close the sheet");
	if (wrap.getAttribute("aria-hidden") !== "true")
		throw new Error("FAIL: a closed sheet must be aria-hidden=true");
	if (landing?.getAttribute("inert") !== null)
		throw new Error("FAIL: closing the sheet must lift the landing's inert");
});

Deno.test("sheet: leading-URL text gets the flavor reject; a valid listing flips the stamp", () => {
	const tag1 = document.querySelector('.ob-tag[data-id="1"]');
	if (!tag1) throw new Error("harness: tag 1 is missing");
	click(tag1);
	const wrap = document.getElementById("onboarding-sheet");
	if (!wrap?.classList.contains("open"))
		throw new Error("precondition: the sheet must be open");
	const ta = listing();
	ta.value = `https://example.com/jobs/123 ${words(40)}`;
	fireInput(ta);
	fireBlur(ta);
	const msg = document.getElementById("onboarding-listing-msg");
	if (!msg?.textContent?.includes("can't follow addresses"))
		throw new Error(
			`FAIL: leading-URL text must get the link flavor message — got ${JSON.stringify(msg?.textContent)}`,
		);
	const stamp = document.querySelector("#onboarding-investigate");
	if (stamp?.getAttribute("aria-disabled") !== "true")
		throw new Error("FAIL: leading-URL text must keep the stamp disabled");
	ta.value = words(35);
	fireInput(ta);
	if (stamp?.getAttribute("aria-disabled") !== "false")
		throw new Error(
			"FAIL: a valid listing must enable the stamp (aria-disabled=false)",
		);
	fireKeydown("Escape");
});

/* ------------------------------------------------------------------ */
/* The SEND path							*/
/* ------------------------------------------------------------------ */

Deno.test("SEND tag: tag 2 fires the real send path with its final text; the surface retires at dispatch time, before any provider bytes", async () => {
	const tag2 = document.querySelector('.ob-tag[data-id="2"]');
	if (!tag2) throw new Error("harness: tag 2 is missing");
	const expected = tag2.querySelector(".ob-say")?.textContent ?? "";
	const before = sentBodies.length;
	// A stream the test controls byte-by-byte: nothing is delivered until the
	// test says so, which isolates the dispatch-time retirement from the
	// response handling. The controller is handed over through a holder object
	// because TS control-flow analysis does not widen callback assignments to
	// a captured `let`, which would leave it narrowed to `null` at the use.
	const streamBox = {
		/** @type {ReadableStreamDefaultController | null} */
		ctrl: null,
	};
	const body = new ReadableStream({
		start(c) {
			streamBox.ctrl = c;
		},
	});
	nextPostResponse = new Response(body, {
		status: 200,
		headers: { "Content-Type": "application/x-ndjson" },
	});
	click(tag2);
	// Dispatch-time retirement (manual review finding 5): the landing must
	// already be gone while the stream is still empty - the user is in the
	// regular chat view watching the provisional ellipsis, not stuck on the
	// scene waiting for the reply.
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error("FAIL: the landing must retire at dispatch time");
	const messages = document.getElementById("messages");
	if (messages?.hidden !== false)
		throw new Error("FAIL: dispatch-time retirement must unhide #messages");
	const ctrl = streamBox.ctrl;
	if (!ctrl) throw new Error("harness: the response stream never started");
	const encoder = new TextEncoder();
	ctrl.enqueue(
		encoder.encode(`${JSON.stringify({ type: "message", message: uNode })}\n`),
	);
	ctrl.enqueue(encoder.encode(`${JSON.stringify(chatCompletion)}\n`));
	ctrl.close();
	await new Promise((r) => setTimeout(r, 10));
	if (sentBodies.length !== before + 1)
		throw new Error(
			`FAIL: the SEND tag must fire exactly one chat POST — got ${sentBodies.length - before}`,
		);
	const sent = sentBodies[sentBodies.length - 1];
	if (sent.message !== expected)
		throw new Error(
			`FAIL: the sent text must be the tag's own final text — got ${JSON.stringify(sent.message)}`,
		);
	if (sent.kind !== "onboarding")
		throw new Error(
			`FAIL: the first-run onboarding send must tag the conversation kind "onboarding" — got ${JSON.stringify(sent.kind)}`,
		);
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error(
			"FAIL: the landing must retire once the conversation exists",
		);
	if (messages?.hidden !== false)
		throw new Error("FAIL: retirement must unhide #messages");
	// The completed send must clear its inflight guard, or later send tests
	// (which share module state) would be blocked by it.
	if (JD.state.inflightOps[""] === true)
		throw new Error("FAIL: the completed send must clear its inflight guard");
});

Deno.test("sheet: a valid submit sends the tag prompt, then the listing, through the real path and retires the surface", async () => {
	// The surface was retired by the previous test; the mount export is
	// idempotent create-if-absent, so re-mounting is legitimate here.
	window.mountOnboardingLanding();
	const tag1 = document.querySelector('.ob-tag[data-id="1"]');
	if (!tag1) throw new Error("harness: tag 1 is missing after re-mount");
	const prompt = tag1.querySelector(".ob-say")?.textContent ?? "";
	if (!prompt) throw new Error("harness: tag 1 has no prompt text");
	click(tag1);
	const ta = listing();
	const text = words(35);
	ta.value = text;
	fireInput(ta);
	const before = sentBodies.length;
	nextPostResponse = runStreamResponse([
		JSON.stringify({ type: "message", message: uNode }),
		JSON.stringify(chatCompletion),
	]);
	sheetForm().dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (
				new win.Event("submit", { bubbles: true, cancelable: true })
			)
		),
	);
	await new Promise((r) => setTimeout(r, 10));
	if (sentBodies.length !== before + 1)
		throw new Error(
			`FAIL: a valid submit must fire exactly one chat POST — got ${sentBodies.length - before}`,
		);
	const sent = sentBodies[sentBodies.length - 1];
	// Manual review finding 6: the sent user message leads with the tag-1
	// prompt text, then the pasted listing after a blank line.
	const composed = `${prompt}\n\n${text}`;
	if (sent.message !== composed)
		throw new Error(
			`FAIL: the sent text must be the tag prompt, a blank line, then the trimmed listing — got ${JSON.stringify(sent.message)}`,
		);
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error("FAIL: the landing must retire after the filing");
	if (document.getElementById("onboarding-sheet") !== null)
		throw new Error("FAIL: the sheet must be removed after the filing");
	// The badge trigger is not gated on the first run: it stays available
	// (hidden until the hover-dwell reveals it) after retirement.
	const badge = document.getElementById("onboarding-badge-btn");
	if (!badge)
		throw new Error("harness: the favicon badge is missing from index.html");
	if (badge.classList.contains("on"))
		throw new Error(
			"FAIL: the badge must stay parked (hidden) until the dwell reveals it",
		);
});

/* ------------------------------------------------------------------ */
/* The hover-dwell favicon badge (plan 0152 round 2)			*/
/* ------------------------------------------------------------------ */

/**
 * Dispatch a pointer event the way the wiring listens for it. happy-dom does
 * not synthesize mouse/pointer events from .focus()/.click(), so the tests
 * dispatch them explicitly.
 * @param {EventTarget} target
 * @param {string} type
 */
function firePointer(target, type) {
	target.dispatchEvent(
		/** @type {Event} */ (
			/** @type {unknown} */ (new win.Event(type, { bubbles: false }))
		),
	);
}

/** Let the dwell/hide timers (collapsed to 0 under reduced motion) fire. */
async function settleTimers() {
	await new Promise((r) => setTimeout(r, 10));
}

Deno.test("badge: the hover dwell reveals it, the press mounts the scene, the way back retires", async () => {
	const btn = document.getElementById("new-conv-btn");
	const badge = document.getElementById("onboarding-badge-btn");
	if (!btn) throw new Error("harness: the new-chat button is missing");
	if (!badge)
		throw new Error("harness: the favicon badge is missing from index.html");
	if (badge.classList.contains("on"))
		throw new Error(
			"FAIL: the badge must start parked (hidden) before any dwell",
		);
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error("precondition: the landing must be retired here");

	// A mouse leave before the dwell elapses must cancel the pending reveal.
	firePointer(btn, "mouseenter");
	firePointer(btn, "mouseleave");
	await settleTimers();
	if (badge.classList.contains("on"))
		throw new Error(
			"FAIL: a mouse leave before the dwell must cancel the reveal",
		);

	// The dwell itself reveals the badge in place (no DOM churn: the same
	// element, toggled).
	firePointer(btn, "mouseenter");
	await settleTimers();
	if (!badge.classList.contains("on"))
		throw new Error("FAIL: the ~1s dwell must reveal the badge");

	// The badge press mounts the landing regardless of conversation count and
	// must not double-fire the underlying New Chat button (the click is
	// stopped at the badge).
	const convBefore = sentBodies.length;
	click(badge);
	if (badge.classList.contains("on"))
		throw new Error("FAIL: the badge must retract after its press");
	const landing = document.getElementById("onboarding-landing");
	if (!landing) throw new Error("FAIL: the badge press must mount the landing");
	const messages = document.getElementById("messages");
	if (messages?.hidden !== true)
		throw new Error("FAIL: #messages must be hidden while the landing is up");
	const tags = document.querySelectorAll(".ob-tag");
	if (tags.length !== 3)
		throw new Error(`FAIL: expected 3 scene tags, got ${tags.length}`);
	if (sentBodies.length !== convBefore)
		throw new Error(
			"FAIL: the badge press must not double-fire the New Chat button",
		);

	// Way back: the landing's own quiet control retires the surface (no
	// conversation created) and restores the normal composer.
	const backBefore = sentBodies.length;
	const back = document.querySelector("#onboarding-landing .ob-back");
	if (!back)
		throw new Error("FAIL: the mounted landing must carry a way-back control");
	click(back);
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error("FAIL: retirement must remove the landing");
	if (messages?.hidden === true)
		throw new Error("FAIL: retirement must unhide the composer");
	if (sentBodies.length !== backBefore)
		throw new Error("FAIL: the way back must not create a conversation");
	if (badge.classList.contains("on"))
		throw new Error(
			"FAIL: the badge must stay parked while the surface is retired",
		);
});

Deno.test("badge: keyboard focus reveals it and the press works without any pointer", async () => {
	const btn = document.getElementById("new-conv-btn");
	const badge = document.getElementById("onboarding-badge-btn");
	if (!btn) throw new Error("harness: the new-chat button is missing");
	if (!badge)
		throw new Error("harness: the favicon badge is missing from index.html");
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error("precondition: the landing must be retired here");

	// The focus-visible path: tabbing to the New Chat button reveals the badge
	// immediately, no dwell required. happy-dom conflates :focus-visible with
	// :focus, so a real .focus() call is the keyboard-focus analogue; a
	// dispatched focus event on an unfocused button is the mouse-click-focus
	// analogue (covered by the round 4 test below).
	btn.focus();
	if (!badge.classList.contains("on"))
		throw new Error("FAIL: focusing the button must reveal the badge");

	// A real <button> is pressable via Enter/Space natively; the test drives
	// the same click path the keyboard produces.
	click(badge);
	const landing = document.getElementById("onboarding-landing");
	if (!landing) throw new Error("FAIL: the badge press must mount the landing");
	const back = document.querySelector("#onboarding-landing .ob-back");
	if (!back)
		throw new Error("FAIL: the mounted landing must carry a way-back control");
	click(back);
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error("FAIL: retirement must remove the landing");
});

/* ------------------------------------------------------------------ */
/* Plan 0152 round 3: badge / New Chat click semantics			*/
/* ------------------------------------------------------------------ */

Deno.test("round 3: the badge press opens a fresh new chat WITH the scene; New Chat opens one WITHOUT it", async () => {
	const btn = document.getElementById("new-conv-btn");
	const badge = document.getElementById("onboarding-badge-btn");
	if (!btn) throw new Error("harness: the new-chat button is missing");
	if (!badge)
		throw new Error("harness: the favicon badge is missing from index.html");
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		document.getElementById("current-conversation-id")
	);
	const headerInfo = document.getElementById("header-info");
	if (!convIdInput || !headerInfo)
		throw new Error("harness: the conversation header inputs are missing");

	// Precondition: park on an existing conversation. (The check is captured
	// as a boolean so TS does not narrow the property references to literals,
	// which would clash with the post-click comparisons below.)
	await window.showConversation("c1", "");
	const parkedOnC1 =
		headerInfo.innerText === "Conversation: c1" && convIdInput.value === "c1";
	if (!parkedOnC1)
		throw new Error(
			`FAIL: precondition — expected the c1 conversation open, got header "${headerInfo.innerText}" / conv id "${convIdInput.value}"`,
		);

	// The badge press strictly opens a new chat WITH the scene: the
	// conversation surface resets (fresh new chat) and the scene mounts.
	click(badge);
	if (convIdInput.value !== "")
		throw new Error(
			"FAIL: the badge press must reset to a fresh new chat (conv id cleared)",
		);
	if (headerInfo.innerText !== "New Conversation")
		throw new Error(
			`FAIL: the badge press must reset the header, got "${headerInfo.innerText}"`,
		);
	if (document.getElementById("onboarding-landing") === null)
		throw new Error("FAIL: the badge press must mount the scene");

	// New Chat strictly opens a new chat WITHOUT the scene: the scene must
	// never stick when leaving via the button.
	click(btn);
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error(
			"FAIL: New Chat must dismiss the scene — it must never stick",
		);
	if (convIdInput.value !== "" || headerInfo.innerText !== "New Conversation")
		throw new Error("FAIL: New Chat must keep the fresh new-chat state");
});

Deno.test("round 3: the scene never sticks — navigating to an existing conversation dismisses it", async () => {
	const badge = document.getElementById("onboarding-badge-btn");
	if (!badge)
		throw new Error("harness: the favicon badge is missing from index.html");

	// Mount the scene via the badge press.
	click(badge);
	if (document.getElementById("onboarding-landing") === null)
		throw new Error("FAIL: the badge press must mount the scene");

	// Navigate to an existing conversation: the scene must go with it.
	await window.showConversation("c1", "");
	if (document.getElementById("onboarding-landing") !== null)
		throw new Error(
			"FAIL: the scene must never stick after navigating to an existing conversation",
		);
	const messages = document.getElementById("messages");
	if (messages?.hidden === true)
		throw new Error("FAIL: navigating must unhide the composer");
});

/* ------------------------------------------------------------------ */
/* Plan 0152 round 4: reveal gating + icon size consistency			*/
/* ------------------------------------------------------------------ */

Deno.test("round 4: mouse-click focus must not reveal the badge; only keyboard focus does", async () => {
	const btn = document.getElementById("new-conv-btn");
	const badge = document.getElementById("onboarding-badge-btn");
	if (!btn) throw new Error("harness: the new-chat button is missing");
	if (!badge)
		throw new Error("harness: the favicon badge is missing from index.html");
	if (badge.classList.contains("on"))
		throw new Error("FAIL: the badge must start parked before this test");

	// Round 4 finding (f): a mouse click focuses the button, but mouse focus
	// does not match :focus-visible, so the badge must stay parked. happy-dom
	// conflates :focus with :focus-visible and synthetic events do not move
	// activeElement, so the closest analogue of mouse-click focus here is a
	// focus event dispatched on an unfocused button: the handler must gate on
	// the real focus state, not on the event alone.
	btn.blur();
	firePointer(btn, "focus");
	if (badge.classList.contains("on"))
		throw new Error(
			"FAIL: mouse-click focus must not reveal the badge (round 4 finding f)",
		);

	// Keyboard focus (a real .focus(), which in happy-dom makes the element
	// match :focus-visible) still reveals the badge immediately, no dwell.
	btn.focus();
	if (!badge.classList.contains("on"))
		throw new Error(
			"FAIL: keyboard focus must reveal the badge (round 4 finding f)",
		);
});

/* ------------------------------------------------------------------ */
/* CSS guards								*/
/* ------------------------------------------------------------------ */

Deno.test("CSS: onboarding.css is desktop-only, carries the injected bracket mask, and keys staging off the emitted classes", async () => {
	const css = await Deno.readTextFile(
		new URL("../onboarding.css", import.meta.url),
	);
	if (css.includes("__OBRACKET_MASK__"))
		throw new Error("onboarding.css: the mask placeholder was not injected");
	if (!css.includes("data:image/png;base64,"))
		throw new Error("onboarding.css: the bracket mask data URI is missing");
	if (/@media\s*\(\s*max-width/.test(css))
		throw new Error(
			"onboarding.css must not carry viewport media queries (desktop-only)",
		);
	if (!/--jd-mono/.test(css))
		throw new Error(
			"onboarding.css fonts must degrade to the app's --jd-mono stack (no webfonts)",
		);
	// Manual review finding 3's root cause was a CSS/markup class mismatch:
	// the staging selectors keyed .ob-spotN/.ob-ringN while the fx layer
	// emits class="spot spotN"/"ring ringN". Guard the unprefixed keys so
	// the mismatch cannot silently return.
	for (const n of ["1", "2", "3"]) {
		if (!css.includes(`.ob-wrap[data-hot="${n}"] .spot${n}`))
			throw new Error(
				`onboarding.css: the .spot${n} staging selector is missing (manual review finding 3)`,
			);
		if (!css.includes(`.ob-wrap[data-hot="${n}"] .ring${n}`))
			throw new Error(
				`onboarding.css: the .ring${n} staging selector is missing (manual review finding 3)`,
			);
	}
	// Manual review finding 1: the stage is sized from the landing's own
	// height (container query), not a magic viewport constant.
	if (!css.includes("container-type: size"))
		throw new Error(
			"onboarding.css: the landing must be a size container (finding 1)",
		);
	if (!css.includes("100cqh"))
		throw new Error(
			"onboarding.css: the stage width must derive from 100cqh (finding 1)",
		);
	// Manual review finding 2: the greet header is dead code and must stay removed.
	if (css.includes("ob-greet"))
		throw new Error(
			"onboarding.css: the dead .ob-greet styles must stay removed",
		);
});

Deno.test("CSS round 3: the sidebar clips horizontal overflow and the badge is a square, legible-on-hover target", async () => {
	const shell = await Deno.readTextFile(
		new URL("../shell.css", import.meta.url),
	);
	// Round 3 finding 1: #sidebar's overflow-y:auto forces overflow-x to
	// compute to auto, turning the sidebar into a scroll container on both
	// axes; the parked badge's translate then extended the scrollable area
	// and produced a horizontal scrollbar. overflow-x: clip removes the x
	// scroll container structurally, in every state.
	if (!/#sidebar\s*\{[^}]*overflow-x:\s*clip/s.test(shell))
		throw new Error(
			"shell.css: #sidebar must carry overflow-x: clip (round 3 finding 1)",
		);
	const css = await Deno.readTextFile(
		new URL("../onboarding.css", import.meta.url),
	);
	// Round 3 finding 4: the badge is a square click target covering the
	// overlapped portion of the New Chat button, with the button's corner
	// radius on its right edge.
	if (!/\.ob-favicon-badge\s*\{[^}]*aspect-ratio:\s*1/s.test(css))
		throw new Error(
			"onboarding.css: the badge must be a square click target (round 3 finding 4)",
		);
	if (!/border-radius:\s*0\s+6px\s+6px\s+0/.test(css))
		throw new Error(
			"onboarding.css: the badge's right corners must match the button's 6px radius (round 3 finding 4)",
		);
	// Round 3 finding 3: no white chip background, and hover must restore
	// the favicon image layer the global button:hover shorthand drops.
	if (/\.ob-favicon-badge\s*\{[^}]*background:\s*#fff/s.test(css))
		throw new Error(
			"onboarding.css: the badge must not carry a white background (round 3 finding 3)",
		);
	const hover = /\.ob-favicon-badge:hover\s*\{[^}]*\}/s.exec(css);
	if (!hover?.[0].includes("data:image/svg+xml"))
		throw new Error(
			"onboarding.css: the badge hover must restore the favicon image layer (round 3 finding 3)",
		);
});

Deno.test("CSS round 4: the badge icon computes the same background-size in both states", async () => {
	const css = await Deno.readTextFile(
		new URL("../onboarding.css", import.meta.url),
	);
	const base = /\.ob-favicon-badge\s*\{([^}]*)\}/s.exec(css);
	const hover = /\.ob-favicon-badge:hover\s*\{([^}]*)\}/s.exec(css);
	if (!base || !hover)
		throw new Error("FAIL: the badge base/hover rules must exist");
	// Round 4 finding (e): neither state may pin an explicit background size.
	// The emoji data-URI SVG has no intrinsic dimensions, so background-size
	// auto resolves large; the global button:hover shorthand resets the size
	// to auto, and the user endorsed that big look as the permanent one. The
	// round 3 base rule pinned `/ 1.2rem`, making the two states differ.
	// Both rules must also restate the full layer set identically (repeat,
	// position), so the only computed difference between the states is color.
	for (const [name, rule] of [
		["base", base[1]],
		["hover", hover[1]],
	]) {
		if (/background-size/.test(rule))
			throw new Error(
				`FAIL: the badge ${name} rule must not pin background-size (round 4 finding e)`,
			);
		if (/center\s*\//.test(rule))
			throw new Error(
				`FAIL: the badge ${name} rule's background shorthand must not carry an explicit size (round 4 finding e)`,
			);
		if (!rule.includes("data:image/svg+xml"))
			throw new Error(
				`FAIL: the badge ${name} rule must carry the emoji layer`,
			);
		if (!rule.includes("no-repeat center"))
			throw new Error(
				`FAIL: the badge ${name} rule must restate repeat/position identically`,
			);
	}
});
