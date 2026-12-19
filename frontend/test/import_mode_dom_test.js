/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	HTMLInputElement as HappyDomHTMLInputElement,
	HTMLSelectElement as HappyDomHTMLSelectElement,
	HTMLTextAreaElement as HappyDomHTMLTextAreaElement,
	Window as HappyDomWindow,
} from "happy-dom";

/**
 * Frontend guards for the import mode flow: default_off startup seeding, the
 * import launcher button flow, forced checkbox rendering for gated kinds,
 * viewed-kind resolution, and the first chat POST payload.
 */

// `window` === the global object (classic-script `window.X` assignments land on the global,
// as in the browser); `document` === this test's happy-dom document.
const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

// The app code narrows form controls with `instanceof`, so the harness must expose
// happy-dom's own element constructors on globalThis (double cast: the DOM lib's
// declared shape differs from happy-dom's).
globalThis.HTMLInputElement = /** @type {typeof HTMLInputElement} */ (
	/** @type {unknown} */ (HappyDomHTMLInputElement)
);
globalThis.HTMLSelectElement = /** @type {typeof HTMLSelectElement} */ (
	/** @type {unknown} */ (HappyDomHTMLSelectElement)
);
globalThis.HTMLTextAreaElement = /** @type {typeof HTMLTextAreaElement} */ (
	/** @type {unknown} */ (HappyDomHTMLTextAreaElement)
);
globalThis.HTMLButtonElement = /** @type {typeof HTMLButtonElement} */ (
	/** @type {unknown} */ (HappyDomHTMLButtonElement)
);

// config.js reads window.__JD_CONFIG__; without it init() would short-circuit
// into the setup-missing connection gate and never run the fetch flow.
globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };
// Deterministic reduced motion: the onboarding choreography's timers collapse to 0,
// firing on the next macrotask instead of real delays.
globalThis.matchMedia = () =>
	/** @type {MediaQueryList} */ (/** @type {unknown} */ ({ matches: true }));
Object.defineProperty(globalThis, "innerHeight", { value: 768 });

const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = bodyMatch[1];

const doc = /** @type {Document} */ (/** @type {unknown} */ (win.document));

// Mirrors the backend's real bag layout (backend/.config/tools/*): the
// onboarding bag is the default_off one and carries the import tool; the
// KIND_FORCED_BAGS names in state.js are these display names.
const TOOL_BAGS = /** @type {Array<JDToolBag>} */ ([
	{
		name: "Applications",
		description: "application tools",
		tools: [
			{ name: "create_application", description: "create" },
			{ name: "edit_job_details", description: "edit" },
			{ name: "get_application", description: "get" },
			{ name: "query_applications", description: "query" },
			{ name: "update_progress", description: "update" },
		],
	},
	{
		name: "Calibration",
		description: "calibration tools",
		tools: [
			{ name: "ask_calibration", description: "ask" },
			{ name: "get_question", description: "get" },
			{ name: "query_questions", description: "query" },
		],
	},
	{
		name: "Insights",
		description: "insight tools",
		tools: [{ name: "query_sql", description: "sql" }],
	},
	{
		name: "Onboarding",
		description: "onboarding tools",
		default_off: true,
		tools: [{ name: "import_application", description: "import" }],
	},
]);

/** @type {Array<{ method: string, path: string, body: unknown }>} */
const sentRequests = [];

// The status the stub answers POST / (the chat send) with; the kind-stamping
// test flips it to 400 so sendMessage's failure branch records the request
// body without needing a full run stream.
let chatPostStatus = 200;

