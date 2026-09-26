/** Model from backend /models endpoint */
interface JDModel {
	id: string;
	name: string;
}

/**
 * Tool from the backend /tools endpoint (the canonical registry, plan 0041
 * Phase 3). Mirrors the backend's `ToolSpec` — name + description + the
 * JSON-schema `input_schema` object (the same shape `call_llm` embeds in the
 * per-provider `tools` array).
 */
interface JDTool {
	name: string;
	description: string;
	input_schema: Record<string, unknown>;
}

/** Mutable shared state object assigned to window.state */
interface JDState {
	models: Array<JDModel>;
	activePath: Array<[string, number]>;
	messageById: Record<string, JDMessage>;
	childrenByParent: Map<string, Array<JDMessage>>;
	bvcv: JDBvcv;
	/**
	 * Stale-child tracking (per-view session state, never synced to the
	 * backend): edited non-leaf user message id → the max variant among its
	 * children at edit time. Assistant children at or below that variant are
	 * stale (written to the old text); later Branch variants (higher) are
	 * fresh. Cleared on any conversation (re)fetch.
	 */
	staleChildren: Record<string, number>;
	sidebarVisible: { value: boolean };
	isSending: { value: boolean };
	isFetchingConversation: { value: boolean };
	/** Insights view request lifecycle (0034); see JDInsightsState. */
	insights: JDInsightsState;
	/** Data explorer view request lifecycle (0034); see JDDataExplorerState. */
	dataExplorer: JDDataExplorerState;
	/** Applications view lifecycle (0035); see JDApplicationsState. */
	applications: JDApplicationsState;
	/** Calibration view lifecycle (0036); see JDCalibrationState. */
	calibration: JDCalibrationState;
	/**
	 * The open conversation's linked job ids (0044 m2m, from the
	 * authoritative GET /conversations/:id/applications); empty when
	 * unlinked / no conversation open. M:N — a conversation can link several
	 * jobs (the common case is one, linked at creation).
	 */
	currentConversationApplicationIds: string[];
	/**
	 * The tool registry (GET /tools) — one entry per tool the backend knows
	 * about. The top-bar tool toggle renders one checkbox per entry.
	 */
	tools: Array<JDTool>;
	/**
	 * The globally enabled tool NAMES (plan 0041 Phase 3), managed by the
	 * top-bar tool toggle. Sent dense-in as `tools` on every POST /; an empty
	 * set offers the model no tools.
	 */
	enabledTools: Array<string>;
	/**
	 * Whether the model may GENERATE reasoning on the next turn (plan 0052),
	 * managed by the top-bar toggle. Sent dense-in as `generate_reasoning`
	 * on POST / and branch bodies. Controls generation only — reasoning
	 * blocks are persisted and re-fed regardless of this flag.
	 */
	generateReasoning: boolean;
	/**
	 * Developer mode (plan 0043): when true, synthetic staleness notices are
	 * rendered fully (preamble + raw @@jd-app marker lines); when false they
	 * are hidden. Mirrors the generateReasoning toggle.
	 */
	developerMode: boolean;
}

/**
 * Status of a per-view backend request lifecycle (0034). Held in a per-view
 * state slot so a view switch never loses state: `pending` keeps spinning,
 * `done`/`error` render on return, and the in-flight request is never cancelled.
 */
type JDViewStatus = "idle" | "pending" | "done" | "error";

/** Insights view (POST /analyze) request/response lifecycle slot. */
interface JDInsightsState {
	status: JDViewStatus;
	/** The mined insight text (meaningful when status === "done"). */
	result: string;
	/** Raw error detail (meaningful when status === "error"). */
	error: string;
}

/** Data explorer view (POST /query) request/response lifecycle slot. */
interface JDDataExplorerState {
	status: JDViewStatus;
	/** Result rows: union-of-keys objects (a key may be absent or null per row). */
	rows: Array<Record<string, unknown>>;
	/** True when the 1000-row cap was reached (meaningful when done). */
	truncated: boolean;
	/** Raw error detail (meaningful when status === "error"). */
	error: string;
	/** The query that produced the current result ("" when idle). */
	query: string;
}

/**
 * Applications view (0035) lifecycle slot. `items` doubles as the shared job
 * cache for the composer's job picker and the conversation header's job
 * label. Held in state so a view switch never loses the selected detail or a
 * pending request (never cancelled on switch — the promise settles and the
 * view re-renders from the slot).
 */
interface JDApplicationsState {
	/** GET /applications list lifecycle. */
	listStatus: JDViewStatus;
	/** List rows (the job cache; newest first). */
	items: Array<ApplicationListItem>;
	/** Raw error detail (meaningful when listStatus === "error"). */
	listError: string;
	/** True while the create form pane is open. */
	creating: boolean;
	/** Create-form local validation error ("" when none). */
	createError: string;
	/** The selected job's id (detail pane), or null (list pane). */
	selectedId: string | null;
	/**
	 * The list row whose inline detail is expanded (plan 0042 Inc 3), or null
	 * (none expanded). Single-expand: exactly one row at a time — expanding a
	 * row collapses any other on the next render. Drives the list render only
	 * (zero-fetch: the detail is re-emitted from the already-present row).
	 */
	expandedId: string | null;
	/** GET /applications/:id lifecycle. */
	detailStatus: JDViewStatus;
	/** The full row (meaningful when detailStatus === "done"). */
	detail: Application | null;
	/** Raw error detail (meaningful when detailStatus === "error"). */
	detailError: string;
	/** True while the detail is in inline-edit mode (form prefilled). */
	editing: boolean;
	/** Edit-mode local validation error ("" when none). */
	editError: string;
	/** This job's linked conversations (GET /applications/:id/conversations — the 0044 m2m). */
	linkedConvsStatus: JDViewStatus;
	linkedConvs: Array<JDJobConversationItem>;
	linkedConvsError: string;
	/** Transient banner: create/delete outcomes, cascade-count mismatch. */
	notice: string;
}

