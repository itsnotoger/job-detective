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

Deno.test("an error line throws a plain Error with the raw detail (regression)", async () => {
	const resp = fakeRunResponse([
		'{"type":"message","message":{"id":"m1"},"seq":1}',
		'{"type":"error","error":"provider exploded: HTTP 500","seq":2}',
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
	if (
		typeof window.RunStoppedError === "function" &&
		err instanceof window.RunStoppedError
	) {
		throw new Error(
			"an error line is NOT a stop (the terminals are distinguishable)",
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