globalThis.fetch = (
	/** @type {RequestInfo | URL} */ input,
	/** @type {RequestInit | undefined} */ init,
) => {
	const url =
		typeof input === "string"
			? input
			: input instanceof URL
				? input.href
				: input.url;
	const path = new URL(url).pathname;
	const method = init?.method ?? "GET";
	/** @type {unknown} */
	let parsedBody;
	if (typeof init?.body === "string") {
		parsedBody = JSON.parse(init.body);
	}
	sentRequests.push({ method, path, body: parsedBody });

	/** @type {unknown} */
	let body;
	let status = 200;
	if (path === "/" && method === "GET") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/" && method === "POST") {
		status = chatPostStatus;
		body = { error: "stub chat failure" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: TOOL_BAGS };
	} else if (path === "/conversations") {
		body = [];
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
	} else {
		body = {};
	}
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status,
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
/** @type {string[]} */
const loadedTexts = [];
for (const src of localSrcs) {
	loadedTexts.push(await Deno.readTextFile(new URL(src, indexUrl)));
}
// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll: its recurring setInterval would hang the runner.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

const updateToolToggles = /** @type {() => void} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["updateToolToggles"]
);
const effectiveEnabledTools = /** @type {() => Array<string>} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["effectiveEnabledTools"]
);
const sendMessage = /** @type {(text: string) => Promise<boolean>} */ (
	// biome-ignore lint/complexity/useLiteralKeys: undeclared browser global
	/** @type {Record<string, unknown>} */ (globalThis)["sendMessage"]
);

/** @param {string} bagName */
function bagLabel(bagName) {
	const label = doc.querySelector(
		`#tool-toggles .tool-bag-toggle[data-bag-name="${bagName}"]`,
	);
	if (!label)
		throw new Error(
			`FAIL: no toggle rendered for bag "${bagName}" (updateToolToggles keys labels by data-bag-name)`,
		);
	return /** @type {HTMLElement} */ (label);
}

/** @param {string} bagName */
function bagCheckbox(bagName) {
	const cb = /** @type {HTMLInputElement | null} */ (
		bagLabel(bagName).querySelector("input")
	);
	if (!cb) throw new Error(`FAIL: bag "${bagName}" toggle has no checkbox`);
	return cb;
}

/** @param {HTMLInputElement} cb */
function cbState(cb) {
	return `checked=${String(cb.checked)} disabled=${String(cb.disabled)} title=${JSON.stringify(cb.title)}`;
}

/**
 * @param {string} bagName
 * @param {boolean} forced
 */
function assertMergedTooltip(bagName, forced) {
	const bag = TOOL_BAGS.find((b) => b.name === bagName);
	if (!bag) throw new Error(`harness: no fixture bag "${bagName}"`);
	const title = bagLabel(bagName).title;
	if (!title.includes(bag.description)) {
		throw new Error(
			`FAIL: bag ${bagName}'s label tooltip must carry its description, got ${JSON.stringify(title)}`,
		);
	}
	const toolNames = bag.tools.map((t) => t.name);
	if (!title.includes(`Tools: ${toolNames.join(", ")}`)) {
		throw new Error(
			`FAIL: bag ${bagName}'s label tooltip must list its tools, got ${JSON.stringify(title)}`,
		);
	}
	if (forced) {
		if (!title.includes("required tool for this conversation kind")) {
			throw new Error(
				`FAIL: the forced ${bagName} bag's label tooltip must carry the forced explanation, got ${JSON.stringify(title)}`,
			);
		}
	} else if (title.includes("required tool for this conversation kind")) {
		throw new Error(
			`FAIL: the unforced ${bagName} bag's label tooltip carries no forced explanation, got ${JSON.stringify(title)}`,
		);
	}
	const cb = bagCheckbox(bagName);
	if (cb.title !== "") {
		throw new Error(
			`FAIL: bag ${bagName}'s checkbox carries no tooltip of its own (the control is one hover target), got ${JSON.stringify(cb.title)}`,
		);
	}
}

function resetViewport() {
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		doc.getElementById("current-conversation-id")
	);
	if (convIdInput) convIdInput.value = "";
	JD.state.pendingConversationKind = undefined;
	JD.state.conversations = [];
	updateToolToggles();
}