/** POST /analyze request body. `model_id` is REQUIRED (400 if missing). */
interface JDAnalyzeRequest {
	prompt: string;
	model_id: string;
}

/** POST /analyze response. */
interface JDAnalyzeResponse {
	insight: string;
}

/** POST /query request body. */
interface JDQueryRequest {
	query: string;
}

/**
 * POST /query response. `data` is an array of row objects; the column set is
 * the UNION of keys across rows (a key may be absent or null in a given row).
 */
interface JDQueryResponse {
	data: Array<Record<string, unknown>>;
	truncated: boolean;
}

// --- Applications (0035) ---

/**
 * `GET /applications` list projection (newest first). Plan 0042 D2 widens it
 * to the FULL `Application` field set plus `created_at`, so the front-door
 * table and its expand are zero-fetch (no per-row `GET /applications/:id`).
 * A nullable column is `null` when absent. `created_at` is the serialized
 * timestamp string.
 */
interface ApplicationListItem {
	id: string;
	company: string;
	company_score: number | null;
	llm_score: number | null;
	source: string | null;
	resume_version: string | null;
	job_title: string | null;
	job_description: string | null;
	applicants: number | null;
	cover_letter: string | null;
	response_delay: number | null;
	initial_response: string | null;
	interview_invite: boolean | null;
	code_challenge: boolean | null;
	first_interview: boolean | null;
	tech_interview: boolean | null;
	declined_referred: boolean | null;
	score: number | null;
	reasons: string | null;
	job_type: string | null;
	extra_stats: string | null;
	created_at: string | null;
}

/**
 * `GET /applications/:id` — the full row. INTEGER columns are numbers, the
 * status flags are booleans, and every nullable column is `null` when absent.
 */
interface Application {
	id: string;
	company: string;
	company_score: number | null;
	llm_score: number | null;
	source: string | null;
	resume_version: string | null;
	job_title: string | null;
	job_description: string | null;
	applicants: number | null;
	cover_letter: string | null;
	response_delay: number | null;
	initial_response: string | null;
	interview_invite: boolean | null;
	code_challenge: boolean | null;
	first_interview: boolean | null;
	tech_interview: boolean | null;
	declined_referred: boolean | null;
	score: number | null;
	reasons: string | null;
	job_type: string | null;
	extra_stats: string | null;
}

/** POST /applications response. */
interface JDApplicationCreateResponse {
	id: string;
}

/**
 * PUT /applications/:id response. Partial-update semantics: a field present
 * in the request (even `""`) sets the column; an absent (or `null`) field is
 * unchanged. `fields_updated` counts the columns the request actually set.
 */
interface JDApplicationUpdateResponse {
	status: "updated";
	application_id: string;
	fields_updated: number;
}

/**
 * DELETE /applications/:id response. `links_removed` is the number of
 * `conversation_applications` link rows the delete removed (counted in the
 * same transaction); the linked conversations themselves SURVIVE the delete.
 * Only the job's calibration Q&A cascade-delete.
 */
interface JDApplicationDeleteResponse {
	status: "deleted";
	application_id: string;
	links_removed: number;
}

/**
 * `GET /conversations` list row (and the header fields of
 * `GET /conversations/:id`). Carries no job link (0044 dropped
 * `conversations.application_id` — a job's linked conversations come from the
 * `conversation_applications` m2m, `GET /applications/:id/conversations`).
 */
interface JDConversationListItem {
	id: string;
	title: string;
	model_id: string | null;
}

/** `GET /applications/:id/conversations` row — a job's linked conversations (the 0044 m2m), newest first. */
interface JDJobConversationItem {
	id: string;
	title: string;
	model_id: string | null;
	created_at: string;
}

// --- Conversation validation (0051) ---

/**
 * One violation reported by `GET /conversations/:id/validate` (0051,
 * rescope 0055 Inc 1). `type` is a SEMANTIC KEY: `childless_u` (a U node
 * with no children — the one on the active path blocks generation),
 * `truncated_run` (a run with a head but no final A), `invariant`
 * (structural safety net — indicates a backend bug). `misplaced_notice` (a
 * staleness notice attached to an assistant message instead of a user message
 * — a non-optimal legacy ordering, not a blocker) is the fourth kind. All
 * English copy is frontend-owned (`VIOLATION_COPY`, keyed by `type`) — the
 * backend sends no display text.
 */
/**
 * Severity of a validation violation (0082 Stage 2): `error` is a real
 * structural problem, `warning` is non-blocking — the conversation still
 * renders and works normally.
 */
type Severity = "error" | "warning";
interface JDViolation {
	type: "childless_u" | "truncated_run" | "invariant" | "misplaced_notice";
	node_id: string;
	/** True when the violating node sits on the active path (the urgent one). */
	on_active_path: boolean;
	/** Severity level surfaced as an additive badge in the validation panel. */
	level: Severity;
}

