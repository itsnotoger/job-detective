/// <reference path="./global.d.ts" />

/**
 * DOM rendering (cards): the neutral full-content fallback box
 * (appendNeutralBox), the ask_calibration answer form's DOM (
 * buildAskCalibrationFormDom, private — the multi input bar's panels reuse
 * it, plan 0115), the run-aware assistant card (appendRunCard — its C/R
 * terminal branch signals the multi input bar via window.showMultiInputBar /
 * window.hideMultiInputBar), and the `[U, N]` user run (appendUserRun, called
 * from appendTurn — render_turn.js — at runtime). Loaded after render_core.js
 * (uses its messagesDiv, plainTextBlocks, buildReasoningEntry,
 * buildActivityEntry, attachMessageChrome); render_ladder.js and
 * render_notices.js load after this file.
 */

/**
 * Render ONE node as a NEUTRAL FULL-CONTENT box — the ladder's ultimate
 * fallback (plan 0082 Stage 1b, tier 3) for a node the normal card/notice
 * paths don't know how to place (an assistant head/final-A whose run chain
 * is broken, a tool node, any unknown shape). The box shows the node's FULL
 * content — the UI always shows what's there, nothing is hidden: `text`
 * blocks as paragraphs, `reasoning` blocks via `buildReasoningEntry`,
 * `tool_use`/`tool_result` blocks via `buildActivityEntry` (reusing the
 * turn-activity entry styling), and ANY other block type as pretty-printed
 * JSON (so a new block type can never be swallowed).
 *
 * The chrome (variant badge + switch-sibling affordance + Edit/Branch/
 * Continue/Fork) is attempted INSIDE a `try/catch`: when the node resolves a
 * full run chain the badge + switch surface — the guarantee that BRANCHING
 * POINTS ARE NEVER LOST; when it doesn't (a broken run chain throws), the box
 * still renders, just without the badge. The chrome error is NOT swallowed
 * silently — it is `console.warn`'d (the box + the `markFallbackMessages`
 * corner icon are the signals; this is the diagnostic detail).
 *
 * The DELETE is DECOUPLED from that attempt (plan 0099 inc 7, point 3): a
 * neutral box ALWAYS renders a working delete button, even when the rest of
 * the chrome fails to attach. The delete is a NODE-DELETE by the box's node id
 * (DELETE /conversations/:id/messages/:id — role-AGNOSTIC at the backend), so
 * it works for ANY node the fallback tier surfaced (including a C/R member that
 * deleteMessage would otherwise reject).
 * @param {Message} node — the node to render (its full content).
 * @param {boolean} onPath — whether the node is on the active path.
 */