Deno.test("startup: default_off bags seed unchecked, every other bag seeds checked", () => {
	const enabled = JD.state.enabledTools;
	// The wire contract: fetchTools seeds JD.state.enabledTools from the bags
	// the backend did NOT flag default_off.
	for (const bag of TOOL_BAGS) {
		for (const tool of bag.tools) {
			const expected = !bag.default_off;
			const actual = enabled.includes(tool.name);
			if (actual !== expected) {
				throw new Error(
					`FAIL: tool ${tool.name} (bag ${bag.name}, default_off=${String(Boolean(bag.default_off))}) is ${actual ? "enabled" : "disabled"} at startup, expected ${expected ? "enabled" : "disabled"}`,
				);
			}
		}
	}
	const onboardingCb = bagCheckbox("Onboarding");
	if (onboardingCb.checked) {
		throw new Error(
			`FAIL: the default_off Onboarding bag must render UNCHECKED at startup, got ${cbState(onboardingCb)}`,
		);
	}
	if (onboardingCb.disabled) {
		throw new Error(
			`FAIL: the default_off Onboarding bag must render ENABLED (user-controlled) at startup, got ${cbState(onboardingCb)}`,
		);
	}
	assertMergedTooltip("Onboarding", false);
	for (const bagName of ["Applications", "Calibration", "Insights"]) {
		const cb = bagCheckbox(bagName);
		if (!cb.checked) {
			throw new Error(
				`FAIL: the non-default_off ${bagName} bag must render CHECKED at startup, got ${cbState(cb)}`,
			);
		}
		if (cb.disabled) {
			throw new Error(
				`FAIL: the non-default_off ${bagName} bag must render ENABLED at startup, got ${cbState(cb)}`,
			);
		}
	}
	const eff = effectiveEnabledTools();
	if (eff.length !== enabled.length) {
		throw new Error(
			`FAIL: with no viewed kind, effectiveEnabledTools must equal the user's enabledTools, got ${eff.length} vs ${enabled.length}`,
		);
	}
	if (eff.includes("import_application")) {
		throw new Error(
			"FAIL: the default_off Onboarding tool must not be effective at startup",
		);
	}
});

