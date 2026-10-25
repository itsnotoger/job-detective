/// <reference path="../global.d.ts" />
/// <reference lib="deno.ns" />
/**
 * utils_test.js — unit tests for `readRunResponse`'s terminal shapes (plan
 * 0111 Inc 4, D5).
 *
 * A run stream has exactly three terminal shapes: the type-less FINAL line
 * (the run completed — resolves), an `error` line (a mid-run failure — a
 * plain Error with the raw detail), and a `stopped` line (an explicit,
 * user-initiated stop — the run ended at a RESUMABLE leaf). The `stopped`
 * shape must be distinguishable from the other two (a thrown
 * `RunStoppedError`), because its callers treat it as a neutral ending —
 * final sync + notice — never a failure.
 *
 * utils.js assigns to `window` at the top level (a browser classic-script
 * global — absent in Deno 2, so the test DEFINES it on `globalThis` BEFORE
 * dynamically importing utils.js; a static import would hoist above the
 * stub). The stream fakes are REAL `Response` objects over
 * `ReadableStream`s — no shape casts.
 *
 * The rejection checks use `if (!(err instanceof Error)) throw` (NOT a
 * plain-assert on the instanceof): a type-guard expression used as a CALL
 * ARGUMENT does not persist its narrowing to later statements in checkJs
 * mode, so the property accesses (`err.message`, `err.seq`) would not
 * type-check. The if-form narrows for the rest of the block.
 *
 * Part of the gate: `deno task --cwd frontend test` (chained into
 * `validate`). Run directly: `deno test test/utils_test.js` FROM `frontend/`
 * (type-checks with the config's DOM lib — `deno check --check-js .` also
 * covers this file). From OUTSIDE the config directory add `--no-check`
 * (`deno test`'s default lib lacks the DOM the shared global .d.ts files
 * need; there, `deno check --check-js .` is the type-checking authority).
 */

globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);

await import("../utils.js");

/**
 * A fake run response: a real `Response` whose body is the given NDJSON
 * lines (each newline-terminated, as the backend emits them).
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
 * Run the stream to its outcome; resolves to the rejected value (null when
 * the run resolved successfully).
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
