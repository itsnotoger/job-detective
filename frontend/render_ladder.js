/// <reference path="./global.d.ts" />

/**
 * Module role and typing live in types/render_ladder.d.ts.
 */

/**
 * @param {Array<Message>} run — the region's nodes in path order.
 * @returns {{ proper: Array<Message>, trailing: Array<Message> } | null}
 */
function splitTrailingSynthetics(run) {
	let k = run.length - 1;
	while (k >= 0 && run[k].role === "synthetic") k--;
	if (k === run.length - 1) return null;
	if (k < 0) return null;
	const proper = run.slice(0, k + 1);
	if (proper.length < 2) return null;
	if (proper[0].role !== "user") return null;
	if (proper[proper.length - 1].role !== "assistant") return null;
	return { proper, trailing: run.slice(k + 1) };
}

/**
 * The icon is a child of the message card, not a top-level child of #messages
 * — the flat data-msg-id model (clearMessagesExcept, render_core.js) must stay
 * intact.
 * @param {number} startCount — child count before the fallback tier rendered.
 * @param {unknown} err — the thrown value, shown verbatim in each icon's title.
 */
function markFallbackMessages(startCount, err) {
	if (!JD.state.developerMode) return;
	const errorText = `rendered via fallback: ${
		err instanceof Error ? err.message : String(err)
	}`;
	const children = messagesDiv.children;
	for (let i = startCount; i < children.length; i++) {
		const el = children[i];
		if (!el.classList.contains("message")) continue;
		const icon = document.createElement("span");
		icon.className = "render-fallback-icon";
		icon.title = errorText;
		el.appendChild(icon);
	}
}

/**
 * The run_id model (user-run recognition, chat-flow vs. branch-flow notices)
 * lives in types/tree.d.ts and types/conversation_continue.d.ts.
 * @param {Array<Message>} run — the region's nodes in path order.
 * @param {boolean} onPath — whether this run is on the active path.
 */
function appendTurnRobust(run, onPath) {
	if (
		run.length === 2 &&
		run[0].role === "user" &&
		run[1].role === "synthetic" &&
		(run[1].run_id === null || run[1].run_id === `r_${run[0].id}`)
	) {
		appendUserRun(run[0], run[1], onPath);
		return;
	}
	try {
		appendTurn(run, onPath);
		return;
	} catch (err) {
		const split = splitTrailingSynthetics(run);
		if (split) {
			const startCount = messagesDiv.children.length;
			try {
				appendTurn(split.proper, onPath);
				for (const s of split.trailing) appendNotice(s);
				markFallbackMessages(startCount, err);
				return;
			} catch (_err2) {}
		}
		// Re-capture right before rendering: if the split's appendTurn
		// threw after appending its user card, that orphan is already in
		// the DOM — the icons go on the cards rendered below, not the
		// orphan.
		const startCount = messagesDiv.children.length;
		if (run[0].role === "user") {
			const notice =
				run.length >= 3 && run[1].role === "synthetic" ? run[1] : null;
			const isUserRunNotice =
				notice !== null && notice.run_id === `r_${run[0].id}`;
			const isBranchNotice =
				notice !== null && notice.run_id !== null && !isUserRunNotice;
			let cardMembers;
			if (isUserRunNotice) {
				appendUserRun(run[0], notice, onPath);
				cardMembers = run.slice(2);
			} else {
				appendMessage(
					"user",
					run[0].content_type,
					run[0].content,
					run[0].id,
					onPath,
				);
				if (notice && !isBranchNotice) {
					appendNotice(notice);
					cardMembers = run.slice(2);
				} else {
					cardMembers = run.slice(1);
				}
			}
			if (cardMembers.length > 0) {
				appendRunCard(cardMembers, onPath);
			}
		} else {
			for (const node of run) {
				if (node.role === "user") {
					appendMessage(
						"user",
						node.content_type,
						node.content,
						node.id,
						onPath,
					);
				} else if (node.role === "synthetic") {
					appendNotice(node);
				} else {
					appendNeutralBox(node, onPath);
				}
			}
		}
		markFallbackMessages(startCount, err);
	}
}

window.splitTrailingSynthetics = splitTrailingSynthetics;
window.markFallbackMessages = markFallbackMessages;
window.appendTurnRobust = appendTurnRobust;
