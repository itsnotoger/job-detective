/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * Pinned regression: forkConversation adopted the fork response's
 * branch_viewed_child_variant wholesale into the global JD.state.bvcv before
 * navigating to the fork conversation. That response map is keyed by the NEW
 * conversation's clone UUIDs, so the origin's outgoing persist (showConversation
 * fires persistViewNow(origin) while the id input still holds the origin) PUT
 * clone-keyed entries to the origin, which the backend's dense-bvcv validator
 * rejects as unknown node(s): every fork surfaced "Failed to persist branch
 * navigation (HTTP 400)" against the origin conversation. The adoption is
 * redundant: syncConversation(fork) replaces JD.state.bvcv with the fork's own
 * dense map. This test pins that a fork leaves the origin's PUT /view payload
 * dense and error-free while the frontend ends on the fork's map.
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

const ORIGIN_CONV_ID = "conv-origin";
const FORK_CONV_ID = "conv-fork";

/** @typedef {{ id: string, role: string, content: Array<Record<string, unknown>>, parent: string | null, variant: number, run_id: string | null, stop_reason: string | null, revision: number, lastSeen: number, convId: string }} StubRow */

/** @type {StubRow[]} */
const table = [];
let revisionCounter = 0;

/**
 * @param {Omit<StubRow, "revision" | "lastSeen">} row
 */
function insertRow(row) {
	revisionCounter++;
	table.push({ ...row, revision: revisionCounter, lastSeen: 0 });
}

/**
 * @param {StubRow} row
 * @returns {JDWireMessage}
 */
function toWireRow(row) {
	return {
		id: row.id,
		conversation_id: row.convId,
		role: row.role,
		content: /** @type {Array<JDContentBlock>} */ (row.content),
		created_at: "2026-12-12T00:00:00Z",
		parent_message_id: row.parent,
		variant: row.variant,
		branch_viewed_child_variant: 0,
		run_id: row.run_id,
		stop_reason: row.stop_reason,
		provisional: false,
		unseen: false,
	};
}

/**
 * @param {string} convId
 * @returns {StubRow[]}
 */
function rowsOf(convId) {
	return table.filter((r) => r.convId === convId);
}

/**
 * @param {StubRow[]} rows
 * @returns {Map<string, Map<number, StubRow>>} parent id -> variant -> row
 */
function childrenIndex(rows) {
	/** @type {Map<string, Map<number, StubRow>>} */
	const children = new Map();
	for (const r of rows) {
		if (r.parent === null) continue;
		let childMap = children.get(r.parent);
		if (childMap === undefined) {
			childMap = new Map();
			children.set(r.parent, childMap);
		}
		childMap.set(r.variant, r);
	}
	return children;
}

/**
 * Mirror of the backend's is_branching_point (handlers/bvcv.rs): user rows
 * always; synthetic rows only when their run_id names their user parent's run.
 * @param {StubRow} row
 * @param {Map<string, StubRow>} byId
 */
function isBranchingPointRow(row, byId) {
	if (row.role === "user") return true;
	if (row.role !== "synthetic") return false;
	const parent = row.parent !== null ? byId.get(row.parent) : undefined;
	return (
		parent !== undefined &&
		parent.role === "user" &&
		row.run_id === `r_${parent.id}`
	);
}

/**
 * Mirror of the backend's run_group_key (handlers/forking.rs): a row's run
 * group; user rows with a NULL run_id synthesize one from their own id.
 * @param {string | null} runId
 * @param {string} role
 * @param {string} id
 * @returns {string | null}
 */
function runGroupKey(runId, role, id) {
	if (runId !== null) return runId;
	if (role === "user") return `r_${id}`;
	return null;
}

/**
 * Mirror of the backend's dense-bvcv validator (handlers/bvcv.rs): unknown
 * keys, missing entries, extra entries, child-variant existence, in the
 * backend's check order. Returns the first failure message, or null when the
 * payload validates.
 * @param {string} convId
 * @param {Record<string, number>} payload
 * @returns {string | null}
 */