/**
 * One entry of `VIOLATION_COPY` (0055 Inc 1): the frontend-owned English
 * copy for one violation type — the row's `label`, the `description`, and
 * the `solutions` list. Each solution is `{ text, available }`: `text` is
 * the line the user reads and acts on via the normal UI (the panel offers
 * no fix actions), and `available: false` means the UI can't do it yet —
 * the line is still shown, but dimmed with a "(not yet)" marker.
 */
interface JDViolationCopy {
	label: string;
	description: string;
	solutions: Array<{ text: string; available: boolean }>;
}

/**
 * `GET /conversations/:id/validate` (0051) response — report-only, applies
 * nothing. A clean conversation returns `violations: []`; an empty
 * conversation is NOT a violation and also returns `violations: []`.
 */
interface JDValidateResponse {
	violations: Array<JDViolation>;
}

// --- Calibration (0036) ---

/**
 * A recorded calibration Q&A row (`GET`/`POST /calibration/questions`).
 * `application_id` is null for a global question (not tied to a job).
 */
interface CalibrationQuestion {
	id: string;
	application_id: string | null;
	question: string;
	answer: string;
	created_at: string;
}

/** POST /calibration/suggest response (NOT persisted — question texts only). */
interface JDCalibrationSuggestResponse {
	suggestions: Array<string>;
}

/** POST /calibration/derive response (NOT persisted — a background draft). */
interface JDCalibrationDeriveResponse {
	draft: string;
}

/**
 * Calibration view (0036) lifecycle slot. The learning loop: record Q&A
 * (the user's own words) about the jobs being reviewed, suggest questions for
 * the current job, and derive a background draft. Held in state so a view
 * switch never loses the scope, the recorded list, or a pending request (never
 * cancelled on switch — the promise settles and the view re-renders from it).
 *
 * `draft` is the derived background proposal: a TRANSIENT, in-memory value
 * shown as the "Draft (unsaved)" overlay in the Background view (0032). It is
 * persisted ONLY via the user's explicit Save (PUT /user-background); deriving
 * alone never writes the background.
 */
interface JDCalibrationState {
	/** The job the view is scoped to (null = global). Set by the entry points. */
	applicationId: string | null;
	/** GET /calibration/questions lifecycle. */
	questionsStatus: JDViewStatus;
	/** The recorded Q&A (all, or for the scoped job). */
	questions: Array<CalibrationQuestion>;
	/** Raw error detail (meaningful when questionsStatus === "error"). */
	questionsError: string;
	/** Local validation error for the manual "add a question" form ("" when none). */
	addError: string;
	/** POST /calibration/suggest lifecycle. */
	suggestStatus: JDViewStatus;
	/** LLM-suggested question texts (NOT saved). */
	suggestions: Array<string>;
	/** Per-suggestion "recorded" flag (parallel to `suggestions`). */
	suggestionsRecorded: Array<boolean>;
	/** Raw error detail (meaningful when suggestStatus === "error"). */
	suggestError: string;
	/** POST /calibration/derive lifecycle. */
	deriveStatus: JDViewStatus;
	/** Raw error detail (meaningful when deriveStatus === "error"). */
	deriveError: string;
	/**
	 * The derived background draft (a proposal, NOT saved). Empty = no pending
	 * draft. Shown as the "Draft (unsaved)" overlay in the Background view;
	 * persisted only via the user's explicit PUT /user-background.
	 */
	draft: string;
}

/**
 * Canonical content block (plan 0041 keystone) — mirrors the backend's
 * `ContentBlock` wire shape (serde tag `type`, snake_case). A message's
 * `content` is ALWAYS an array of these; `content_type` names the node's kind.
 */
type JDContentBlock =
	| { type: "text"; text: string }
	| {
			type: "tool_use";
			id: string;
			name: string;
			input: Record<string, unknown>;
	  }
	| {
			type: "tool_result";
			tool_use_id: string;
			content: string;
			is_error: boolean;
	  }
	| {
			type: "reasoning";
			text: string;
			/** Provider signature (plan 0052); null on the OpenAI path. */
			signature: string | null;
	  };

/**
 * Message role (plan 0050: specific roles). The role alone identifies the
 * node kind — compound role+content_type checks are redundant: `user` ⟺ the
 * U (user text) node, `assistant` ⟺ the final A (assistant text) node,
 * `tool_use`/`tool_result` ⟺ the run-internal C/R nodes (activity entries —
 * never cards), `synthetic` ⟺ a backend-injected staleness notice, with two
 * placements (both at run span index 1 — child of the run's U node, parent
 * of the run head): a CHAT-flow notice (0081 follow-up) — NOT a run member
 * (run_id NULL), a standalone amber block BETWEEN the user card and the
 * assistant card, rendered by `appendNotice` — or a BRANCH-flow notice
 * (plan 0078 B) — a RUN MEMBER (it carries the run's run_id, plan 0078 F4),
 * rendered by `appendTurn` INSIDE the assistant card as its first member
 * (plan 0078 F2). Both are fully visible (preamble + raw @@jd-app marker
 * lines) in developer mode, hidden in normal mode (no DOM emitted). Never a
 * card: no chrome, no actions (the backend does not let you
 * edit/branch/delete it).
 */
