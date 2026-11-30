/// <reference path="../global.d.ts" />
/// <reference lib="deno.ns" />
/**
 * jdfetch_timeout_test.js — the jdFetch helper's timeout, driven through the
 * `window.__JD_CONFIG__` seam (the one fixed value kept in sync across the
 * backend reqwest client, the provisioner, and the frontend).
 *
 * The provisioner writes 600 to `.jd-config.js` as
 * `window.__JD_CONFIG__.requestTimeout`; config.js reads it into
 * `REQUEST_TIMEOUT_SECS`; jdFetch (utils.js) enforces it as the request limit.
 * These tests drive that seam with a TINY value (0.05s) so a real timer fires
 * inside the run, and exercise both limit semantics:
 *  - plain: wall-clock to response headers;
 *  - streaming: idle (re-armed on every body chunk) — a long-but-active stream
 *    is never capped on total wall-clock; only a stalled one (no data for the
 *    limit) aborts.
 *
 * The stubbed `fetch` IGNORES the signal (like the connectivity harness),
 * which is exactly why jdFetch uses `Promise.race` — the timeout must fire
 * even when fetch never settles and never honours the abort.
 *
 * Run: `deno task --cwd frontend test-one test/jdfetch_timeout_test.js`;
 * also part of `deno task --cwd frontend validate`.
 */

// `window` === the global object (classic-script `window.X` assignments land
// on the global, as in the browser).
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);

// The seam, driven with a TINY value so the real timer fires in-test (the
// provisioner writes 600 for production — the same code path, a different number).
const TINY_TIMEOUT_SECS = 0.05;
globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: TINY_TIMEOUT_SECS };

// config.js reads the seam (loud-fail if absent) and sets the globals;
// utils.js defines jdFetch + JDTimeoutError and reads REQUEST_TIMEOUT_SECS
// (the bare global config.js set) at call time.
await import("../config.js");
await import("../utils.js");

/**
 * A Response whose body paces `count` chunks `gapMs` apart, then closes.
 * @param {number} count
 * @param {number} gapMs
 * @returns {Response}
 */
function makePacedResponse(count, gapMs) {
	const encoder = new TextEncoder();
	const body = new ReadableStream({
		async start(controller) {
			for (let i = 0; i < count; i++) {
				controller.enqueue(encoder.encode(`chunk${i}`));
				if (i < count - 1) {
					await new Promise((r) => setTimeout(r, gapMs));
				}
			}
			controller.close();
		},
	});
	return new Response(body, { status: 200 });
}

/**
 * A Response whose body delivers exactly one chunk, then stalls (the second
 * read never resolves) — the idle-timeout trigger.
 * @returns {Response}
 */
function makeStallResponse() {
	const encoder = new TextEncoder();
	let delivered = false;
	const body = new ReadableStream({
		pull(controller) {
			if (!delivered) {
				delivered = true;
				controller.enqueue(encoder.encode("chunk0"));
				return;
			}
			// stall: no chunk, no close — the consumer's second read hangs
		},
	});
	return new Response(body, { status: 200 });
}

/**
 * The rejection reason of a promise (null if it resolved).
 * @param {Promise<unknown>} p
 * @returns {Promise<unknown>}
 */
function rejectOf(p) {
	return p.then(() => null, /** @type {(e: unknown) => unknown} */ ((e) => e));
}

Deno.test("plain: a hung fetch is capped on wall-clock (JDTimeoutError)", async () => {
	globalThis.fetch = () => new Promise(() => {}); // hangs forever, ignores the signal
	const limitMs = TINY_TIMEOUT_SECS * 1000;
	const err = await rejectOf(window.jdFetch("http://localhost:3004/hang"));
	if (err === null) throw new Error("a hung plain request must reject");
	if (!(err instanceof window.JDTimeoutError)) {
		throw new Error(`expected JDTimeoutError, got: ${String(err)}`);
	}
	if (err.name !== "JDTimeoutError") throw new Error(`name (got ${err.name})`);
	// raw detail, never a generic message: which request + the configured limit
	if (!err.message.includes("timed out"))
		throw new Error(`detail: ${err.message}`);
	if (!err.message.includes(String(limitMs))) {
		throw new Error(`the configured limit is in the detail: ${err.message}`);
	}
	if (!err.message.includes("wall-clock")) {
		throw new Error(
			`the plain (wall-clock) semantics are in the detail: ${err.message}`,
		);
	}
});

Deno.test("streaming: an active stream is NOT capped on total wall-clock (idle limit)", async () => {
	// 5 chunks, 20ms apart → ~80ms total (past the 50ms limit) with 20ms gaps
	// (under the 50ms idle window): an idle cap could never fire, so only a
	// wall-clock cap could — and that is exactly what this test rules out.
	globalThis.fetch = () => Promise.resolve(makePacedResponse(5, 20));
	const limitMs = TINY_TIMEOUT_SECS * 1000;
	const response = await window.jdFetch(
		"http://localhost:3004/stream",
		undefined,
		{ streaming: true },
	);
	if (!response.body) throw new Error("the streamed response must have a body");
	const reader = response.body.getReader();
	const decoder = new TextDecoder();
	const startedAt = Date.now();
	/** @type {string[]} */
	const chunks = [];
	while (true) {
		const { done, value } = await reader.read();
		if (done) break;
		chunks.push(decoder.decode(value));
	}
	const elapsed = Date.now() - startedAt;
	if (chunks.length !== 5) {
		throw new Error(
			`expected 5 chunks, got ${chunks.length}: ${chunks.join(",")}`,
		);
	}
	if (chunks[0] !== "chunk0" || chunks[4] !== "chunk4") {
		throw new Error(`chunk order/contents wrong: ${chunks.join(",")}`);
	}
	// The stream ran past the wall-clock limit without a timeout: the cap is
	// idle, not wall-clock. (A wall-clock cap would have rejected the read.)
	if (elapsed < limitMs) {
		throw new Error(
			`the stream should outlast the ${limitMs}ms limit; only ${elapsed}ms elapsed — the harness did not stretch past it`,
		);
	}
});

Deno.test("streaming: a stalled stream (no data for the limit) aborts (JDTimeoutError, idle)", async () => {
	globalThis.fetch = () => Promise.resolve(makeStallResponse());
	const response = await window.jdFetch(
		"http://localhost:3004/stall",
		undefined,
		{ streaming: true },
	);
	if (!response.body) throw new Error("the streamed response must have a body");
	const reader = response.body.getReader();
	const decoder = new TextDecoder();
	// the first chunk arrives before the stall
	const first = await reader.read();
	if (first.done) throw new Error("expected the first chunk, got done");
	if (decoder.decode(first.value) !== "chunk0") {
		throw new Error(
			`first chunk (got ${JSON.stringify(decoder.decode(first.value))})`,
		);
	}
	// the second read stalls → the idle timer fires → the read rejects
	const err = await rejectOf(reader.read());
	if (err === null) throw new Error("a stalled stream must reject");
	if (!(err instanceof window.JDTimeoutError)) {
		throw new Error(`expected JDTimeoutError, got: ${String(err)}`);
	}
	if (!err.message.includes("idle")) {
		throw new Error(`the idle semantics are in the detail: ${err.message}`);
	}
});