function validateBvcvPayload(convId, payload) {
	const rows = rowsOf(convId);
	const byId = new Map(rows.map((r) => [r.id, r]));
	const children = childrenIndex(rows);
	const nodeIds = new Set(rows.map((r) => r.id));

	const unknown = Object.keys(payload)
		.filter((k) => !nodeIds.has(k))
		.sort();
	if (unknown.length > 0) {
		return `branch_viewed_child_variant references unknown node(s) in conversation ${convId}: ${unknown.join(", ")}`;
	}

	const bpWithChildren = new Set(
		rows
			.filter((r) => children.has(r.id) && isBranchingPointRow(r, byId))
			.map((r) => r.id),
	);
	const missing = [...bpWithChildren]
		.filter((id) => payload[id] === undefined)
		.sort();
	if (missing.length > 0) {
		return `branch_viewed_child_variant is missing entries for branching-point node(s) in conversation ${convId}: ${missing.join(", ")}`;
	}

	const extra = Object.keys(payload)
		.filter((k) => !bpWithChildren.has(k))
		.sort();
	if (extra.length > 0) {
		return `branch_viewed_child_variant has entries for node(s) that are not branching-point nodes with children in conversation ${convId}: ${extra.join(", ")}`;
	}

	for (const key of Object.keys(payload).sort()) {
		const childMap = children.get(key);
		if (childMap === undefined || !childMap.has(payload[key])) {
			return `branch_viewed_child_variant[${key}] = ${payload[key]} but no child with that variant exists in conversation ${convId}`;
		}
	}
	return null;
}

/**
 * Mirror of the backend's PathCheck::SelectedPath walk (handlers/bvcv.rs):
 * from the root, branching points follow the payload map; other nodes follow
 * variant 0, else variant 1. Assumes the payload already validated dense.
 * @param {string} convId
 * @param {Record<string, number>} payload
 * @returns {StubRow[]}
 */
function selectedPathFromRoot(convId, payload) {
	const rows = rowsOf(convId);
	const byId = new Map(rows.map((r) => [r.id, r]));
	const children = childrenIndex(rows);
	/** @type {StubRow[]} */
	const path = [];
	let current = rows.find((r) => r.parent === null);
	while (current !== undefined) {
		path.push(current);
		if (isBranchingPointRow(current, byId)) {
			const v = payload[current.id];
			const childMap = children.get(current.id);
			current = v === undefined ? undefined : childMap?.get(v);
		} else {
			const childMap = children.get(current.id);
			current =
				childMap !== undefined
					? (childMap.get(0) ?? childMap.get(1))
					: undefined;
		}
	}
	return path;
}

/**
 * @param {Record<string, number>} map
 * @returns {string}
 */
function stableStringify(map) {
	return JSON.stringify(
		Object.fromEntries(
			Object.keys(map)
				.sort()
				.map((k) => [k, map[k]]),
		),
	);
}

// Seed the origin conversation: a user root with a single assistant reply. The
// fork point is the assistant run tail (the canonical fork target); forking at
// a user row is always legal per run_group_key, and at an assistant row only at
// its tail - a1 is the tail of run r_a1.
insertRow({
	id: "u1",
	role: "user",
	content: [{ type: "text", text: "q1" }],
	parent: null,
	variant: 0,
	run_id: null,
	stop_reason: null,
	convId: ORIGIN_CONV_ID,
});
insertRow({
	id: "a1",
	role: "assistant",
	content: [{ type: "text", text: "a1" }],
	parent: "u1",
	variant: 1,
	run_id: "r_a1",
	stop_reason: "end_turn",
	convId: ORIGIN_CONV_ID,
});

/** @type {Array<{ convId: string, payload: Record<string, number> }>} */
const viewPutRequests = [];

/** @type {{ id: string, title: string, kind: string }[]} */
const conversationRegistry = [
	{ id: ORIGIN_CONV_ID, title: "Test conversation", kind: "chat" },
];

/**
 * @param {string} message
 * @returns {Response}
 */
