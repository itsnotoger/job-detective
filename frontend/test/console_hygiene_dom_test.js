/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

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

window.discoverActiveGenerations = async () => {};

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

/** @returns {string} */
const dump = () =>
	JSON.stringify(captured.map((l) => ({ level: l.level, args: l.args })));

const beginPhase = () => {
	captured.length = 0;
};

/**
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

	if (JSON.stringify(repeat1.args) !== JSON.stringify(repeat2.args)) {
		throw new Error(
			`repeat lines must be byte-identical — got ${JSON.stringify(repeat1.args)} vs ${JSON.stringify(repeat2.args)}`,
		);
	}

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

	routeOverrides.delete("/generations");
	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP recovery", [
		"GET /generations: recovered after 4 failed requests",
	]);

	beginPhase();
	await window.pollOnce();
	assertExactLines("pollOnce/HTTP steady", []);
});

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
