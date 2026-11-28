/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * Plan 0138 Phase 3a — console hygiene gates:
 *
 * 1. ZERO-CONSOLE regression: the per-render / per-navigation ops
 *    (renderTree, appendMessage, renderNavigation, navigateBranch) must
 *    produce no console output at all. Per-render residue is debug leftover
 *    AND breaks Chrome's identical-line stacking of the stackable failure
 *    lines below (any interleaved line splits the xN stack).
 *
 * 2. FAILURE-STREAK logging (recordRequestFailure / recordRequestSuccess,
 *    utils.js) at both endpoints (pollOnce, fetchConversations):
 *    - first failure of a streak: exactly one full-detail console.error
 *      (status + response body, never obfuscated);
 *    - every repeat: one STATIC line, a pure function of endpoint +
 *      condition — byte-identical across repeats so Chrome stacks it (xN);
 *      a condition flip (e.g. a status change) changes the string and starts
 *      a new stack;
 *    - recovery: exactly one line on the first success after ≥1 failure
 *      ("recovered after N failed requests"), then the streak resets;
 *    - network-level failures (fetch throws): NO line of ours on the
 *      failure — the browser already logs the stackable `GET <url>
 *      net::ERR_*` line at the fetch site — but the failure is still
 *      counted, so the recovery line carries the count.
 *
 * Every request in a scenario is a discrete phase: the capture is cleared
 * before each request, and every scenario ends on a recovery (streaks back
 * at 0), so the per-endpoint streak state is clean for the next scenario.
 *
 * Harness: the full classic-script closure of index.html (every local
 * `<script src>`, in document order) loaded in a single indirect eval,
 * exactly as the browser resolves the cross-file refs - matching the other
 * DOM tests.
 *
 * Run: `deno test --config test/deno.json test/console_hygiene_dom_test.js`
 * (from frontend/).
 */

const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

/**
 * fetch stub: valid JSON per route by default; a per-route override
 * (status + body, or "throw" to simulate a network-level failure) wins when
 * set. The failure tests drive pollOnce / fetchConversations directly, so
 * the override is only live while a scenario is mid-streak.
 */
/**
 * @typedef {{ status: number, body: string } | "throw"} RouteOverride
 */
/** @type {Map<string, RouteOverride>} */
const routeOverrides = new Map();

/**
 * @param {string | Request | URL} input
 * @returns {Promise<Response>}
 */