type JDRole = "user" | "assistant" | "tool_use" | "tool_result" | "synthetic";

/** Message shape stored in messageById */
interface JDMessage {
	id: string;
	role: JDRole;
	/** Decoded canonical content-block array (plan 0041 Phase 3). */
	content: JDContentBlock[];
	/** Node kind: "text" | "tool_use" | "tool_result". */
	content_type: string;
	/**
	 * The run this node belongs to: `'r_'` + the head's id (plan 0050).
	 * `null` for U nodes and for chat-flow staleness notices (0081 follow-up:
	 * a separate run-boundary node, run_id NULL); a branch-flow staleness
	 * notice is a RUN MEMBER and carries the run's run_id (plan 0078 F4). The
	 * run is the card's identity — the badge, the
	 * ◀▶ arrows, and the delete endpoint all address it via this — and run
	 * membership is keyed on this (never on structural inference).
	 */
	run_id: string | null;
	variant: number;
	parent_id: string | null;
}

/**
 * Dense `branch_viewed_child_variant` (bvcv) map: keyed on EXACTLY the U
 * nodes (role user, ≥1 child run) → the viewed CHILD's variant (a run head,
 * or a staleness notice above one — branch-flow: a run member; chat-flow:
 * run_id NULL, 0081 follow-up — all are the U node's children, plan 0078
 * B/F4), **including `=1` entries**; nodes with no children carry
 * NO entry (plan 0050: only a U node's children carry dense variants — the
 * heads and the branch-flow notices; U nodes and run-internal members are
 * the 0 sentinel, so they can be neither keys nor values).
 *
 * **Dense in, dense out.** Every edit op (chat, branch, edit, delete, fork)
 * sends the COMPLETE pre-op map as `branch_viewed_child_variant`; every
 * response returns the COMPLETE post-op map. Per-op response rules:
 * - chat: payload + {new U → 1} — the only new key (the old parent is a
 *   non-U leaf, never keyed; conversation-creating chat: {new root U → 1})
 * - branch: payload + {U of the branched run → max child variant + 1}
 *   (the new child is a head, or a branch-flow notice above one)
 * - edit: payload verbatim
 * - delete: (payload − the deleted node's sibling set under its parent) +
 *   {deleted node's parent → repointed child's new variant, when the
 *   repoint fired}
 * - fork: the clone's dense all-1s map (every U in the clone → 1)
 * - GET: {u → stored bvcv[u] : u is a U node with children}
 *
 * The frontend MUST **wholesale-replace** its bvcv from each response:
 * never merge, never partial-update, never fill in defaults (`unwrap_or(1)`
 * style). Sparsity hides errors — a missing entry is a contract violation.
 * Size invariant, valid at all times: `bvcv.size == #(U nodes with children)`.
 * After client-only navigation (switch_sibling analog) the stored *values*
 * lag the navigation until the next edit op, but the *key set* stays complete.
 */
interface JDBvcv {
	[messageId: string]: number;
}

/** Backend config injected by .jd-config.js */
interface JDConfig {
	port: number;
}

// Aliases — .js files use these short names via `@type {X}` annotations.
type State = JDState;
type Message = JDMessage;
type Model = JDModel;
type Tool = JDTool;

// --- Global declarations (visible via `/// <reference path="./global.d.ts" />`) ---

// App
declare function api(path: string): string;
declare function createNewConversation(): void;
/**
 * Reset the conversation view to a fresh empty state (id/model channels,
 * message tree, bvcv, header model + job displays). Shared by "New Chat" and
 * by flows that lose the open conversation under them (e.g. a 0035 delete
 * cascade). Does NOT switch views or refresh the sidebar.
 */
declare function resetConversationState(): void;
declare function switchView(
	viewId:
		| "conversation"
		| "applications"
		| "background"
		| "insights"
		| "data-explorer"
		| "calibration",
): void;
declare function setConversationId(id: string): void;

// Sidebar
declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

// Settings
declare function loadBackground(): void;
declare function saveBackground(): void;

// Insights / Data explorer (0034)
/** Render the Insights view from its held state slot (JD.state.insights). */
declare function renderInsightsView(): void;
/** Send the Insights prompt via POST /analyze (never cancelled on view switch). */
declare function handleInsightsSend(): Promise<void>;
/** Render the Data explorer view from its held state slot. */
declare function renderDataExplorerView(): void;
/** Run the Data explorer query via POST /query (never cancelled on view switch). */
declare function handleDataExplorerRun(): Promise<void>;

// Applications (0035)
/** applications_fields.js — text fields (empty input = empty string on save; omitted on create). */
declare const APPS_TEXT_FIELDS: Array<keyof Application>;
/** applications_fields.js — integer fields (empty input = leave unchanged on save; omitted on create). */
declare const APPS_NUMBER_FIELDS: Array<keyof Application>;
/** applications_fields.js — boolean status flags. */
declare const APPS_BOOL_FIELDS: Array<keyof Application>;
/** applications_fields.js — read-only detail rows, in display order: [label, field]. */
declare const APPS_DETAIL_FIELDS: Array<[string, keyof Application]>;
/** applications_fields.js — front-door table column headers, in display order. */
declare const APPS_LIST_COLUMNS: Array<string>;
/** applications_fields.js — format a stored field value for the read-only detail (null → "—", booleans → yes/no). */
declare function formatAppFieldValue(value: unknown): string;
/** applications_fields.js — format a created_at timestamp string for the list (renders raw on parse failure). */
declare function formatAppDateTime(value: string | null): string;
/** applications_fields.js — read a form field's text value by name ("" when the element is absent or has no value). */
declare function readAppFieldText(form: HTMLFormElement, name: string): string;
/** Render the Applications view (list / create / detail) from its state slot. */
declare function renderApplicationsView(): void;
/**
 * Fetch GET /applications into the state slot (the job cache shared with the
 * composer picker and conversation header). Never cancelled on view switch.
 */
