/// <reference path="../global.d.ts" />
/// <reference lib="deno.ns" />

globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);

const TINY_TIMEOUT_SECS = 0.05;
globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: TINY_TIMEOUT_SECS };

await import("../config.js");
await import("../utils.js");

/**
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
		},
	});
	return new Response(body, { status: 200 });
}

/**
 * @param {Promise<unknown>} p
 * @returns {Promise<unknown>}
 */
function rejectOf(p) {
	return p.then(() => null, /** @type {(e: unknown) => unknown} */ ((e) => e));
}

Deno.test("plain: a hung fetch is capped on wall-clock (JDTimeoutError)", async () => {
	globalThis.fetch = () => new Promise(() => {});
	const limitMs = TINY_TIMEOUT_SECS * 1000;
	const err = await rejectOf(window.jdFetch("http://localhost:3004/hang"));
	if (err === null) throw new Error("a hung plain request must reject");
	if (!(err instanceof window.JDTimeoutError)) {
		throw new Error(`expected JDTimeoutError, got: ${String(err)}`);
	}
	if (err.name !== "JDTimeoutError") throw new Error(`name (got ${err.name})`);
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
	const first = await reader.read();
	if (first.done) throw new Error("expected the first chunk, got done");
	if (decoder.decode(first.value) !== "chunk0") {
		throw new Error(
			`first chunk (got ${JSON.stringify(decoder.decode(first.value))})`,
		);
	}
	const err = await rejectOf(reader.read());
	if (err === null) throw new Error("a stalled stream must reject");
	if (!(err instanceof window.JDTimeoutError)) {
		throw new Error(`expected JDTimeoutError, got: ${String(err)}`);
	}
	if (!err.message.includes("idle")) {
		throw new Error(`the idle semantics are in the detail: ${err.message}`);
	}
});