globalThis.fetch = (input) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	const override = routeOverrides.get(path);
	if (override === "throw") {
		return Promise.reject(
			new TypeError(`Failed to fetch (simulated network failure for ${path})`),
		);
	}
	if (override) {
		return Promise.resolve(
			new Response(override.body, {
				status: override.status,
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
if (localSrcs.length === 0)
	throw new Error("harness: derived no local <script src> from index.html");
const resolvedSrcs = localSrcs.map((src) => new URL(src, indexUrl));
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

// No-op the recurring generations poll (it would hang the runner).
window.discoverActiveGenerations = async () => {};

// --- console capture -------------------------------------------------------
/**
 * @typedef {{ level: string, args: unknown[] }} CapturedLine
 */
/** @type {CapturedLine[]} */
const captured = [];
console.log = (...args) => {
	captured.push({ level: "log", args });
};
console.warn = (...args) => {
	captured.push({ level: "warn", args });
};
console.error = (...args) => {
	captured.push({ level: "error", args });
};
console.info = (...args) => {
	captured.push({ level: "info", args });
};
console.debug = (...args) => {
	captured.push({ level: "debug", args });
};

/** @returns {string} a compact dump of every captured line */
const dump = () =>
	JSON.stringify(captured.map((l) => ({ level: l.level, args: l.args })));

/**
 * Start a request phase: clear the capture, then the caller issues the
 * request and asserts on the (now per-request) capture.
 */
const beginPhase = () => {
	captured.length = 0;
};

/**
 * Assert the captured lines of the current phase are EXACTLY the expected
 * single-arg error lines, in order.
 * @param {string} label
 * @param {string[]} expectedFirstArgs
 */
function assertExactLines(label, expectedFirstArgs) {
	if (captured.length !== expectedFirstArgs.length) {
		throw new Error(
			`${label}: expected exactly ${expectedFirstArgs.length} line(s) — got ${captured.length}: ${dump()}`,
		);
	}
	for (let i = 0; i < expectedFirstArgs.length; i++) {
		const line = captured[i];
		if (line.args.length !== 1 || line.args[0] !== expectedFirstArgs[i]) {
			throw new Error(
				`${label}: line ${i + 1} must be exactly ${JSON.stringify(expectedFirstArgs[i])} — got ${JSON.stringify(line.args)}`,
			);
		}
	}
}

/**
 * Assert the current phase captured exactly one full-detail first-failure
 * line: console.error([staticPrefix, detail]) where detail contains the raw
 * body/error text (never obfuscated).
 * @param {string} label
 * @param {string} staticPrefix
 * @param {string} detailMustContain
 */
function assertFirstFailureLine(label, staticPrefix, detailMustContain) {
	if (captured.length !== 1) {
		throw new Error(
			`${label}: expected exactly 1 line (the full-detail first failure) — got ${captured.length}: ${dump()}`,
		);
	}
	const line = captured[0];
	if (
		line.level !== "error" ||
		line.args.length !== 2 ||
		line.args[0] !== staticPrefix
	) {
		throw new Error(
			`${label}: first failure must be console.error([${JSON.stringify(staticPrefix)}, detail]) — got ${JSON.stringify(line)}`,
		);
	}
	if (!String(line.args[1]).includes(detailMustContain)) {
		throw new Error(
			`${label}: the raw detail must be passed through (never obfuscated) — expected ${JSON.stringify(detailMustContain)} in ${JSON.stringify(String(line.args[1]))}`,
		);
	}
}

// --- Test 1: zero-console regression ----------------------------------------

/** @type {Message} */
const zcU = {
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q" }],
	run_id: null,
	stop_reason: null,
	variant: 0,
	parent_id: null,
	provisional: false,
	unseen: false,
};
/** @type {Message} */
const zcA1 = {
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
/** @type {Message} */
const zcA2 = {
	id: "a2",
	role: "assistant",
	content: [{ type: "text", text: "answer two" }],
	run_id: "r_a2",
	stop_reason: "end_turn",
	variant: 2,
	parent_id: "u1",
	provisional: false,
	unseen: false,
};

Deno.test("0138 3a: renderTree / appendMessage / renderNavigation / navigateBranch are console-silent", () => {
	const seed = () => {
		JD.state.messageById = { u1: zcU, a1: zcA1, a2: zcA2 };
		JD.state.bvcv = { u1: 1 };
		JD.state.activePath = [
			["u1", 0],
			["a1", 1],
		];
		JD.state.justSeenNodeIds = [];
		buildTree();
	};
	const messagesEl = /** @type {HTMLElement} */ (
		document.getElementById("messages")
	);

	seed();
	messagesEl.innerHTML = "";
	captured.length = 0;

	window.renderTree();

	messagesEl.innerHTML = "";
	window.appendMessage("user", [{ type: "text", text: "hello" }], "u9");

	messagesEl.innerHTML = "";
	window.renderNavigation(
		[
			["u1", 0],
			["a1", 1],
		],
		[
			["u1", 0],
			["a2", 2],
		],
	);

	// navigateBranch drives the REAL renderNavigation internally.
	seed();
	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = "c1";
	navigateBranch("a1", 1);
	window.cancelViewFlush();

	if (JD.state.bvcv.u1 !== 2) {
		throw new Error(
			`harness: navigateBranch did not run (bvcv[u1] must move to 2) — got ${JSON.stringify(JD.state.bvcv.u1)}`,
		);
	}
	if (captured.length !== 0) {
		throw new Error(
			`per-render / per-navigation ops must be CONSOLE-SILENT (residue is debug leftover and breaks Chrome's identical-line stacking of the stackable failure lines) — got ${captured.length} line(s): ${dump()}`,
		);
	}
});

// --- Test 2: pollOnce HTTP-error streak --------------------------------------

Deno.test("0138 3a: pollOnce HTTP-error streak — full first, byte-identical repeats, status flip, recovery", async () => {
	routeOverrides.set("/generations", { status: 500, body: "upstream boom" });

	beginPhase();
	await window.pollOnce();
	assertFirstFailureLine(
		"pollOnce/HTTP",
		"GET /generations failed (HTTP 500):",
		"upstream boom",
	);

	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP repeat 1", [
		"GET /generations still failing: HTTP 500",
	]);
	const repeat1 = captured[0];

	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP repeat 2", [
		"GET /generations still failing: HTTP 500",
	]);
	const repeat2 = captured[0];

	// The repeat lines must be BYTE-IDENTICAL (Chrome stacks them xN).
	if (JSON.stringify(repeat1.args) !== JSON.stringify(repeat2.args)) {
		throw new Error(
			`repeat lines must be byte-identical — got ${JSON.stringify(repeat1.args)} vs ${JSON.stringify(repeat2.args)}`,
		);
	}

	// Status flip mid-streak: the condition changes, so does the string — a
	// new stack, still static.
	routeOverrides.set("/generations", { status: 503, body: "still down" });
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP flip", [
		"GET /generations still failing: HTTP 503",
	]);
	if (JSON.stringify(captured[0].args) === JSON.stringify(repeat2.args)) {
		throw new Error(
			"a condition flip (status 500 -> 503) must change the static line (new stack) — the 503 line is byte-identical to the 500 line",
		);
	}

	// Recovery: exactly one line, with the streak count (4 failures).
	routeOverrides.delete("/generations");
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP recovery", [
		"GET /generations: recovered after 4 failed requests",
	]);

	// Steady success after recovery: nothing.
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP steady", []);
});