declare function fetchApplications(): Promise<void>;
/**
 * Per-row "Chat" action (0042 Inc 4): reopen the job's most-recently-active
 * linked conversation (GET .../conversations/most-recent), or start a FRESH
 * conversation and let the user ask the model when none is linked (0045:
 * link-at-birth is gone — the model links the job via its tools).
 */
declare function chatForApplication(applicationId: string): Promise<void>;
/**
 * Render the open conversation's linked jobs (0045 membership) in the
 * conversation header as an interactive member list: one chip per linked
 * application (pill shape reuses the .branch-badge convention), each with a
 * × affordance that unlinks (unlinkConversationApplication). An id missing
 * from the job cache shows the RAW id (no obfuscation) with a title
 * explaining the cache miss. The element stays empty when the id list is
 * empty (no linked jobs).
 */
declare function updateConversationJobDisplay(
	applicationIds: string[],
): Promise<void>;
/**
 * Soft-unlink a job from the OPEN conversation: DELETE
 * /conversations/:id/applications/:application_id (conversation id from the
 * #current-conversation-id channel). A network failure or non-2xx is
 * surfaced verbatim (status + raw body) and local state is left untouched;
 * on success the id is dropped from JD.state.currentConversationApplicationIds
 * and the header chips re-render. A later touch re-links (soft unlink).
 */
declare function unlinkConversationApplication(
	applicationId: string,
): Promise<void>;
/**
 * Look up a job's "Company — Job title" label in the cache.
 * @returns the label, or null when the id is not in the cache.
 */
declare function getApplicationLabel(applicationId: string): string | null;

// Calibration (0036)
/** Render the Calibration view from its held state slot (JD.state.calibration). */
declare function renderCalibrationView(): void;
/**
 * Fetch GET /calibration/questions (scoped to the current job, or global) into
 * the state slot. Never cancelled on view switch.
 */
declare function fetchCalibrationQuestions(): Promise<void>;
/**
 * Open the Calibration view, scoped to a job (applicationId) or globally
 * (null). Resets the scope-dependent state and switches views.
 */
declare function openCalibration(applicationId: string | null): void;
/** Render the "Draft (unsaved)" overlay in the Background view from state. */
declare function renderBackgroundDraft(): void;
/** Apply the draft into the main background editor for review/editing. */
declare function applyBackgroundDraft(): void;
/** Discard the transient background draft without touching the editor. */
declare function discardBackgroundDraft(): void;

// Conversation
declare function showConversation(
	conversationId: string,
	modelId: string,
): Promise<void>;
declare function syncConversation(conversationId: string): Promise<boolean>;
declare function sendMessage(text: string): Promise<boolean>;
declare function deleteMessage(messageId: string): Promise<void>;
declare function editMessage(messageId: string): Promise<void>;
declare function updateConversationModelDisplay(modelId: string): void;
/**
 * Read-only validation (0055 Inc 1): GET /conversations/:id/validate and
 * render the violations in a `.validation-panel` (refreshed in place when
 * already open — never stacked): translated label + node snippet +
 * translated description + solutions as plain text (no fix actions).
 */
declare function openValidation(): Promise<void>;
/**
 * Append a "Show validation" button to `container` (next to a
 * generation-rejection error display); clicking it opens the read-only
 * validation panel (openValidation).
 */
declare function showValidationAffordance(container: HTMLElement): void;

// Render
/**
 * The `#messages` container — looked up once at load in render.js and shared
 * by render_notices.js (loaded after render.js, which must therefore load
 * first). Declared non-null to match render.js's cast; when `#messages` is
 * missing both files' guards log it and stub the window globals (rendering
 * disabled — the const is never dereferenced).
 */
declare const messagesDiv: HTMLDivElement;
/**
 * Render ONE message node as a card: `user` → the user card; `assistant` →
 * the assistant card (run badge, stale indicator, Edit/Branch/Fork/Delete
 * actions — the run chrome is resolved from `messageId` inside, plan 0050).
 * A `tool_use`/`tool_result` role is NEVER a standalone card — it throws;
 * render it as an activity entry inside its turn's assistant card via
 * `appendTurn`.
 * @returns the rendered node's id.
 */