function validationResponse(message) {
	return new Response(
		JSON.stringify({
			error: message,
			details: `Validation error: ${message}`,
		}),
		{ status: 400, headers: { "Content-Type": "application/json" } },
	);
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
	const method = init?.method ?? "GET";

	const forkMatch = path.match(/^\/conversations\/([^/]+)\/fork$/);
	if (forkMatch && method === "POST") {
		// Mirrors backend forking.rs: validate the sent dense map, check
		// fork-point legality, clone the selected-path prefix into a fresh
		// conversation with minted ids, return the clone-keyed response map.
		const parentConvId = forkMatch[1];
		/** @type {Record<string, number>} */
		let sentBvcv = {};
		/** @type {string} */
		let forkingPointId = "";
		if (typeof init?.body === "string") {
			try {
				const sent = JSON.parse(init.body);
				forkingPointId = sent.forking_point_id ?? "";
				sentBvcv = sent.branch_viewed_child_variant ?? {};
			} catch {
				sentBvcv = {};
			}
		}
		const failure = validateBvcvPayload(parentConvId, sentBvcv);
		if (failure !== null) {
			return Promise.resolve(validationResponse(failure));
		}

		const fpRow = table.find(
			(r) => r.convId === parentConvId && r.id === forkingPointId,
		);
		if (fpRow === undefined) {
			return Promise.resolve(
				validationResponse(`forking point ${forkingPointId} not found`),
			);
		}

		const selectedPath = selectedPathFromRoot(parentConvId, sentBvcv);
		const fpIdx = selectedPath.findIndex((r) => r.id === forkingPointId);
		if (fpIdx === -1) {
			return Promise.resolve(
				validationResponse(
					`forking point ${forkingPointId} is not on the selected path: branch_viewed_child_variant does not match child's variant`,
				),
			);
		}
		// The provisional-node rejection (forking.rs:51-58) is unexercised:
		// the seed carries no provisional rows.

		if (fpRow.role === "user" && !table.some((r) => r.parent === fpRow.id)) {
			return Promise.resolve(
				validationResponse(
					`forking point ${forkingPointId} is a childless U (the run has not started)`,
				),
			);
		}

		const fpGroup = runGroupKey(fpRow.run_id, fpRow.role, fpRow.id);
		if (fpGroup !== null) {
			const witness = selectedPath
				.slice(fpIdx + 1)
				.find((row) => runGroupKey(row.run_id, row.role, row.id) === fpGroup);
			if (witness !== undefined) {
				return Promise.resolve(
					validationResponse(
						`forking point ${forkingPointId} is not a run tail: its run (${fpGroup}) continues later on the selected path (member ${witness.id})`,
					),
				);
			}
		}

		const clonePath = selectedPath.slice(0, fpIdx + 1);

		// Run-id regrouping (forking.rs:164-195): a cloned row keeps a run_id
		// only when its run's head source is itself on the cloned path.
		/** @type {Map<string, string>} head source id -> cloned head id */
		const headClone = new Map();
		for (const msg of clonePath) {
			if (msg.run_id === null) continue;
			const headSrc = msg.run_id.startsWith("r_") ? msg.run_id.slice(2) : null;
			if (headSrc === null) {
				throw new Error(
					`fork clone: run_id '${msg.run_id}' on message ${msg.id} lacks the 'r_' prefix (data corruption)`,
				);
			}
			const h = clonePath.findIndex((m) => m.id === headSrc);
			if (h !== -1) headClone.set(headSrc, `clone-${clonePath[h].id}`);
		}

		// Clone insertion (forking.rs:196-255): user rows restart the run head
		// (variant 0); the first assistant after a user becomes the head
		// (variant 1), later same-run assistants follow at variant 0. The stub
		// does not track per-row bvcv columns; dense maps derive structurally
		// (the convention of continue_dense_bvcv_test.js).
		let currentRunHead = null;
		for (let i = 0; i < clonePath.length; i++) {
			const msg = clonePath[i];
			const newId = `clone-${msg.id}`;
			const parentRef = i > 0 ? `clone-${clonePath[i - 1].id}` : null;
			/** @type {string | null} */
			let runId = null;
			if (msg.run_id !== null) {
				const headSrc = msg.run_id.slice(2);
				const clonedHead = headClone.get(headSrc);
				runId = clonedHead !== undefined ? `r_${clonedHead}` : null;
			}
			/** @type {number} */
			let variant;
			if (msg.role === "user") {
				currentRunHead = null;
				variant = 0;
			} else if (msg.role === "synthetic") {
				currentRunHead = null;
				const prev = i > 0 ? clonePath[i - 1] : undefined;
				variant =
					prev !== undefined &&
					(prev.role === "user" ||
						(prev.role === "synthetic" &&
							i >= 2 &&
							clonePath[i - 2].role === "user" &&
							prev.run_id === `r_${clonePath[i - 2].id}`))
						? 1
						: 0;
			} else {
				const head = currentRunHead;
				currentRunHead = newId;
				variant = head === null ? 1 : 0;
			}
			insertRow({
				id: newId,
				role: msg.role,
				content: msg.content,
				parent: parentRef,
				variant,
				run_id: runId,
				stop_reason: msg.stop_reason,
				convId: FORK_CONV_ID,
			});
		}

		conversationRegistry.push({
			id: FORK_CONV_ID,
			title: "Test conversation (fork)",
			kind: "chat",
		});

		// Fork response map (forking.rs:261-278): keyed by the CLONE ids, one
		// entry per branching point of the cloned prefix minus the fork point.
		/** @type {Record<string, number>} */
		const responseMap = {};
		const take = Math.max(clonePath.length - 1, 0);
		for (let i = 0; i < take; i++) {
			const message = clonePath[i];
			const prev = i > 0 ? clonePath[i - 1] : undefined;
			const isBranchPoint =
				message.role === "user" ||
				(message.role === "synthetic" &&
					prev !== undefined &&
					prev.role === "user" &&
					message.run_id === `r_${prev.id}`);
			if (!isBranchPoint) continue;
			responseMap[`clone-${message.id}`] = 1;
		}

		return Promise.resolve(
			new Response(
				JSON.stringify({
					id: FORK_CONV_ID,
					selected_path_variants: clonePath.map((r) => [r.id, r.variant]),
					branch_viewed_child_variant: responseMap,
				}),
				{ status: 200, headers: { "Content-Type": "application/json" } },
			),
		);
	}

	const viewMatch = path.match(/^\/conversations\/([^/]+)\/view$/);
	if (viewMatch && method === "PUT") {
		const convId = viewMatch[1];
		/** @type {{ branch_viewed_child_variant?: Record<string, number> }} */
		let sent = {};
		if (typeof init?.body === "string") {
			try {
				sent = JSON.parse(init.body);
			} catch {
				sent = {};
			}
		}
		const payload = sent.branch_viewed_child_variant ?? {};
		viewPutRequests.push({ convId, payload });
		const failure = validateBvcvPayload(convId, payload);
		if (failure !== null) {
			return Promise.resolve(validationResponse(failure));
		}
		return Promise.resolve(
			new Response(
				JSON.stringify({
					status: "ok",
					branch_viewed_child_variant: payload,
					just_seen: [],
					unseen: false,
				}),
				{ status: 200, headers: { "Content-Type": "application/json" } },
			),
		);
	}

	/** @type {unknown} */
	let body;
	const detailMatch = path.match(/^\/conversations\/([^/]+)$/);
	const applicationsMatch = path.match(
		/^\/conversations\/([^/]+)\/applications$/,
	);
	if (detailMatch) {
		const convId = detailMatch[1];
		const convRows = rowsOf(convId);
		body = {
			id: convId,
			model_id: "m1",
			selected_path_variants: convRows.map((r) => [r.id, r.variant]),
			messages: convRows.map(toWireRow),
			branch_viewed_child_variant: structuralBvcv(convId),
			last_seen_revision: 0,
			updated_at: "2026-12-12T00:00:00Z",
			active_generation_seq: null,
			just_seen: [],
		};
	} else if (path === "/") {
		body = { status: "ok", provider: "test" };
	} else if (path === "/models") {
		body = { models: [{ id: "m1", name: "Test Model" }] };
	} else if (path === "/tools") {
		body = { bags: [] };
	} else if (path === "/conversations") {
		body = conversationRegistry.map((c) => ({
			id: c.id,
			title: c.title,
			kind: c.kind,
			model_id: "m1",
			unseen: false,
			revision: 0,
			last_seen_revision: 0,
			updated_at: "2026-12-12T00:00:00Z",
		}));
	} else if (applicationsMatch) {
		body = [];
	} else if (path === "/applications") {
		body = [];
	} else if (path === "/generations") {
		body = { generations: [] };
	} else if (path === "/user-background") {
		body = {};
	} else {
		body = {};
	}
	return Promise.resolve(
		new Response(JSON.stringify(body), {
			status: 200,
			headers: { "Content-Type": "application/json" },
		}),
	);
};

