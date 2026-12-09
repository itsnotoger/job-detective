/// <reference lib="deno.ns" />
/// <reference path="../global.d.ts" />
import { Window as HappyDomWindow } from "happy-dom";

/**
 * CSS-spec mechanism: a non-`visible` overflow on one axis makes the other compute to `auto`, so `#apps-list-pane` (`overflow-x: auto`)
 * is a scroll-container flex item whose automatic minimum size is 0 — the only shrinkable flex child of `#applications-view`; hence `flex-shrink: 0` on the pane.
 * happy-dom has no layout engine, so this test asserts the computed style of the real `page-applications.css` declaration — it guards the declaration, not layout behavior.
 */

const win = new HappyDomWindow();
const html = await Deno.readTextFile(new URL("../index.html", import.meta.url));
const bodyMatch = html.match(/<body[^>]*>([\s\S]*)<\/body>/i);
if (!bodyMatch)
	throw new Error("harness: could not extract <body> from index.html");
win.document.body.innerHTML = bodyMatch[1];

const pane = win.document.getElementById("apps-list-pane");
if (!pane) throw new Error("harness: #apps-list-pane missing from index.html");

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