declare function appendMessage(
	role: JDRole,
	contentType: string,
	blocks: Array<JDContentBlock>,
	messageId: string,
	depth?: number,
	onPath?: boolean,
): string;
/**
 * Render ONE turn (render-as-assy, plan 0041 Phase 3). The run is either
 * `[U]` — a childless U (user) node whose turn's final assistant state was
 * deleted (it is a leaf; the viewed path ends at the question), rendered as
 * just the user card — or `[U, …, A]`: `run[0]` must be the U (user) node
 * (rendered as the user card) and `run[run.length - 1]` the final A
 * (assistant) node; every node between must be a tool_use (C) or tool_result
 * (R) node, or the synthetic staleness notice at span index 1 (roles are
 * specific — plan 0050). For `[U, …, A]`, everything after the user node
 * renders as ONE assistant card: a collapsible activity section (the tool
 * nodes' blocks in order) + the final text; actions are keyed on the final
 * assistant node's id. A malformed run shape throws a clear error — never a
 * silent recovery.
 *
 * 0043 / 0081 follow-up (staleness notice): a run span carries its synthetic
 * staleness notice at span index 1 — the child of the U node, before the head
 * (`[U, N, …, A]`). The placement is decided by the notice's run_id: a CHAT-
 * flow notice (run_id NULL — a separate run-boundary node, NOT a run member)
 * renders as a standalone amber block BETWEEN the user and assistant cards
 * (via `appendNotice`, hidden entirely in normal mode); a BRANCH-flow notice
 * (run_id set — a RUN MEMBER, plan 0078 F4) renders INSIDE the assistant card
 * as the card's FIRST member (plan 0078 F2, hidden entirely in normal mode).
 * A missing/mismatching run_id on a branch-flow notice (or its child head) is
 * a thrown contract violation, no fallback. Both are excluded from the
 * tool-node validation/pairing. There are no trailing synthetics (the 0081
 * follow-up moved the notice before the head).
 * @param run — the turn's nodes in path order (`[U]`, `[U, …, A]`, or `[U, N,
 * …, A]` with a synthetic staleness notice at span index 1 (chat-flow:
 * run_id NULL, standalone; branch-flow: run_id set, in-card)).
 * @param depth — indentation depth (the user node's index on the path).
 * @param onPath — whether this turn is on the active path.
 * @returns the run's terminal node's id — the final assistant node (the
 * branchable leaf) for `[U, …, A]`, the U node itself for `[U]`.
 */
declare function appendTurn(
	run: Array<Message>,
	depth: number,
	onPath: boolean,
): string;
/**
 * Render a loud inline diagnostic for a conversation region that failed to
 * render (plan 0082 Stage 1): the region's nodes — one row each with `id`,
 * `role`, `content_type`, and a short content snippet — plus the thrown error
 * VERBATIM (raw — never obfuscated). Always visible (NOT dev-gated) — a
 * repair signal for the real user. A "stray" like an error bubble
 * (`data-msg-id=""`): removed by `clearMessagesExcept` on the next
 * navigation. No repair — it shows what's there; it does not re-partition,
 * re-render the broken region "correctly", or make it branchable/editable. No
 * validation button (plan 0082 Stage 2).
 * @param nodes — the region's nodes in path order, or the active-path
 * [id, variant] pairs when the node objects are not fully available (a
 * path-resolution failure).
 * @param err — the thrown value, shown verbatim.
 */
declare function appendTurnDiagnostic(
	nodes: Array<Message | [string, number]>,
	err: unknown,
): void;
/**
 * Robustness ladder entry point (plan 0082 Stage 1b) — render ONE turn run,
 * never throwing, always showing what's there: well-formed → `appendTurn`
 * (proper cards); old-shape (trailing misplaced synthetic(s) with a valid
 * assistant before them) → the run proper via `appendTurn` + each trailing
 * synthetic via `appendNotice`; else per-node decomposition (`user` → user
 * card, `synthetic` → notice, anything else → a neutral full-content box via
 * `appendNeutralBox`). Whenever a fallback was used, `markFallbackMessages`
 * tags each message the fallback tier rendered with a subtle corner icon
 * (the thrown error verbatim in the `title` tooltip, developer-mode only).
 */
declare function appendTurnRobust(
	run: Array<Message>,
	depth: number,
	onPath: boolean,
): void;
/**
 * Split a run into its trailing synthetic node(s) (the OLD-SHAPE staleness
 * notice: run_id NULL, parented under the assistant — pre-0081 data) and
 * the run proper before them (`{ proper, trailing }`). null when there is
 * nothing to split (no trailing synthetic, an all-synthetic degenerate run)
 * or the run proper is not an assistant-ending candidate for `appendTurn`
 * (it needs at least `[U, …, A]`).
 */
declare function splitTrailingSynthetics(run: Array<Message>): {
	proper: Array<Message>;
	trailing: Array<Message>;
} | null;
/**
 * Render ONE node as a NEUTRAL FULL-CONTENT box (the ladder's ultimate
 * fallback): the FULL content — `text` blocks as paragraphs, `reasoning`
 * via `buildReasoningEntry`, `tool_use`/`tool_result` via
 * `buildActivityEntry`, any other block type as pretty-printed JSON (nothing
 * is ever hidden) — with the chrome (badge + switch + actions) attempted in
 * a try/catch so BRANCHING POINTS ARE NEVER LOST (a node that doesn't
 * resolve a full run chain renders without the badge; the chrome error is
 * console.warn'd, never swallowed).
 */
declare function appendNeutralBox(
	node: Message,
	depth: number,
	onPath: boolean,
): void;
/**
 * Mark every message rendered via the ladder's tier 2/3 (DEVELOPER-MODE ONLY
 * — no DOM in normal mode) with a subtle floating icon in its bottom-right
 * corner: the per-message "rendered via fallback" signal. `startCount` is the
 * `#messages` child count captured before the fallback tier rendered; the
 * newly-appended `.message` children (from `startCount`) are tagged. The
 * thrown error is preserved verbatim in each icon's `title` tooltip. In
 * normal (user) mode the region shows only its content.
 */