Deno.test("launcher: #apps-import-btn click arms the import kind, starts a new conversation, and forces the gated bags", async () => {
	resetViewport();
	const btn = doc.getElementById("apps-import-btn");
	if (!btn)
		throw new Error(
			"FAIL: #apps-import-btn is missing from index.html (the import launcher)",
		);
	const requestsBefore = sentRequests.length;

	btn.click();
	// Let createNewConversation's fetchConversations microtask land.
	await new Promise((r) => setTimeout(r, 0));

	if (JD.state.pendingConversationKind !== "import") {
		throw new Error(
			`FAIL: the import launcher must arm pendingConversationKind "import", got ${JSON.stringify(JD.state.pendingConversationKind)}`,
		);
	}
	const convListFetches = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.method === "GET" && r.path === "/conversations");
	if (convListFetches.length !== 1) {
		throw new Error(
			`FAIL: the launcher must refetch the conversation list exactly once (createNewConversation), got ${convListFetches.length} GET /conversations`,
		);
	}
	if (
		doc.querySelector("#main-pane .view.active")?.id !== "conversation-view"
	) {
		throw new Error(
			`FAIL: the launcher must switch to the conversation view, got active view ${JSON.stringify(doc.querySelector("#main-pane .view.active")?.id)}`,
		);
	}
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		doc.getElementById("current-conversation-id")
	);
	if (convIdInput?.value !== "") {
		throw new Error(
			`FAIL: createNewConversation must clear the open-conversation input, got ${JSON.stringify(convIdInput?.value)}`,
		);
	}
	const forced = ["Applications", "Onboarding"];
	for (const bagName of forced) {
		const cb = bagCheckbox(bagName);
		if (!cb.checked) {
			throw new Error(
				`FAIL: the ${bagName} bag is forced for the import kind and must render CHECKED, got ${cbState(cb)}`,
			);
		}
		if (!cb.disabled) {
			throw new Error(
				`FAIL: the ${bagName} bag is forced for the import kind and must render DISABLED, got ${cbState(cb)}`,
			);
		}
		assertMergedTooltip(bagName, true);
	}
	for (const bagName of ["Calibration", "Insights"]) {
		const cb = bagCheckbox(bagName);
		if (cb.disabled) {
			throw new Error(
				`FAIL: the ${bagName} bag is not forced for the import kind and must stay user-controlled, got ${cbState(cb)}`,
			);
		}
		assertMergedTooltip(bagName, false);
	}
	// The override is a view-scoped computation only: the user's toggle state
	// is never mutated by it (state.js contract).
	if (JD.state.enabledTools.includes("import_application")) {
		throw new Error(
			"FAIL: the forced override must never mutate JD.state.enabledTools (the Onboarding tool leaked into the user's toggle state)",
		);
	}
	const eff = effectiveEnabledTools();
	for (const name of ["import_application", "query_sql"]) {
		if (!eff.includes(name)) {
			throw new Error(
				`FAIL: the effective tool set must include the forced ${name} while the import kind is pending, got ${JSON.stringify(eff)}`,
			);
		}
	}
	JD.state.pendingConversationKind = undefined;
	updateToolToggles();
	const onboardingCb = bagCheckbox("Onboarding");
	if (onboardingCb.disabled) {
		throw new Error(
			`FAIL: clearing the pending kind must re-enable the Onboarding bag, got ${cbState(onboardingCb)}`,
		);
	}
	if (onboardingCb.checked) {
		throw new Error(
			`FAIL: after clearing the pending kind the Onboarding bag must reflect the user's toggle state (unchecked at startup), got ${cbState(onboardingCb)}`,
		);
	}
	const insightsCb = bagCheckbox("Insights");
	if (insightsCb.disabled) {
		throw new Error(
			`FAIL: clearing the pending kind must re-enable the Insights bag, got ${cbState(insightsCb)}`,
		);
	}
	if (effectiveEnabledTools().includes("import_application")) {
		throw new Error(
			"FAIL: after clearing the pending kind the Onboarding tool must drop out of the effective set",
		);
	}
});

Deno.test("viewed kind: the open-conversation input resolves the forced bags per kind", () => {
	resetViewport();
	const convIdInput = /** @type {HTMLInputElement | null} */ (
		doc.getElementById("current-conversation-id")
	);
	if (!convIdInput)
		throw new Error(
			"harness: #current-conversation-id missing from index.html",
		);
	JD.state.conversations = [
		{
			id: "c1",
			title: "Gated",
			model_id: null,
			kind: /** @type {JDConversationKind} */ ("import"),
			unseen: false,
			revision: 1,
			last_seen_revision: 1,
			updated_at: "2026-01-01T00:00:00Z",
		},
	];

	/**
	 * @param {ReadonlyArray<string>} forcedNames the bags expected to be forced
	 */
	function assertForced(forcedNames) {
		for (const bag of TOOL_BAGS) {
			const cb = bagCheckbox(bag.name);
			const shouldForce = forcedNames.includes(bag.name);
			if (shouldForce) {
				if (!cb.checked || !cb.disabled) {
					throw new Error(
						`FAIL: bag ${bag.name} must be forced (checked + disabled) for kind ${JSON.stringify(convIdInput?.value && JD.state.conversations[0]?.kind)}, got ${cbState(cb)}`,
					);
				}
				assertMergedTooltip(bag.name, true);
			} else if (cb.disabled) {
				throw new Error(
					`FAIL: bag ${bag.name} must stay user-controlled for the viewed kind, got ${cbState(cb)}`,
				);
			} else {
				assertMergedTooltip(bag.name, false);
			}
		}
	}

	convIdInput.value = "c1";
	updateToolToggles();
	assertForced(["Applications", "Onboarding"]);

	// onboarding forces only the Onboarding bag.
	JD.state.conversations[0].kind = "onboarding";
	updateToolToggles();
	assertForced(["Onboarding"]);

	JD.state.conversations[0].kind = "insight";
	updateToolToggles();
	assertForced(["Insights"]);

	JD.state.conversations[0].kind = "chat";
	updateToolToggles();
	assertForced([]);

	convIdInput.value = "nope";
	updateToolToggles();
	assertForced([]);

	// With no conversation open, the pending kind stands in (the launcher's
	// window before the first chat POST adopts a real conversation).
	convIdInput.value = "";
	JD.state.pendingConversationKind = "import";
	updateToolToggles();
	assertForced(["Applications", "Onboarding"]);

	resetViewport();
	assertForced([]);
});