/**
 * The dense map the backend would store for a conversation: an entry per
 * branching-point node with children, valued at the viewed child's variant.
 * The seed keeps it simple: user rows with exactly one child.
 * @param {string} convId
 * @returns {Record<string, number>}
 */
function structuralBvcv(convId) {
	/** @type {Record<string, number>} */
	const map = {};
	for (const row of rowsOf(convId)) {
		if (row.role !== "user") continue;
		const children = table.filter((r) => r.parent === row.id);
		if (children.length === 1) map[row.id] = children[0].variant;
	}
	return map;
}

const indexUrl = new URL("../index.html", import.meta.url);
const localSrcs = [...html.matchAll(/<script\b[^>]*\bsrc="([^"]+)"/gi)]
	.map((m) => m[1])
	.filter((src) => !/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(src));
if (localSrcs.length === 0)
	throw new Error("harness: derived no local <script src> from index.html");
const resolvedSrcs = localSrcs.map((src) => new URL(src, indexUrl));
if (!resolvedSrcs.some((u) => u.pathname.endsWith("/app.js")))
	throw new Error("harness: app.js (the entry point) missing from index.html");
/** @type {string[]} */
const loadedTexts = [];
for (const resolved of resolvedSrcs) {
	loadedTexts.push(await Deno.readTextFile(resolved));
}
// biome-ignore lint/security/noGlobalEval: deliberate - classic-script fidelity
globalThis.eval(loadedTexts.join(";\n"));