function appendNeutralBox(node, onPath) {
	const el = document.createElement("div");
	el.className = "message render-fallback assistant";
	el.setAttribute("data-msg-id", node.id);
	if (onPath) {
		el.style.borderLeft = "3px solid var(--jd-blue)";
	}

	// Small muted header: which node this is (role / content_type / id).
	const header = document.createElement("div");
	header.className = "render-fallback-header";
	header.innerText = `fallback render: ${node.role} (${node.content_type}) id=${node.id}`;
	el.appendChild(header);

	// The FULL content — walk the node's content blocks, per type.
	for (const block of node.content) {
		if (block.type === "text") {
			if (!block.text) continue; // an empty text block carries nothing
			const text = document.createElement("div");
			text.className = "render-fallback-text";
			text.innerText = block.text;
			el.appendChild(text);
		} else if (block.type === "reasoning") {
			el.appendChild(buildReasoningEntry(block));
		} else if (block.type === "tool_use" || block.type === "tool_result") {
			// Neutral fallback box: the owning node isn't a resolved run, so no
			// tool name is resolvable — tool results render as raw text (never
			// a table).
			el.appendChild(buildActivityEntry(block, node.id, undefined));
		} else {
			// Unknown block type — pretty-printed JSON, so nothing is ever
			// hidden (the box is the "ultimate fallback").
			const pre = document.createElement("pre");
			pre.className = "render-fallback-raw";
			pre.innerText = JSON.stringify(block, null, 2);
			el.appendChild(pre);
		}
	}

	// Chrome, attempted (see the JSDoc): the badge + switch-sibling affordance
	// + Edit/Branch/Continue/Fork surface when the node resolves a full run
	// chain. The DELETE is DECOUPLED (Fix 3): it is suppressed here (hideDelete)
	// and rendered unconditionally BELOW, so a neutral box ALWAYS carries a
	// working delete even when the rest of the chrome fails to attach.
	let actions = null;
	try {
		attachMessageChrome(el, "assistant", node.id, { hideDelete: true });
		actions = el.querySelector(".msg-actions");
	} catch (err) {
		console.warn(
			"[appendNeutralBox] chrome not attached for node",
			node.id,
			"— the node does not resolve a full run chain; the box renders without the badge:",
			err instanceof Error ? err.message : String(err),
		);
	}

	// ALWAYS render a working delete (Fix 3): node-delete by the box's node id.
	// The node-delete endpoint (DELETE /conversations/:id/messages/:id) is
	// role-AGNOSTIC at the backend, so it works for ANY node the fallback tier
	// surfaced — including a C/R member that deleteMessage would otherwise
	// reject. It is placed in the chrome's action bar when that attached, else
	// a fresh action bar is created — so the button is present either way.
	const deleteBtn = document.createElement("button");
	deleteBtn.className = "msg-action-btn delete-action";
	deleteBtn.innerText = "Delete";
	deleteBtn.title = "Delete this message";
	deleteBtn.onclick = () => deleteNode(node.id);
	if (!actions) {
		actions = document.createElement("div");
		actions.className = "msg-actions";
		el.appendChild(actions);
	}
	actions.appendChild(deleteBtn);

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
}

