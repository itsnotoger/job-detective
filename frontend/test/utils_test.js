/// <reference path="../global.d.ts" />
/// <reference lib="deno.ns" />
/**
 * utils_test.js — unit tests for `readRunResponse`'s terminal shapes.
 *
 * Run from outside the frontend config dir with `--no-check`: `deno test`'s default
 * lib lacks the DOM the shared global .d.ts needs — there, `deno check --check-js .`
 * is the type-checking authority.
 */

globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);

await import("../utils.js");

/**
 * @param {string[]} lines
 * @returns {Response}
 */
function fakeRunResponse(lines) {
	const encoder = new TextEncoder();
	const stream = new ReadableStream({
		start(controller) {
			for (const line of lines) {
				controller.enqueue(encoder.encode(`${line}\n`));
			}
			controller.close();
		},
	});
	return new Response(stream);
}

/**
 * @param {Uint8Array[]} chunks
 * @returns {Response}
 */
function fakeRunResponseChunks(chunks) {
	const stream = new ReadableStream({
		start(controller) {
			for (const chunk of chunks) {
				controller.enqueue(chunk);
			}
			controller.close();
		},
	});
	return new Response(stream);
}

/**
 * @param {Response} resp
 * @returns {Promise<unknown>}
 */
async function rejectOf(resp) {
	return await window
		.readRunResponse(resp)
		.then(() => null, /** @type {(e: unknown) => unknown} */ ((e) => e));
}

Deno.test("a type-less final line resolves the run (regression)", async () => {
	const resp = fakeRunResponse([
		'{"type":"message","message":{"id":"m1"},"seq":1}',
		'{"conversation_id":"c1","branch_viewed_child_variant":{"u1":1}}',
	]);
	/** @type {JDWireMessage[]} */
	const seen = [];
	const result = /** @type {{conversation_id: string}} */ (
		await window.readRunResponse(resp, (row) => {
			seen.push(row);
		})
	);
	if (result.conversation_id !== "c1") {
		throw new Error("the final line is returned");
	}
	if (seen.length !== 1) {
		throw new Error("the relayed row reached onMessage");
	}
	if (seen[0].id !== "m1") {
		throw new Error("the relayed row is the full persisted row");
	}
});

Deno.test("an error line throws RunFailedError with the raw detail and the conversation_id", async () => {
	const resp = fakeRunResponse([
		'{"type":"message","message":{"id":"m1"},"seq":1}',
		'{"type":"error","error":"provider exploded: HTTP 500","conversation_id":"conv-minted","seq":2}',
	]);
	const err = await rejectOf(resp);
	if (err === null) throw new Error("an error line rejects the run");
	if (!(err instanceof Error)) {
		throw new Error(`rejected with an Error, got: ${String(err)}`);
	}
	if (!err.message.includes("provider exploded: HTTP 500")) {
		throw new Error(
			`the raw detail is preserved verbatim, got: ${err.message}`,
		);
	}
	if (typeof window.RunFailedError !== "function") {
		throw new Error(
			"window.RunFailedError is NOT exported (the error terminal must be distinguishable from the final and the stop)",
		);
	}
	if (!(err instanceof window.RunFailedError)) {
		throw new Error(
			`rejected with RunFailedError, got: ${err.constructor.name} — ${err.message}`,
		);
	}
	if (err.conversationId !== "conv-minted") {
		throw new Error(
			`the error line's conversation_id is carried (the client keys its U11 record off it), got: ${String(err.conversationId)}`,
		);
	}
	if (
		typeof window.RunStoppedError === "function" &&
		err instanceof window.RunStoppedError
	) {
		throw new Error(
			"an error line is NOT a stop (the terminals are distinguishable)",
		);
	}
});

Deno.test("an error line WITHOUT a conversation_id carries null (pre-field streams)", async () => {
	const resp = fakeRunResponse([
		'{"type":"message","message":{"id":"m1"},"seq":1}',
		'{"type":"error","error":"provider exploded","seq":2}',
	]);
	const err = await rejectOf(resp);
	if (err === null) throw new Error("an error line rejects the run");
	if (!(err instanceof window.RunFailedError)) {
		throw new Error(`rejected with RunFailedError, got: ${String(err)}`);
	}
	if (err.conversationId !== null) {
		throw new Error(
			`the absent conversation_id degrades to null, got: ${String(err.conversationId)}`,
		);
	}
});

Deno.test("a stopped line throws RunStoppedError carrying the seq (Inc 4 D5)", async () => {
	const resp = fakeRunResponse([
		'{"type":"message","message":{"id":"m1"},"seq":1}',
		'{"type":"stopped","seq":2}',
	]);
	const err = await rejectOf(resp);
	if (err === null) {
		throw new Error("a stopped run rejects (no silent completion)");
	}
	if (!(err instanceof Error)) {
		throw new Error(`rejected with an Error, got: ${String(err)}`);
	}
	if (typeof window.RunStoppedError !== "function") {
		throw new Error(
			"window.RunStoppedError is NOT exported (the stopped terminal must be distinguishable from the final and the error)",
		);
	}
	if (!(err instanceof window.RunStoppedError)) {
		throw new Error(
			`rejected with RunStoppedError, got: ${err.constructor.name} — ${err.message}`,
		);
	}
	if (err.seq !== 2) {
		throw new Error(`the terminal seq is carried, got: ${err.seq}`);
	}
});

Deno.test("a multi-byte char split across chunk boundaries decodes intact", async () => {
	const encoder = new TextEncoder();
	// é (U+00E9) is 0xC3 0xA9 in UTF-8; the split lands between the two bytes.
	const finalLine = '{"conversation_id":"c1","label":"café"}';
	const bytes = encoder.encode(`${finalLine}\n`);
	const c3 = bytes.indexOf(0xc3);
	if (c3 === -1) throw new Error("test setup: the final line must contain é");
	const resp = fakeRunResponseChunks([
		bytes.slice(0, c3 + 1),
		bytes.slice(c3 + 1),
	]);
	const result = /** @type {{label: string}} */ (
		await window.readRunResponse(resp)
	);
	if (!result.label.includes("é")) {
		throw new Error(
			`the multi-byte char survives the chunk boundary intact, got: ${JSON.stringify(result.label)}`,
		);
	}
	if (result.label.includes("\uFFFD")) {
		throw new Error(
			`no U+FFFD replacement chars, got: ${JSON.stringify(result.label)} — a multi-byte char split across chunk boundaries was corrupted`,
		);
	}
});