declare function markFallbackMessages(startCount: number, err: unknown): void;
/**
 * Plain-text view of a content-block array: the concatenation of the `text`
 * blocks' text in order (mirrors the backend's `plain_text`; tool blocks
 * carry no display text).
 */
declare function plainTextBlocks(blocks: Array<JDContentBlock>): string;
/**
 * Append ONE chat-flow synthetic staleness-notice node (run_id NULL, 0081
 * follow-up) as a STANDALONE amber block between the user card and the
 * assistant card — NOT a card: no chrome, no actions.
 * Rendered fully (preamble + the raw @@jd-app marker lines) when
 * `JD.state.developerMode` is true; no DOM is emitted at all when false
 * (hidden). The node's single text block carries a human-readable preamble
 * plus one marker line per stale/removed app. The branch-flow INTERIOR
 * notice (a run member hanging between the U node and the run head) does
 * NOT come through here — `appendTurn` renders it inside the assistant
 * card (plan 0078 F2).
 * @param node — the synthetic node (run_id NULL).
 * @param depth — indentation depth (the run's assistant card depth).
 * @returns the rendered node's id.
 */
declare function appendNotice(node: Message, depth: number): string;
/**
 * Split a synthetic notice's single text block into the human-readable
 * preamble and the raw marker lines (plan 0078 F2: shared by the chat-flow
 * standalone block (0081 follow-up) and the in-card branch-flow notice).
 * Marker lines are exactly the lines whose trimmed form starts with
 * `@@jd-app `. (render_notices.js — also called from render.js's
 * `appendTurn` for the in-card branch-flow notice.)
 */
declare function splitNoticeContent(node: Message): {
	preamble: string;
	markerLines: string[];
};
/**
 * Build the notice BODY element (the preamble div + the raw marker-lines
 * block) for a synthetic notice; returns null when there is nothing to show.
 * (render_notices.js — also called from render.js's `appendTurn`.)
 */
declare function buildNoticeBody(parts: {
	preamble: string;
	markerLines: string[];
}): HTMLDivElement | null;
declare function appendError(text: string): void;
declare function showError(
	messageId: string,
	text: string,
	branchFn?: (() => void) | null,
): void;
declare function hideError(messageId: string): void;
declare function clearMessages(): void;
declare function clearMessagesExcept(keptIds: Set<string>): void;

// Tree
declare function buildTree(): void;
declare function renderTree(): void;
declare function renderNavigation(
	oldPath: Array<[string, number]>,
	newPath: Array<[string, number]>,
): void;
/**
 * A run is "keepable" for the partial-rebuild path (renderNavigation) only
 * if it is a shape the kept-id logic is known-correct for: a single `[U]`,
 * or `[U, (tool_use|tool_result)*, A(text)]` with NO synthetic nodes.
 * Anything with a synthetic (a notice, old- or new-shape) or any other
 * shape is NOT keepable and is rebuilt via the ladder instead.
 */
declare function isKeepableRun(runNodes: Array<Message>): boolean;

// Branching
declare function branchMessage(messageId: string): Promise<void>;
declare function forkConversation(messageId: string): Promise<void>;
declare function navigateBranch(messageId: string, direction: number): void;
/**
 * Cancel any pending navigation view-flush and invalidate any in-flight one.
 * Called by edit ops and conversation switches the moment an authoritative
 * sync begins, so a stale navigation write can't race the op's sync.
 */
declare function cancelViewFlush(): void;

// Tree helpers (used by conversation.js, branching.js and render.js)
declare function extendToLeaf(
	path: Array<[string, number]>,
): Array<[string, number]>;
/**
 * Resolve a run's BRANCH ANCHOR (the U node the run branches from) plus the
 * run's TOPMOST node (plan 0078 F1). Run membership is keyed on run_id
 * (plan 0078 F4), never on structural inference: walk up from the head while
 * the parent is a same-run member (run_id === the head's) OR a synthetic
 * notice — a branch-flow notice carries the run's run_id, a chat-flow notice
 * (0081 follow-up) carries no run_id but still hangs between the head and U,
 * so the walk passes through it by ROLE (synthetic). The walk ends at the
 * anchor, which MUST be a user node (anything else, or a missing node, throws
 * — corruption, no fallbacks). The run's current variant at the anchor is the
 * TOPMOST node's variant (N for a noticed run — branch- or chat-flow — the
 * head for a plain run); the siblings at the branch point are the anchor's
 * children (heads and notices alike); navigation writes bvcv under the
 * anchor.
 * @param head — the run head (variant 1, run_id = 'r_' + head id)
 * @returns the U node the run branches from, and the run's topmost node.
 */
declare function resolveRunAnchor(head: Message): {
	anchor: Message;
	topmost: Message;
};

// Utils
declare function extractErrorMessage(response: Response): Promise<string>;

// Validation copy (0055 Inc 1)
/**
 * `window.VIOLATION_COPY` (translations.js): the frontend-owned English copy
 * for the read-only validation flow, keyed by the backend's semantic
 * violation `type`.
 */
