/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import {
	HTMLButtonElement as HappyDomHTMLButtonElement,
	HTMLInputElement as HappyDomHTMLInputElement,
	HTMLSelectElement as HappyDomHTMLSelectElement,
	HTMLTextAreaElement as HappyDomHTMLTextAreaElement,
	Window as HappyDomWindow,
} from "happy-dom";

// The backend endpoint is deliberately NOT integration-tested: DELETE /applications
// wipes the production database's real applications.
const win = new HappyDomWindow();
globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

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

globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };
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

/** @type {Array<{ method: string, path: string, body: unknown }>} */
const sentRequests = [];
/** @type {Array<string>} */
const confirmMessages = [];

let confirmAnswer = false;
let deleteAllStatus = 200;
/** @type {unknown} */
let deleteAllBody = {
	status: "deleted",
	applications_deleted: 0,
	links_removed: 0,
	held_rows_deleted: 0,
};
let heldRowsCount = 0;

globalThis.confirm = (/** @type {string | undefined} */ message) => {
	confirmMessages.push(String(message));
	return confirmAnswer;
};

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
	} else if (path === "/applications" && method === "DELETE") {
		status = deleteAllStatus;
		body = deleteAllBody;
	} else if (path === "/query" && method === "POST") {
		body = { data: [{ held_rows: heldRowsCount }], truncated: false };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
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

window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 25));

/** @returns {HTMLButtonElement} */
function deleteAllButton() {
	const btn = doc.getElementById("apps-delete-all-btn");
	if (!btn)
		throw new Error(
			"FAIL: #apps-delete-all-btn is missing from index.html (the delete-all control)",
		);
	return /** @type {HTMLButtonElement} */ (btn);
}

/**
 * Seeds the list slot the way a successful GET /applications would.
 * @param {number} count
 */
function seedList(count) {
	// happy-dom throws assigning undefined/null to innerText where browsers coerce,
	// so every field the row renderer reads raw must be seeded concrete.
	JD.state.applications.items = /** @type {Array<ApplicationListItem>} */ (
		Array.from({ length: count }, (_, i) => ({
			id: `app-${i}`,
			company_name: `Co-${i}`,
			job_title: `Title-${i}`,
			action_state: "active",
			outcome: null,
			verdict_score: null,
			created_at: "2026-01-01 12:00:00",
		}))
	);
	JD.state.applications.listStatus = "done";
	JD.state.applications.listError = "";
	JD.state.applications.notice = "";
	window.renderApplicationsView();
}

Deno.test("delete-all button: disabled while the list is empty; click issues no request", () => {
	seedList(0);
	const btn = deleteAllButton();
	if (!btn.disabled) {
		throw new Error(
			`FAIL: the delete-all button must be disabled with an empty list, got disabled=${String(btn.disabled)}`,
		);
	}
	const before = sentRequests.length;
	btn.click();
	const after = sentRequests.length;
	if (after !== before) {
		throw new Error(
			`FAIL: clicking a disabled delete-all button must issue no request, sentRequests grew ${before} -> ${after}`,
		);
	}
	if (confirmMessages.length !== 0) {
		throw new Error(
			`FAIL: an empty-list delete-all must not even prompt, confirm calls: ${confirmMessages.length}`,
		);
	}
});

Deno.test("delete-all button: cancel on confirm issues zero delete requests", async () => {
	confirmAnswer = false;
	heldRowsCount = 7;
	seedList(3);
	JD.state.currentConversationApplicationIds = ["app-0"];
	const btn = deleteAllButton();
	if (btn.disabled) {
		throw new Error(
			`FAIL: the delete-all button must be enabled with a non-empty list, got disabled=${String(btn.disabled)}`,
		);
	}
	const before = sentRequests.length;
	btn.click();
	await new Promise((r) => setTimeout(r, 25));
	if (sentRequests.filter((r) => r.method === "DELETE").length !== 0) {
		throw new Error(
			`FAIL: cancelling the confirm must issue zero DELETE requests, sentRequests grew ${before} -> ${sentRequests.length}`,
		);
	}
	if (confirmMessages.length !== 1) {
		throw new Error(
			`FAIL: the cancel path must prompt exactly once, got ${confirmMessages.length} confirm call(s)`,
		);
	}
	if (!confirmMessages[0].includes("3 application(s)")) {
		throw new Error(
			`FAIL: the confirm text must state the count, got ${JSON.stringify(confirmMessages[0])}`,
		);
	}
	if (!confirmMessages[0].includes("7 held import row(s)")) {
		throw new Error(
			`FAIL: the confirm text must state the held-row count, got ${JSON.stringify(confirmMessages[0])}`,
		);
	}
	if (JD.state.currentConversationApplicationIds.length !== 1) {
		throw new Error(
			"FAIL: cancelling must not clear currentConversationApplicationIds",
		);
	}
});

