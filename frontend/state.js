/// <reference path="./global.d.ts" />
// Shared mutable state — single exported object imported by all modules.
// `activePath` is rebuilt in place (clear + refill), never reassigned —
// a held reference stays valid across a rebuild.

const state = {
	models: [],
	activePath: [],
	messageById: {}, // id → {role, content (block array), run_id, variant, parent_id}
	childrenByParent: new Map(), // parent_id → [message objects]
	// Dense branch_viewed_child_variant map: every node with ≥1 child → the
	// viewed child's variant (including =1 entries); leaves carry no entry.
	// Wholesale-replaced from the authoritative GET after load and every edit op.
	bvcv: {},
	// The message ids the LAST view call just marked seen (the detail GET's /
	// navigation PUT's `just_seen`, in path order). The just-revealed run
	// border renders from this via `justSeenCardIds`; lasts for the current
	// view only (re-derives on re-render; cleared on navigation and reset).
	justSeenNodeIds: [],
	// Stale-child tracking (per-view session state, NOT synced to the backend):
	// edited non-leaf user message id → the max variant among its children at
	// edit time. Children at or below that variant are stale (written to the
	// old text); later Branch variants (higher) are fresh. Cleared on any
	// conversation (re)fetch — showConversation / createNewConversation.
	staleChildren: {},
	sidebarVisible: { value: true },
	// Per-conversation GENERATION in-flight set: convId → true while a
	// generation (send / continue / branch) for that conversation is running.
	// Fork is a pure write op (the backend never registers a generation for
	// it) — it sets inflightOps only. Generations belong to conversations,
	// not the viewport, so two conversations can generate in parallel. Gate
	// sites check the CURRENT conversation (the #current-conversation-id
	// input); set/clear sites key on the conversation CAPTURED at the op's
	// start. SOLE deleter: the OWNING op's finally (the terminal never deletes
	// it; a reload-resume terminal never set the bit). Non-generation ops
	// (edit / delete / fork) set inflightOps only.
	inflightGenerations: {},
	// Per-conversation write-OP in-flight set: convId → true while ANY write
	// op (send / continue / branch / fork / edit / delete) for that
	// conversation is running. Pure concurrency control — the per-op guards +
	// the Send-button disable read it; nothing generation-shaped reads it (the
	// ellipsis gate, the Send→Stop morph, and the stream-ownership checks read
	// inflightGenerations).
	inflightOps: {},
	// The SERVER's per-conversation active-generation set: convId → true,
	// sourced from the `GET /generations` status poll. Unlike
	// inflightGenerations (this session's generation ops) it SURVIVES A
	// RELOAD — a generation outlives a client disconnect. OR-ed with
	// inflightGenerations where they meet (isConversationGenerating) so a
	// spinner is immediate on send AND survives a reload. Owners: the poll's
	// wholesale replace (no merge), the terminal's AUTHORITATIVE delete (the
	// stream's terminal line IS the end signal), and the sync seed (a
	// syncConversation seeds it from its OWN response's
	// active_generation_seq, before its render — no open-flash). Op finallys
	// NEVER delete it.
	activeGenerations: {},
	// The in-progress generation's RUN IDENTITY: convId → the generating
	// run's runId — the gate's discriminator (reapplyInProgressEllipsis asks
	// WHICH run is generating, not just whether the conversation is). Set at
	// the op's ADOPTION — branch: adoptBranchNode (the provisional node
	// carries the run id); chat / continue: the first relayed row carrying a
	// run id (the head at promotion — chat has no provisional node; continue
	// with a known run id sets it at op start) — and re-seeded by the
	// attach-replay after a reload (the ring's message / node-carrying status
	// lines). The runId is stable across promotion (the backend reuses the
	// node id at persist_head). Sole reader: reapplyInProgressEllipsis.
	// Deleters: the generation terminal (onGenerationTerminal — the
	// reload-resume path) and the owning op's finally (the in-session path);
	// the poll never touches it.
	activeGenerationRun: {},
	// The in-progress generation's ANCHOR NODE ID: convId to the node id the
	// ellipsis gate's identity check compares against (reapplyInProgressEllipsis,
	// the !record path: the visible tail's id MUST equal this anchor, or no
	// ellipsis). Sourced from the `GET /generations` poll's anchor_node, the
	// ONLY source (the sync endpoint does not carry it). Wholesale-replaced by
	// the poll (a conversation that drops off the poll loses its anchor on the
	// same pass), like activeGenerations. A missing anchor means no ellipsis
	// (strict identity, no shape fallback).
	activeGenerationAnchor: {},
	activeStream: /** @type {JDActiveStream | null} */ (null),
	// U11 (live-only, in-memory, NO persistence): convId → { text: the raw
	// error text, viewed: the sidebar "viewed" flag (unseen-dot semantics —
	// the sidebar error status is shown only while the conversation is not
	// yet viewed; an error arriving while the conversation is the open one
	// is viewed immediately, and opening it marks it viewed) }. The unguarded
	// showRunFailure sites record here instead of dropping a bubble into the
	// wrong conversation. The sidebar row shows an error status (precedence
	// spinner > error > dot > empty) with the raw text as a tooltip while
	// !viewed; opening the conversation re-renders the bubble via
	// rerenderRunFailure, marks viewed, and KEEPS the record. The record is
	// deleted by the next edit operation in that conversation
	// (send/continue/branch/fork) and by a sibling switch (navigateBranch).
	// Gone on reload.
	conversationErrors: /** @type {Record<string, JDConversationError>} */ ({}),
	// The conversation the in-flight guard bubble refers to — at most one
	// such bubble exists; null when none is shown. The bubble's lifetime is
	// the OPS BIT's: cleared where the ops bit is deleted — every op finally
	// (clearInflightGuard).
	guardBubbleFor: null,
	isFetchingConversation: { value: false },
	// Per-view request lifecycle slots. Each holds the in-flight or completed
	// result of its view's backend request so a view switch never loses state:
	// a completed result stays, a pending request keeps spinning, and the
	// request itself is NEVER cancelled on switch (the promise resolves and
	// updates the slot; the view re-renders from it on show).
	dataExplorer: /** @type {JDDataExplorerState} */ ({
		status: "idle",
		rows: [],
		truncated: false,
		error: "",
		query: "",
	}),
	// Applications view. `items` is also the shared job cache for the
	// conversation header's member chips.
	applications: /** @type {JDApplicationsState} */ ({
		listStatus: "idle",
		items: [],
		listError: "",
		createFormOpen: false,
		createError: "",
		selectedId: null,
		expandedId: null,
		detailStatus: "idle",
		detail: null,
		detailError: "",
		editing: false,
		editError: "",
		editEntry: "detail",
		linkedConvsStatus: "idle",
		linkedConvs: [],
		linkedConvsError: "",
		notice: "",
	}),
	// User background page: the editor's clean baseline + dirty flag, the
	// DB-backed derive/re-derive draft flow, the saved content's provenance,
	// the in-flight save flag, and the applied flag + model (session-local —
	// dies on a page reload).
	background: /** @type {JDBackgroundState} */ ({
		loadedValue: "",
		dirty: false,
		deriveStatus: "idle",
		deriveError: "",
		draft: null,
		derivedFromModel: null,
		derivedAt: null,
		saving: false,
		applied: false,
		appliedModel: null,
	}),
	// Calibration questions subpage: the global Q&A library, an in-view pane
	// of the user background page (no sidebar entry).
	calibrationQuestions: /** @type {JDQuestionsState} */ ({
		visible: false,
		questionsStatus: "idle",
		questions: [],
		questionsError: "",
		addError: "",
		editingId: null,
		editError: "",
		deleteError: "",
		notice: "",
	}),
	currentConversationApplicationIds: [],
	// The conversation LIST (GET /conversations), held in shared state so the
	// sidebar renders from it and the Insights view filters it client-side on
	// kind. Replaced wholesale on every fetchConversations.
	conversations: [],
	// The kind to tag the NEXT created conversation with: set by the Insights
	// launcher ('insight'), consumed (cleared) by the creation POST in
	// sendMessage. Absent → the backend defaults to 'chat'.
	pendingConversationKind: undefined,
	toolBags: [],
	// The globally enabled tool NAMES, managed by the top-bar bag toggle.
	// Initialized to ALL tools on load (default-on). Sent dense-in as `tools`
	// on every POST /; an empty set offers the model no tools.
	enabledTools: [],
	// Whether the model may GENERATE reasoning on the next turn, managed by
	// the top-bar toggle. Sent dense-in as `generate_reasoning` on POST / and
	// branch bodies. Controls generation only — reasoning blocks are persisted
	// and re-fed regardless of this flag.
	generateReasoning: true,
	// The prompt-cache marker TTL setting, managed by the top-bar select.
	// Sent dense-in as `cache_ttl` on POST /, branch, continue, and derive bodies.
	// "off" emits no cache markers (OpenAI: explicit mode with zero breakpoints,
	// suppressing the provider's implicit cache); "short" is the provider default;
	// "long" extends it (Anthropic 1 h, OpenAI 12 h per-breakpoint). Affects cache
	// markers only.
	cacheTtl: /** @type {JDCacheTtl} */ ("short"),
	// Developer mode, managed by the top-bar toggle: when true, synthetic
	// staleness notices are rendered fully (preamble + raw @@jd-app marker
	// lines); when false they are hidden.
	developerMode: false,
};

window.state = state;
/** @type {JDNamespace} */
window.JD = { state };
