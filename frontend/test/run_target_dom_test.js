/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

const win = new HappyDomWindow();

globalThis.window = /** @type {Window & typeof globalThis} */ (globalThis);
globalThis.document = /** @type {Document} */ (
	/** @type {unknown} */ (win.document)
);

if (!document.body)
	throw new Error("harness: happy-dom's document has no body");
document.body.innerHTML = `<div id="messages"></div><input id="current-conversation-id" />`;

// config.js reads window.__JD_CONFIG__ at load (index.html loads a
// provisioner-generated .jd-config.js first); synthesize the same shape.
globalThis.__JD_CONFIG__ = { port: 3004, requestTimeout: 600 };

/** @type {string[]} */
const loadedTexts = [];
for (const file of [
	"config.js",
	"state.js",
	"utils.js",
	"tree.js",
	"render_core.js",
	"conversation_continue.js",
	"render_notices.js",
	"render_cards.js",
	"branching.js",
]) {
	loadedTexts.push(
		await Deno.readTextFile(new URL(`../${file}`, import.meta.url)),
	);
}
// biome-ignore lint/security/noGlobalEval: classic-script harness
globalThis.eval(loadedTexts.join(";\n"));

/**
 * @param {string} id
 * @param {Message["role"]} role
 * @param {number} variant
 * @param {string | null} parentId
 * @returns {Message}
 */
function msg(id, role, variant, parentId) {
	return {
		id,
		role,
		content: [{ type: "text", text: "x" }],
		run_id: null,
		stop_reason: null,
		variant,
		parent_id: parentId,
		provisional: false,
		unseen: false,
	};
}

/**
 * Reset the tree state for one scenario.
 * @param {Record<string, Message>} byId
 */
function seed(byId) {
	JD.state.messageById = byId;
	JD.state.bvcv = {};
	buildTree();
}

Deno.test("resolveRunTarget: identity for non-user targets (assistant chrome keys on A, the run's end)", () => {
	const a1 = msg("a1", "assistant", 0, null);
	const n1 = msg("n1", "synthetic", 0, "a1");
	seed({ a1, n1 });
	if (resolveRunTarget("a1") !== "a1") {
		throw new Error("an assistant target must map to itself");
	}
	if (resolveRunTarget("n1") !== "n1") {
		throw new Error("a synthetic target must map to itself");
	}
});

Deno.test("resolveRunTarget: a childless U passes through unchanged (backend rejection is the error surface)", () => {
	const u1 = msg("u1", "user", 0, null);
	seed({ u1 });
	if (resolveRunTarget("u1") !== "u1") {
		throw new Error("a childless U target must pass through unchanged");
	}
});

Deno.test("resolveRunTarget: an unknown id passes through unchanged", () => {
	seed({});
	if (resolveRunTarget("missing") !== "missing") {
		throw new Error("an unknown target must pass through unchanged");
	}
});

Deno.test("resolveRunTarget: a user target resolves to the viewed notice child via the bvcv", () => {
	const u1 = msg("u1", "user", 0, null);
	const n0 = msg("n0", "synthetic", 0, "u1");
	const n1 = msg("n1", "synthetic", 1, "u1");
	const n2 = msg("n2", "synthetic", 2, "u1");
	seed({ u1, n0, n1, n2 });
	JD.state.bvcv = { u1: 1 };
	if (resolveRunTarget("u1") !== "n1") {
		throw new Error(
			"the bvcv entry must select the child carrying that variant",
		);
	}
	JD.state.bvcv = { u1: 2 };
	if (resolveRunTarget("u1") !== "n2") {
		throw new Error(
			"the bvcv entry must select the child carrying that variant",
		);
	}
});

Deno.test("resolveRunTarget: a missing bvcv entry is a contract violation (throws, no fallback)", () => {
	const u1 = msg("u1", "user", 0, null);
	const n0 = msg("n0", "synthetic", 0, "u1");
	seed({ u1, n0 });
	let threw = false;
	try {
		resolveRunTarget("u1");
	} catch {
		threw = true;
	}
	if (!threw) {
		throw new Error("a U with children and no bvcv entry must throw");
	}
});

Deno.test("resolveRunTarget: a no-match bvcv variant is stale navigation (throws, no fallback)", () => {
	const u1 = msg("u1", "user", 0, null);
	const n0 = msg("n0", "synthetic", 0, "u1");
	seed({ u1, n0 });
	JD.state.bvcv = { u1: 7 };
	let threw = false;
	try {
		resolveRunTarget("u1");
	} catch {
		threw = true;
	}
	if (!threw) {
		throw new Error("a bvcv entry matching no child must throw");
	}
});