declare const VIOLATION_COPY: {
	childless_u: JDViolationCopy;
	truncated_run: JDViolationCopy;
	invariant: JDViolationCopy;
	misplaced_notice: JDViolationCopy;
};
/**
 * Display snippet for a violating node (0055 Inc 1): the first 40 chars of
 * the message's plain text (plus a trailing "…" when the text was longer),
 * or the node id (uuid) itself when no such message exists or it has no
 * text.
 * @param nodeId — the violation's node id
 */
declare function violationSnippet(nodeId: string): string;

// --- JD namespace (shared global object) ---

/** Shared namespace for app functions and state */
interface JDNamespace {
	state: JDState;
}

declare const JD: JDNamespace;

// --- Window augmentation ---

declare interface Window {
	// Shared state
	state: JDState;

	// Backend API helper
	api(path: string): string;
	BACKEND_URL: string;

	// Config injected by .jd-config.js
	__JD_CONFIG__: JDConfig | undefined;

	// Sidebar
	toggleSidebar(): void;
	fetchConversations(): Promise<void>;
	setOnConversationSelected(
		fn: ((convId: string, modelId: string) => void) | null,
	): void;

	// Settings
	loadBackground(): void;
	saveBackground(): void;

	// App
	createNewConversation(): void;
	resetConversationState(): void;
	switchView(
		viewId:
			| "conversation"
			| "applications"
			| "background"
			| "insights"
			| "data-explorer"
			| "calibration",
	): void;

	// Insights / Data explorer (0034)
	renderInsightsView(): void;
	handleInsightsSend(): Promise<void>;
	renderDataExplorerView(): void;
	handleDataExplorerRun(): Promise<void>;

	// Applications (0035)
	renderApplicationsView(): void;
	fetchApplications(): Promise<void>;
	chatForApplication(applicationId: string): Promise<void>;
	updateConversationJobDisplay(applicationIds: string[]): Promise<void>;
	unlinkConversationApplication(applicationId: string): Promise<void>;
	getApplicationLabel(applicationId: string): string | null;
	// Field groups + formatters (applications_fields.js)
	APPS_TEXT_FIELDS: Array<keyof Application>;
	APPS_NUMBER_FIELDS: Array<keyof Application>;
	APPS_BOOL_FIELDS: Array<keyof Application>;
	APPS_DETAIL_FIELDS: Array<[string, keyof Application]>;
	APPS_LIST_COLUMNS: Array<string>;
	formatAppFieldValue(value: unknown): string;
	formatAppDateTime(value: string | null): string;
	readAppFieldText(form: HTMLFormElement, name: string): string;

	// Calibration (0036)
	renderCalibrationView(): void;
	fetchCalibrationQuestions(): Promise<void>;
	openCalibration(applicationId: string | null): void;
	renderBackgroundDraft(): void;
	applyBackgroundDraft(): void;
	discardBackgroundDraft(): void;

	// Conversation
	showConversation(conversationId: string, modelId: string): Promise<void>;
	syncConversation(conversationId: string): Promise<boolean>;
	sendMessage(text: string): Promise<boolean>;
	deleteMessage(messageId: string): Promise<void>;
	editMessage(messageId: string): Promise<void>;
	updateConversationModelDisplay(modelId: string): void;
	openValidation(): Promise<void>;
	showValidationAffordance(container: HTMLElement): void;

	// Validation copy (0055 Inc 1)
	VIOLATION_COPY: {
		childless_u: JDViolationCopy;
		truncated_run: JDViolationCopy;
		invariant: JDViolationCopy;
		misplaced_notice: JDViolationCopy;
	};
	violationSnippet(nodeId: string): string;

	// Render
	appendMessage(
		role: JDRole,
		contentType: string,
		blocks: Array<JDContentBlock>,
		messageId: string,
		depth?: number,
		onPath?: boolean,
	): string;
	appendTurn(run: Array<Message>, depth: number, onPath: boolean): string;
	appendTurnDiagnostic(
		nodes: Array<Message | [string, number]>,
		err: unknown,
	): void;
	appendTurnRobust(run: Array<Message>, depth: number, onPath: boolean): void;
	splitTrailingSynthetics(run: Array<Message>): {
		proper: Array<Message>;
		trailing: Array<Message>;
	} | null;
	appendNeutralBox(node: Message, depth: number, onPath: boolean): void;
	markFallbackMessages(startCount: number, err: unknown): void;
	plainTextBlocks(blocks: Array<JDContentBlock>): string;
	appendNotice(node: Message, depth: number): string;
	appendError(text: string): void;
	showError(
		messageId: string,
		text: string,
		branchFn?: (() => void) | null,
	): void;
	hideError(messageId: string): void;
	clearMessages(): void;
	clearMessagesExcept(keptIds: Set<string>): void;

	// Tree
	buildTree(): void;
	renderTree(): void;
	renderNavigation(
		oldPath: Array<[string, number]>,
		newPath: Array<[string, number]>,
	): void;
	isKeepableRun(runNodes: Array<Message>): boolean;
	extendToLeaf(path: Array<[string, number]>): Array<[string, number]>;
	resolveRunAnchor(head: Message): {
		anchor: Message;
		topmost: Message;
	};

	// Branching
	setConversationId(id: string): void;
	branchMessage(messageId: string): Promise<void>;
	forkConversation(messageId: string): Promise<void>;
	navigateBranch(messageId: string, direction: number): void;
	cancelViewFlush(): void;

	// JD namespace
	JD: JDNamespace;

	// Utils
	extractErrorMessage(response: Response): Promise<string>;
}