// --- Test 3: pollOnce non-JSON streak ----------------------------------------

Deno.test("0138 3a: pollOnce non-JSON streak — full first, static repeat, recovery", async () => {
	routeOverrides.set("/generations", { status: 200, body: "this is not json" });

	beginPhase();
	await window.pollOnce();
	assertFirstFailureLine(
		"pollOnce/non-JSON",
		"GET /generations failed (non-JSON response):",
		"JSON",
	);
	if (!(captured[0].args[1] instanceof Error)) {
		throw new Error(
			`the raw parse error must be passed through (never obfuscated) — got ${JSON.stringify(String(captured[0].args[1]))}`,
		);
	}

	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/non-JSON repeat", [
		"GET /generations still failing: non-JSON response",
	]);

	routeOverrides.delete("/generations");
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/non-JSON recovery", [
		"GET /generations: recovered after 2 failed requests",
	]);
});

// --- Test 4: pollOnce network-throw streak -----------------------------------

Deno.test("0138 3a: pollOnce network-throw — silent failures, recovery line carries the count", async () => {
	routeOverrides.set("/generations", "throw");
	beginPhase();
	await window.pollOnce();
	beginPhase();
	await window.pollOnce();
	beginPhase();
	await window.pollOnce();
	if (captured.length !== 0) {
		throw new Error(
			`network-down failures must log NOTHING of ours (the browser's own stackable \`GET <url> net::ERR_*\` line is the single log line; ours would break its stack) — got ${captured.length} line(s): ${dump()}`,
		);
	}

	routeOverrides.delete("/generations");
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/network recovery", [
		"GET /generations: recovered after 3 failed requests",
	]);

	// Singular form for a one-failure streak.
	routeOverrides.set("/generations", "throw");
	beginPhase();
	await window.pollOnce();
	routeOverrides.delete("/generations");
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/network recovery (singular)", [
		"GET /generations: recovered after 1 failed request",
	]);
});

// --- Test 5: fetchConversations streaks --------------------------------------

Deno.test("0138 3a: fetchConversations HTTP streak — full first, byte-identical repeats, flip, recovery", async () => {
	routeOverrides.set("/conversations", { status: 500, body: "list boom" });

	beginPhase();
	await window.fetchConversations();
	assertFirstFailureLine(
		"fetchConversations/HTTP",
		"GET /conversations failed (HTTP 500):",
		"list boom",
	);

	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/HTTP repeat 1", [
		"GET /conversations still failing: HTTP 500",
	]);
	const repeat1 = captured[0];

	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/HTTP repeat 2", [
		"GET /conversations still failing: HTTP 500",
	]);
	const repeat2 = captured[0];

	if (JSON.stringify(repeat1.args) !== JSON.stringify(repeat2.args)) {
		throw new Error(
			`repeat lines must be byte-identical — got ${JSON.stringify(repeat1.args)} vs ${JSON.stringify(repeat2.args)}`,
		);
	}

	routeOverrides.set("/conversations", { status: 503, body: "still down" });
	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/HTTP flip", [
		"GET /conversations still failing: HTTP 503",
	]);
	if (JSON.stringify(captured[0].args) === JSON.stringify(repeat2.args)) {
		throw new Error(
			"a condition flip (status 500 -> 503) must change the static line (new stack) — the 503 line is byte-identical to the 500 line",
		);
	}

	routeOverrides.delete("/conversations");
	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/HTTP recovery", [
		"GET /conversations: recovered after 4 failed requests",
	]);
	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/HTTP steady", []);
});