// No-op the generations poll (2s setInterval) - a recurring timer keeps the Deno runner alive.
window.discoverActiveGenerations = async () => {};

await new Promise((r) => setTimeout(r, 10));

Deno.test("fork: the origin's outgoing PUT /view carries the origin's own dense map, never the clone-keyed response map", async () => {
	for (const k of Object.keys(JD.state.conversationErrors)) {
		delete JD.state.conversationErrors[k];
	}

	/** @type {HTMLInputElement} */ (
		document.getElementById("current-conversation-id")
	).value = ORIGIN_CONV_ID;
	const opened = await window.syncConversation(ORIGIN_CONV_ID);
	if (opened === false)
		throw new Error("opening the seeded conversation failed");
	if (stableStringify(JD.state.bvcv) !== stableStringify({ u1: 1 })) {
		throw new Error(
			`the pre-fork map should be the origin's dense map, got ${stableStringify(JD.state.bvcv)}`,
		);
	}

	await window.forkConversation("a1");

	if (!conversationRegistry.some((c) => c.id === FORK_CONV_ID)) {
		throw new Error("the fork did not register the clone conversation");
	}
	if (!table.some((r) => r.convId === FORK_CONV_ID && r.id === "clone-u1")) {
		throw new Error("the fork did not clone the selected path");
	}

	const rec = JD.state.conversationErrors[ORIGIN_CONV_ID];
	if (rec !== undefined) {
		throw new Error(
			`an error record surfaced against the origin: ${JSON.stringify(rec)}`,
		);
	}

	const putsToOrigin = viewPutRequests.filter(
		(p) => p.convId === ORIGIN_CONV_ID,
	);
	if (putsToOrigin.length !== 1) {
		throw new Error(
			`expected exactly one PUT /view to the origin, got ${putsToOrigin.length}`,
		);
	}
	if (stableStringify(putsToOrigin[0].payload) !== stableStringify({ u1: 1 })) {
		throw new Error(
			`the origin PUT /view payload expected ${stableStringify({ u1: 1 })}, got ${stableStringify(putsToOrigin[0].payload)}`,
		);
	}

	if (stableStringify(JD.state.bvcv) !== stableStringify({ "clone-u1": 1 })) {
		throw new Error(
			`the frontend should end on the fork's dense map, got ${stableStringify(JD.state.bvcv)}`,
		);
	}
});