Deno.test("delete-all button: confirm issues one DELETE, clears linkage, refetches", async () => {
	confirmAnswer = true;
	deleteAllStatus = 200;
	deleteAllBody = {
		status: "deleted",
		applications_deleted: 2,
		links_removed: 5,
		held_rows_deleted: 7,
	};
	heldRowsCount = 7;
	seedList(2);
	JD.state.currentConversationApplicationIds = ["app-0", "app-1"];
	const before = sentRequests.length;
	deleteAllButton().click();
	await new Promise((r) => setTimeout(r, 25));

	const deletes = sentRequests
		.slice(before)
		.filter((r) => r.method === "DELETE" && r.path === "/applications");
	if (deletes.length !== 1) {
		throw new Error(
			`FAIL: the confirm path must issue exactly one DELETE /applications, got ${deletes.length}`,
		);
	}
	if (JD.state.currentConversationApplicationIds.length !== 0) {
		throw new Error(
			`FAIL: delete-all must clear currentConversationApplicationIds, got ${JSON.stringify(JD.state.currentConversationApplicationIds)}`,
		);
	}
	const notice = JD.state.applications.notice;
	if (
		!notice.includes("Deleted 2 application(s)") ||
		!notice.includes("5 link(s)") ||
		!notice.includes("7 held import row(s)")
	) {
		throw new Error(
			`FAIL: the success notice must echo the backend counts, got ${JSON.stringify(notice)}`,
		);
	}
	const refetches = sentRequests.slice(before);
	const appGets = refetches.filter(
		(r) => r.method === "GET" && r.path === "/applications",
	);
	const convGets = refetches.filter(
		(r) => r.method === "GET" && r.path === "/conversations",
	);
	if (appGets.length !== 1) {
		throw new Error(
			`FAIL: delete-all must refetch GET /applications once, got ${appGets.length}`,
		);
	}
	if (convGets.length !== 1) {
		throw new Error(
			`FAIL: delete-all must refetch GET /conversations once, got ${convGets.length}`,
		);
	}
});

Deno.test("delete-all button: a failed DELETE surfaces the raw error and does not refetch", async () => {
	confirmAnswer = true;
	deleteAllStatus = 500;
	deleteAllBody = { error: "raw backend detail: db is on fire" };
	heldRowsCount = 0;
	seedList(1);
	const before = sentRequests.length;
	const confirmsBefore = confirmMessages.length;
	deleteAllButton().click();
	await new Promise((r) => setTimeout(r, 25));

	// Zero must not hide the bullet: the confirm always discloses that import_deferred_rows is wiped whole.
	if (!confirmMessages[confirmsBefore].includes("0 held import row(s)")) {
		throw new Error(
			`FAIL: the confirm must state the 0-held case too, got ${JSON.stringify(confirmMessages[confirmsBefore])}`,
		);
	}

	const attemptedDeletes = sentRequests
		.slice(before)
		.filter((r) => r.method === "DELETE" && r.path === "/applications");
	if (attemptedDeletes.length !== 1) {
		throw new Error(
			`FAIL: the failure path must have attempted exactly one DELETE, got ${attemptedDeletes.length}`,
		);
	}
	if (JD.state.applications.listStatus !== "error") {
		throw new Error(
			`FAIL: a failed delete-all must set listStatus "error", got ${JSON.stringify(JD.state.applications.listStatus)}`,
		);
	}
	if (!JD.state.applications.listError.includes("raw backend detail")) {
		throw new Error(
			`FAIL: the failure must carry the raw backend detail, got ${JSON.stringify(JD.state.applications.listError)}`,
		);
	}
	const refetchGets = sentRequests
		.slice(before)
		.filter((r) => r.method === "GET" && r.path === "/applications");
	if (refetchGets.length !== 0) {
		throw new Error(
			`FAIL: a failed delete-all must not refetch the list, got ${refetchGets.length} GET /applications`,
		);
	}
	deleteAllStatus = 200;
	deleteAllBody = {
		status: "deleted",
		applications_deleted: 0,
		links_removed: 0,
		held_rows_deleted: 0,
	};
	heldRowsCount = 0;
	seedList(0);
});