Deno.test("0138 3a: fetchConversations non-array streak — full first, static repeat, recovery", async () => {
	routeOverrides.set("/conversations", { status: 200, body: '{"id":1}' });

	beginPhase();
	await window.fetchConversations();
	assertFirstFailureLine(
		"fetchConversations/non-array",
		"GET /conversations failed (non-array response):",
		'{"id":1}',
	);

	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/non-array repeat", [
		"GET /conversations still failing: non-array response",
	]);

	routeOverrides.delete("/conversations");
	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/non-array recovery", [
		"GET /conversations: recovered after 2 failed requests",
	]);
});

Deno.test("0138 3a: fetchConversations non-JSON parse — full-detail first, byte-identical static repeats, recovery", async () => {
	routeOverrides.set("/conversations", {
		status: 200,
		body: "not json at all",
	});

	beginPhase();
	await window.fetchConversations();
	assertFirstFailureLine(
		"fetchConversations/non-JSON",
		"GET /conversations failed (non-JSON response):",
		"JSON",
	);
	if (!(captured[0].args[1] instanceof Error)) {
		throw new Error(
			`the raw parse error must be passed through (never obfuscated) — got ${JSON.stringify(String(captured[0].args[1]))}`,
		);
	}

	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/non-JSON repeat 1", [
		"GET /conversations still failing: non-JSON response",
	]);
	const repeat1 = captured[0];

	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/non-JSON repeat 2", [
		"GET /conversations still failing: non-JSON response",
	]);
	const repeat2 = captured[0];

	if (JSON.stringify(repeat1.args) !== JSON.stringify(repeat2.args)) {
		throw new Error(
			`repeat lines must be byte-identical — got ${JSON.stringify(repeat1.args)} vs ${JSON.stringify(repeat2.args)}`,
		);
	}

	routeOverrides.delete("/conversations");
	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/non-JSON recovery", [
		"GET /conversations: recovered after 3 failed requests",
	]);
});

Deno.test("0138 3a: fetchConversations network-throw — silent failures, recovery line carries the count", async () => {
	routeOverrides.set("/conversations", "throw");
	beginPhase();
	await window.fetchConversations();
	beginPhase();
	await window.fetchConversations();
	if (captured.length !== 0) {
		throw new Error(
			`network-down failures must log NOTHING of ours (the browser's own stackable \`GET <url> net::ERR_*\` line is the single log line) — got ${captured.length} line(s): ${dump()}`,
		);
	}

	routeOverrides.delete("/conversations");
	beginPhase();
	await window.fetchConversations();
	assertExactLines("fetchConversations/network recovery", [
		"GET /conversations: recovered after 2 failed requests",
	]);
});

// --- Test 6: per-endpoint independence ----------------------------------------

Deno.test("0138 3a: streaks are per-endpoint — /generations and /conversations are independent", async () => {
	routeOverrides.set("/generations", { status: 500, body: "gen boom" });
	routeOverrides.set("/conversations", { status: 500, body: "conv boom" });

	beginPhase();
	await window.pollOnce();
	assertFirstFailureLine(
		"independence /generations",
		"GET /generations failed (HTTP 500):",
		"gen boom",
	);

	beginPhase();
	await window.fetchConversations();
	assertFirstFailureLine(
		"independence /conversations",
		"GET /conversations failed (HTTP 500):",
		"conv boom",
	);

	routeOverrides.delete("/generations");
	routeOverrides.delete("/conversations");
	beginPhase();
	await window.pollOnce();
	assertExactLines("independence /generations recovery", [
		"GET /generations: recovered after 1 failed request",
	]);
	beginPhase();
	await window.fetchConversations();
	assertExactLines("independence /conversations recovery", [
		"GET /conversations: recovered after 1 failed request",
	]);
});
