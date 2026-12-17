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

Deno.test("resolveRunTarget: a user target remaps to its viewed child only when that child is a member of the U run (carries run_id r_{U.id}), selected via the bvcv", () => {
	const u1 = msg("u1", "user", 0, null);
	const n0 = msg("n0", "synthetic", 0, "u1");
	const n1 = msg("n1", "synthetic", 1, "u1");
	const n2 = msg("n2", "synthetic", 2, "u1");
	n0.run_id = "r_u1";
	n1.run_id = "r_u1";
	n2.run_id = "r_u1";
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

Deno.test("resolveRunTarget: a U whose viewed child is an assistant passes through - the fork point is the U itself", () => {
	const u1 = msg("u1", "user", 0, null);
	const a1 = msg("a1", "assistant", 0, "u1");
	seed({ u1, a1 });
	JD.state.bvcv = { u1: 0 };
	if (resolveRunTarget("u1") !== "u1") {
		throw new Error(
			"a U whose viewed child is an assistant must pass through unchanged - the assistant is not a member of the U run, so fork must target the U itself",
		);
	}
});

Deno.test("resolveRunTarget: a U whose viewed synthetic child belongs to the next A run (run_id r_{A.id}) passes through - the notice role alone does not make it a U-run member", () => {
	const u1 = msg("u1", "user", 0, null);
	const staleness = msg("n1", "synthetic", 0, "u1");
	staleness.run_id = "r_a1";
	const a1 = msg("a1", "assistant", 0, "n1");
	a1.run_id = "r_a1";
	seed({ u1, staleness, a1 });
	JD.state.bvcv = { u1: 0 };
	if (resolveRunTarget("u1") !== "u1") {
		throw new Error(
			"a synthetic child parented on a U can belong to the next A run (staleness notice); only the shared run id r_{U.id} marks U-run membership, so fork must target the U itself",
		);
	}
});

Deno.test("resolveRunTarget: a U whose viewed synthetic child carries no run_id (legacy, never migrated) passes through", () => {
	const u1 = msg("u1", "user", 0, null);
	const n0 = msg("n0", "synthetic", 0, "u1");
	seed({ u1, n0 });
	JD.state.bvcv = { u1: 0 };
	if (resolveRunTarget("u1") !== "u1") {
		throw new Error(
			"legacy rows never received the U-run id; mixed state is tolerated and only the invariant remaps",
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

Deno.test("resolveRunTarget: a U-run whose viewed chain nests deeper (U -> N1 -> N2, all carrying r_{U.id}) resolves to the last run member", () => {
	const u1 = msg("u1", "user", 0, null);
	const n1 = msg("n1", "synthetic", 0, "u1");
	n1.run_id = "r_u1";
	const n2 = msg("n2", "synthetic", 0, "n1");
	n2.run_id = "r_u1";
	seed({ u1, n1, n2 });
	JD.state.bvcv = { u1: 0, n1: 0 };
	if (resolveRunTarget("u1") !== "n2") {
		throw new Error(
			"the walk must descend the viewed chain to the last U-run member, not stop at the first",
		);
	}
});

Deno.test("resolveRunTarget: the walk stops at the first non-member - a U-run notice whose viewed child belongs to the next A run ends the run at the notice", () => {
	const u1 = msg("u1", "user", 0, null);
	const n1 = msg("n1", "synthetic", 0, "u1");
	n1.run_id = "r_u1";
	const a1 = msg("a1", "assistant", 0, "n1");
	a1.run_id = "r_a1";
	seed({ u1, n1, a1 });
	JD.state.bvcv = { u1: 0, n1: 0 };
	if (resolveRunTarget("u1") !== "n1") {
		throw new Error(
			"the walk must stop at the last U-run member; a1 carries the next A run's id, so the run ends at n1",
		);
	}
});

Deno.test("resolveRunTarget: a parent_id cycle (corruption) throws a corruption error instead of looping forever", () => {
	const u1 = msg("u1", "user", 0, null);
	u1.parent_id = "n1";
	u1.run_id = "r_u1";
	const n1 = msg("n1", "synthetic", 0, "u1");
	n1.run_id = "r_u1";
	seed({ u1, n1 });
	JD.state.bvcv = { u1: 0, n1: 0 };
	// Bound the synchronous walk from the test side - a hung test is not a
	// failing one, so a missing guard must surface as an assertion, not a timeout.
	const map = JD.state.childrenByParent;
	const realGet = map.get.bind(map);
	let calls = 0;
	map.get = (key) => {
		if (++calls > 100) {
			throw new Error("walk did not terminate - no cycle guard");
		}
		return realGet(key);
	};
	/** @type {Error | null} */
	let threw = null;
	try {
		resolveRunTarget("u1");
	} catch (e) {
		threw = e instanceof Error ? e : new Error(String(e));
	} finally {
		map.get = realGet;
	}
	if (
		!(threw instanceof Error) ||
		!threw.message.includes("not a tree (corruption)")
	) {
		throw new Error(
			`expected a corruption error naming the cycle, got: ${threw instanceof Error ? threw.message : String(threw)}`,
		);
	}
});