/**
 * Build the ask_calibration answer form's DOM (plan 0115 Inc 2 — factored
 * out of the old inline `buildAskCalibrationForm`, which is gone: the form's
 * home is the multi input bar in the `#composer` slot, NOT the run card).
 * THREE input surfaces per pending call:
 *   (a) the model-composed CHOICES as buttons (one per entry in `choices`);
 *   (b) a free-form text input;
 *   (c) a Skip option (the literal `[skipped]` answer, wired by the bar).
 * FORM DOM ONLY — no submit wiring: the bar (multi_input_bar.js) owns the
 * local per-tab answer capture (choice → highlight + free-form muted;
 * free-form focus/input → selected + choices deselect) and the ONE global
 * (batched) submit through `#send-btn` → `continueRun(terminalId, answers)`.
 * The free-form answer-input surface (a stacked `.calibration-field` label +
 * textarea) reuses the SAME structure + classes as the questions subpage's
 * manual-add answer (index.html `#questions-add-form`), so it inherits the
 * identical chrome from shared.css (D7 stacked label, D22 input chrome, D1
 * focus ring) and page-calibration.css (padding/resize). The `.ask-calibration-*`
 * classes are the bar's shared chrome (messages.css + chat.css).
 * @param {{id: string, question: string, choices: string[], preamble: string, tab_name: string}} info — the pending
 *   ask_calibration block (id + model-composed question + choices + optional
 *   preamble lead-in + optional tab_name label).
 * @returns {HTMLElement} the form element (no submit wiring — see above).
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call — multi_input_bar.js
function buildAskCalibrationFormDom(info) {
	const form = document.createElement("form");
	form.className = "ask-calibration-form";
	form.noValidate = true;

	// The model-composed preamble (a conversational lead-in, display-only) —
	// the form's FIRST child, before the question. Omitted entirely when empty
	// (no empty space).
	if (info.preamble) {
		const preamble = document.createElement("div");
		preamble.className = "ask-calibration-preamble";
		preamble.innerText = info.preamble;
		form.appendChild(preamble);
	}

	// The model-composed question (display-only — read from the tool_use input).
	if (info.question) {
		const question = document.createElement("div");
		question.className = "ask-calibration-question";
		question.innerText = info.question;
		form.appendChild(question);
	}

	// (a) The model-composed choices, one button each (the label is the
	// answer, captured locally by the bar — the click wiring is the bar's).
	if (info.choices.length > 0) {
		const choices = document.createElement("div");
		choices.className = "ask-calibration-choices";
		for (const choice of info.choices) {
			const btn = document.createElement("button");
			btn.type = "button";
			btn.className = "ask-calibration-choice";
			btn.innerText = choice;
			choices.appendChild(btn);
		}
		form.appendChild(choices);
	}

	// (b) The free-form answer — the shared answer-input surface (a stacked
	// `.calibration-field` label + textarea, identical to the questions
	// subpage's manual-add answer).
	const answerField = document.createElement("label");
	answerField.className = "calibration-field";
	answerField.textContent = "Or answer in your own words";
	const answerInput = document.createElement("textarea");
	answerInput.rows = 2;
	answerInput.placeholder = "Type your answer…";
	answerField.appendChild(answerInput);
	form.appendChild(answerField);

	const actions = document.createElement("div");
	actions.className = "ask-calibration-actions";

	// (c) Skip → the literal "[skipped]" (the bar wires the capture). The ONE
	// global submit is the composer's `#send-btn` — there is no per-form "Send
	// answer" button (plan 0115 Inc 3 removed the redundant affordance).
	const skipBtn = document.createElement("button");
	skipBtn.type = "button";
	skipBtn.className = "ask-calibration-skip";
	skipBtn.innerText = "Skip";
	actions.appendChild(skipBtn);

	form.appendChild(actions);

	return form;
}

/**
 * Render a run's non-U members as ONE assistant card — the run-aware
 * counterpart of `appendTurn`'s card body, for the ladder's tier 3 (the
 * well-formed `appendTurn` is the source of truth; this MIRRORS it). The
 * members (in path order) render as one continuous assistant body:
 *   - tool_use/tool_result (C/R) nodes → collapsible activity entries,
 *     grouped into a `.turn-activity` div (chrome-LESS — they are run
 *     members, never cards);
 *   - an intermediate assistant (A_trunc) node → its text as a plain
 *     `.auto-continue-text` paragraph (reasoning blocks as entries above it);
 *   - a synthetic notice member → an in-card notice (dev-gated);
 *   - the run's TERMINAL leaf (the last member) → its reasoning + text as the
 *     card's main content (assistant only), and the card chrome. The chrome is
 *     role-aware (plan 0099 inc 7, point 1): an ASSISTANT terminal gets the
 *     full assistant chrome (badge + switch + Edit/Branch/Continue/Delete); a
 *     C/R terminal (a run in progress) passes its actual non-assistant role so
 *     the assistant-only variant switcher / Branch are suppressed, plus
 *     hideEdit/hideFork — so the C/R card shows ONLY Continue (driven by
 *     continueLeafForNode) + Delete (a run-delete).
 *
 * The chrome is attempted in a `try/catch` (like `appendNeutralBox`): the
 * fallback must never throw, so a terminal leaf whose run chain is broken
 * renders the card without the badge (the error is `console.warn`'d, not
 * swallowed). The card's `data-msg-id` is the terminal leaf's id (the C/R
 * leaf's id when the run is in progress) — the flat `data-msg-id` model is
 * preserved (inner entries carry their own ids, not top-level children).
 * @param {Array<Message>} members — the run's non-U nodes in path order
 * (a leading branch-flow synthetic is the card's first member, as in
 * `appendTurn`; a chat-flow notice is NOT included — the caller renders it
 * standalone).
 * @param {boolean} onPath — whether the run is on the active path.
 * @returns {string} the card's data-msg-id (the terminal leaf's id).
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call — render_ladder.js
function appendRunCard(members, onPath) {
	const terminal = members[members.length - 1];
	const isTerminalAssistant = terminal.role === "assistant";

	const el = document.createElement("div");
	el.className = "message assistant";
	el.setAttribute("data-msg-id", terminal.id);
	if (onPath) {
		el.style.borderLeft = "3px solid var(--jd-blue)";
	}

	// tool_use block id → tool name across the run's C nodes, so a
	// tool_result (R) entry renders by the tool that produced it (query_sql →
	// table) — mirrors `appendTurn`. The terminal A is a text node (no tool
	// blocks), so including it is a no-op.
	const toolNameById = /** @type {Record<string, string>} */ ({});
	for (const node of members) {
		for (const block of node.content) {
			if (block.type === "tool_use") toolNameById[block.id] = block.name;
		}
	}

	// The non-terminal members, in path order, as ONE continuous body.
	/** @type {HTMLElement | null} */
	let activity = null;
	const body = isTerminalAssistant ? members.slice(0, -1) : members;
	for (const node of body) {
		if (
			node.content_type === "tool_use" ||
			node.content_type === "tool_result"
		) {
			if (!activity) {
				activity = document.createElement("div");
				activity.className = "turn-activity";
				el.appendChild(activity);
			}
			for (const block of node.content) {
				if (block.type === "text") {
					if (block.text) {
						const text = document.createElement("div");
						text.className = "activity-text";
						text.innerText = block.text;
						activity.appendChild(text);
					}
				} else if (block.type === "reasoning") {
					activity.appendChild(buildReasoningEntry(block));
				} else {
					activity.appendChild(
						buildActivityEntry(
							block,
							node.id,
							block.type === "tool_result"
								? toolNameById[block.tool_use_id]
								: undefined,
						),
					);
				}
			}
		} else if (node.role === "assistant") {
			// An intermediate (truncated) assistant — a plain paragraph,
			// rendered identically to the final A's text (mirrors `appendTurn`).
			activity = null;
			for (const block of node.content) {
				if (block.type === "reasoning") {
					el.appendChild(buildReasoningEntry(block));
				}
			}
			const trunc = document.createElement("div");
			trunc.className = "auto-continue-text";
			trunc.setAttribute("data-msg-id", node.id);
			trunc.innerText = plainTextBlocks(node.content);
			el.appendChild(trunc);
		} else {
			// A synthetic notice member (a branch-flow notice, the card's first
			// member) — an in-card notice, dev-gated exactly like `appendTurn`.
			activity = null;
			if (JD.state.developerMode) {
				const noticeBody = buildNoticeBody(splitNoticeContent(node));
				if (noticeBody) {
					noticeBody.className = "notice";
					noticeBody.setAttribute("data-msg-id", node.id);
					el.appendChild(noticeBody);
				}
			}
		}
	}

	if (isTerminalAssistant) {
		// The terminal A's reasoning + text — the card's main content.
		for (const block of terminal.content) {
			if (block.type === "reasoning") {
				el.appendChild(buildReasoningEntry(block));
			}
		}
		const content = document.createElement("div");
		content.innerText = plainTextBlocks(terminal.content);
		el.appendChild(content);
		// Chrome ONLY on the run's real terminal leaf (an assistant) — the
		// branchable leaf. Attempted (the fallback must never throw): a broken
		// run chain renders the card without the badge.
		try {
			attachMessageChrome(el, "assistant", terminal.id);
		} catch (err) {
			console.warn(
				"[appendRunCard] chrome not attached for terminal leaf",
				terminal.id,
				"— the node does not resolve a full run chain; the card renders without the badge:",
				err instanceof Error ? err.message : String(err),
			);
		}
	} else {
		// A C/R terminal (a run in progress — plan 0099 inc 7, point 1): the run
		// is RESUMABLE, so the card offers a Continue affordance (driven by
		// continueLeafForNode — it returns {runId} for a C/R leaf) and a Delete
		// (a run-delete, see deleteMessage). It passes the terminal's ACTUAL
		// non-assistant role (keeping the assistant-default Edit/Fork
		// affordances suppressed) and hideEdit/hideFork (a run-in-progress leaf
		// has nothing to edit or fork from) — but showSiblings: true, because
		// sibling navigation (the variant switcher, which resolves up to the
		// run's anchor U and is role-agnostic) belongs at the end of a run
		// regardless of the terminal's role (plan 0099 inc 7, N1), and
		// showBranch: true for the "start over" path (0112 item 2): a new
		// sibling variant that re-runs the run, without finalizing or navigating
		// (the in-flight gate in branchMessage still protects an actively
		// streaming run). So the card shows the switcher + Branch + Continue +
		// Delete (hideContinue suppresses Continue while the multi input bar
		// takes the continuation point). Attempted (the fallback must never
		// throw).
		//
		// Plan 0115: a run paused on ≥1 ask_calibration tool_use
		// (pendingAskCalibrations — every pending ask call, C order) takes the
		// MULTI INPUT BAR in the `#composer` slot (window.showMultiInputBar)
		// instead of the generic Continue button (hideContinue) — the answer
		// forms live in the bar, NOT the run card (the old inline form is
		// gone; buildAskCalibrationFormDom feeds the bar's panels). A pause
		// with no pending ask call (a non-ask or ask-free mixed pause) keeps
		// the Continue button. The bar signaling is independent of the chrome
		// try/catch.
		const askInfos = pendingAskCalibrations(terminal);
		try {
			attachMessageChrome(el, terminal.role, terminal.id, {
				hideEdit: true,
				hideFork: true,
				hideContinue: askInfos.length >= 1,
				showSiblings: true,
				showBranch: true,
			});
		} catch (err) {
			console.warn(
				"[appendRunCard] chrome not attached for C/R terminal leaf",
				terminal.id,
				"— the node does not resolve a full run chain; the card renders without the badge:",
				err instanceof Error ? err.message : String(err),
			);
		}
		if (askInfos.length >= 1) {
			// The bar mounts into `#composer` (replacing the input bar while
			// the visible run is paused on ask_calibration call(s)).
			window.showMultiInputBar(terminal.id, askInfos);
		} else {
			// The visible run is not paused on ask_calibration — clear the bar
			// (the swap-out; a no-op when the bar is not active).
			window.hideMultiInputBar();
		}
	}

	messagesDiv.appendChild(el);
	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return terminal.id;
}