Deno.test("the first chat POST after the import launcher carries kind 'import' and the effective tools", async () => {
	resetViewport();
	const btn = doc.getElementById("apps-import-btn");
	if (!btn)
		throw new Error(
			"FAIL: #apps-import-btn is missing from index.html (the import launcher)",
		);
	btn.click();
	if (JD.state.pendingConversationKind !== "import") {
		throw new Error(
			`FAIL: the import launcher must arm pendingConversationKind "import", got ${JSON.stringify(JD.state.pendingConversationKind)}`,
		);
	}
	chatPostStatus = 400;
	const requestsBefore = sentRequests.length;
	let sendOk;
	try {
		sendOk = await sendMessage("hello import");
	} finally {
		chatPostStatus = 200;
	}
	if (sendOk !== false) {
		throw new Error(
			`FAIL: a 400 chat send must report failure, got ${String(sendOk)}`,
		);
	}
	const posts = sentRequests
		.slice(requestsBefore)
		.filter((r) => r.method === "POST" && r.path === "/");
	if (posts.length !== 1) {
		throw new Error(
			`FAIL: the send must issue exactly one chat POST, got ${posts.length}`,
		);
	}
	const body = /** @type {Record<string, unknown>} */ (
		/** @type {unknown} */ (posts[0].body)
	);
	if (body.kind !== "import") {
		throw new Error(
			`FAIL: the first chat POST must carry kind "import" (the backend creates the conversation with that kind), got ${JSON.stringify(body.kind)}`,
		);
	}
	if (body.conversation_id !== null) {
		throw new Error(
			`FAIL: a first send must post conversation_id null, got ${JSON.stringify(body.conversation_id)}`,
		);
	}
	if (body.message !== "hello import") {
		throw new Error(
			`FAIL: the send body must carry the typed message, got ${JSON.stringify(body.message)}`,
		);
	}
	const tools = body.tools;
	if (!Array.isArray(tools)) {
		throw new Error(
			`FAIL: the send body must carry a tools array, got ${JSON.stringify(tools)}`,
		);
	}
	const names = /** @type {Array<string>} */ (tools);
	for (const name of [
		"create_application",
		"query_sql",
		"import_application",
	]) {
		if (!names.includes(name)) {
			throw new Error(
				`FAIL: the send tools must include ${name} (the forced Applications/Onboarding tools plus the user-enabled Insights bag ride along), got ${JSON.stringify(names)}`,
			);
		}
	}
	if (new Set(names).size !== names.length) {
		throw new Error(
			`FAIL: the send tools must be duplicate-free, got ${JSON.stringify(names)}`,
		);
	}
	// The send failed, so the pending kind is still armed (only a successful
	// creation consumes it - conversation.js clears it on adoption).
	if (JD.state.pendingConversationKind !== "import") {
		throw new Error(
			`FAIL: a failed send must leave the pending kind armed for the retry, got ${JSON.stringify(JD.state.pendingConversationKind)}`,
		);
	}
	resetViewport();
});
