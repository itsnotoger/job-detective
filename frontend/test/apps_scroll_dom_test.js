/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * apps_scroll_dom_test.js — the applications list pane must not absorb the
 * flex shrink: `#apps-list-pane` declares `flex-shrink: 0`, so
 * `#applications-view` (the view's `overflow-y: auto` column flex) is the
 * page's vertical scroll container and the `.view-header` scrolls out of
 * view — matching the questions page.
 *
 * The defect: `#apps-list-pane` carries `overflow-x: auto` (the wide table's
 * horizontal scroll). Per the CSS spec, a non-`visible` overflow on one axis
 * makes the other axis compute from `visible` to `auto`, so the pane is a
 * two-axis scroll container. As a scroll-container flex item its automatic
 * minimum size is 0 — the only shrinkable flex child of
 * `#applications-view` (the `.view-header`/`.view-actions` above it are not
 * scroll containers and keep their content height). When the table is taller
 * than the remaining viewport, flex shrinks the pane to
 * `viewport − header − actions` and the table scrolls in its own inner
 * scrollbar, the header sitting pinned above it.
 *
 * The fix: `flex-shrink: 0` on `#apps-list-pane` (page-applications.css).
 * `overflow-x: auto` stays on the pane — moving it to `#applications-view`
 * would drag the `.view-header` into horizontal scroll.
 *
 * Why a computed-style assertion: happy-dom has no layout engine, so the flex
 * shrink / scroll clamp itself cannot be expressed behaviorally. But the fix
 * is a declaration in the app's real CSS, and happy-dom DOES cascade
 * `<style>` content into `getComputedStyle` (verified empirically: with only
 * `overflow-x: auto` the pane's computed `flex-shrink` is empty; with
 * `flex-shrink: 0` added it computes `"0"`). This test loads the real
 * `index.html` body and the real `page-applications.css` and asserts the
 * computed style of the real `#apps-list-pane` node — it fails before the
 * fix (empty `flex-shrink`) and passes after. It cannot catch a layout
 * regression elsewhere in the cascade; the plan's manual review covers the
 * actual scroll behavior.
 *
 * Run: `deno task --cwd frontend test-one test/apps_scroll_dom_test.js`;
 * also part of `deno task --cwd frontend validate`.
 */

const win = new HappyDomWindow();
const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
win.document.body.innerHTML = bodyMatch[1];

// `win.document` (happy-dom) throughout — no cross-library DOM-lib typing,
// so `getComputedStyle` below type-checks against happy-dom's own types.
const pane = win.document.getElementById("apps-list-pane");
if (!pane) throw new Error("harness: #apps-list-pane missing from index.html");

// The real stylesheet — the fix lives here. Loaded as a cascade source on
// the document (not copied into this file): the test reads what the app
// actually ships, so removing the declaration fails the test.
const css = await Deno.readTextFile(
	new URL("../page-applications.css", import.meta.url),
);
win.document.head.innerHTML = `<style>${css}</style>`;

Deno.test("apps list pane: computed flex-shrink is 0 (page-level scroll) and overflow-x stays auto (horizontal table scroll)", () => {
	const cs = win.getComputedStyle(pane);
	if (cs.flexShrink !== "0")
		throw new Error(
			`page-applications.css: #apps-list-pane must declare flex-shrink: 0 — the pane must not absorb the flex shrink, so #applications-view (overflow-y: auto) is the page's vertical scroll container and the .view-header scrolls out of view (computed flex-shrink: ${JSON.stringify(cs.flexShrink)})`,
		);
	if (cs.overflowX !== "auto")
		throw new Error(
			`page-applications.css: #apps-list-pane must keep overflow-x: auto — horizontal table scroll stays scoped to the pane; moving it to #applications-view would drag the .view-header into horizontal scroll (computed overflow-x: ${JSON.stringify(cs.overflowX)})`,
		);
});