/**
 * Render a `[U, N]` USER RUN (a first-class run type, plan 0102; origin plan
 * 0099 inc 7 N4/B). The user run is the `[U, N]` unit: a U node (the run's head
 * / branch point) whose only child is the user-run notice N. It renders as:
 *   - ALWAYS (every mode): a chrome-LESS user card (the U), keyed by
 *     `uNode.id`. The unit's chrome keys on the N leaf, so the U carries NO
 *     run-chrome of its own while an N sits below it (user decision 2).
 *   - DEVELOPER MODE ONLY: the N block — the run's LEAF — as a HYBRID notice:
 *     a top-level `.message.notice.user-run-notice` child of `#messages`,
 *     keyed by the N's id, INDENTED under the U (signals run membership) in a
 *     LIGHTER treatment than the assistant card (no shared background box).
 *
 * Bug A fix (plan 0102): the N block is dev-gated AS A WHOLE (element + body +
 * chrome), not just the body. In NORMAL (user) mode the N is COMPLETELY HIDDEN
 * — no block, no body, no chrome — so the user run reads as a single
 * chrome-LESS user card. (The prior code emitted a bare amber box in normal
 * mode with only the body gated — the "ghost" N block. Now the whole block is
 * developer-only.)
 *
 * In developer mode the N block carries the LEAF chrome (the run tail's action
 * bar, keyed on the N) that a non-terminal notice lacks:
 *   - DELETE — a NODE-DELETE by the N's id (`deleteNode`, role-agnostic at the
 *     backend): removes the notice, leaving the U a childless leaf (a legal
 *     resumable state the user can continue from);
 *   - CONTINUE — a developer affordance: starts the run FROM THE U (`runId`
 *     null — see `continueRun` / `continueLeafForNode`, keyed on the N leaf).
 * No Edit/Branch/Fork: the N is a synthetic leaf (not branchable / editable /
 * forkable). The action bar is built manually (like `appendNeutralBox`'s
 * decoupled delete).
 *   (Gap 1 companion, landed in conversation.js): `continueRun` /
 *   `continueLeafForNode` now recognize BOTH the legacy chat-flow notice
 *   (run_id NULL) and the first-class N (run_id `'r_' || U.id`, parented on a
 *   user node) as a startable user-run leaf, so the dev-mode Continue here
 *   starts the run from the U. The 0016-backfill shape (run_id `'r_' || N.id`,
 *   parented on the N itself) is intentionally NOT recognized — no special case.
 *
 * The N's `run_id` distinguishes the two shapes of the user run (both render
 * identically here): `'r_' || U.id` (the first-class run member, plan 0102
 * DD1 Option B) or NULL (the legacy chat-flow user turn, pre-0102 data). The
 * tier-0 recognizer in `appendTurnRobust` accepts both.
 *
 * The flat card-identity convention is preserved: every emitted child is a
 * top-level `#messages` child keyed by its own node id (U → `uNode.id`, N →
 * `nNode.id`). The run is never keepable (`isKeepableRun` rejects any
 * synthetic-containing run), so cards are re-created on every rebuild and need
 * no `keptIds` / `clearMessagesExcept` changes.
 * @param {Message} uNode — the U (user) node (the run's head / branch point).
 * @param {Message} nNode — the user-run notice, the run's leaf (run_id
 *     `'r_' || U.id`, or NULL for legacy data).
 * @param {boolean} onPath — whether the run is on the active path.
 * @returns {string} the leaf's id (the N's id).
 */
// biome-ignore lint/correctness/noUnusedVariables: cross-file call — render_turn.js / render_ladder.js
function appendUserRun(uNode, nNode, onPath) {
	// (a) The U — a chrome-LESS user card. The unit's chrome keys on the N
	//     leaf, so the U carries NO run-chrome of its own when an N sits below
	//     it (user decision 2). Same card identity / on-path accent as
	//     `appendMessage`'s user card, minus the action bar.
	const uEl = document.createElement("div");
	uEl.className = "message user";
	uEl.setAttribute("data-msg-id", uNode.id);
	if (onPath) {
		uEl.style.borderLeft = "3px solid var(--jd-blue)";
	}
	const uContent = document.createElement("div");
	uContent.innerText = plainTextBlocks(uNode.content);
	uEl.appendChild(uContent);
	messagesDiv.appendChild(uEl);

	// (b) The N — the user-run notice block, DEV-GATED AS A WHOLE (Bug A, plan
	//     0102): in normal (user) mode the N is COMPLETELY HIDDEN (no block, no
	//     body, no chrome) — the user run reads as a single chrome-LESS user
	//     card. In developer mode it renders as a HYBRID notice: a top-level
	//     `.message.notice.user-run-notice` child of `#messages`, keyed by the
	//     N's id, INDENTED under the U in a lighter treatment than the assistant
	//     card, carrying the LEAF chrome (Delete + Continue).
	if (JD.state.developerMode) {
		const nEl = document.createElement("div");
		nEl.className = "message notice user-run-notice";
		nEl.setAttribute("data-msg-id", nNode.id);
		// The notice body (the preamble + raw marker lines) — developer-only.
		const body = buildNoticeBody(splitNoticeContent(nNode));
		if (body) {
			nEl.appendChild(body);
		}
		// The LEAF action bar (the run tail's set, keyed on the N): Delete +
		// Continue. Built manually (like `appendNeutralBox`'s decoupled
		// delete). No Edit/Branch/Fork.
		const actions = document.createElement("div");
		actions.className = "msg-actions";
		const deleteBtn = document.createElement("button");
		deleteBtn.className = "msg-action-btn delete-action";
		deleteBtn.innerText = "Delete";
		deleteBtn.title = "Delete this message";
		deleteBtn.onclick = () => deleteNode(nNode.id);
		actions.appendChild(deleteBtn);
		const continueBtn = document.createElement("button");
		continueBtn.className = "msg-action-btn continue-action";
		continueBtn.innerText = "Continue";
		continueBtn.title =
			"Continue this user run (start the run from the user message)";
		continueBtn.onclick = () => continueRun(nNode.id);
		actions.appendChild(continueBtn);
		nEl.appendChild(actions);
		messagesDiv.appendChild(nEl);
	}

	messagesDiv.scrollTop = messagesDiv.scrollHeight;
	return nNode.id;
}

window.appendNeutralBox = appendNeutralBox;
