/// <reference path="./global.d.ts" />
// Shared mutable state — single exported object imported by all modules.
// Invariant: no module holds a persistent reference to `activePath` across mutations;
// it is always reassigned. `childrenByParent` is stale after `messageById` mutation
// until `buildTree()` is called.

const state = {
	models: [],
	activePath: [], // root → leaf walk through the message tree, as [id, variant] pairs
	messageById: {}, // id → {role, content (block array), content_type, run_id, variant, parent_id}
	childrenByParent: new Map(), // parent_id → [message objects sorted by variant]
	// Dense branch_viewed_child_variant map: every node with ≥1 child → the
	// viewed child's variant (including =1 entries); leaves carry no entry.
	// Wholesale-replaced from the authoritative GET after load and every edit op.
	bvcv: {},
	// Plan 0124 Inc 2 (S3): the message ids the LAST view call just marked
	// seen (the detail GET's / navigation PUT's `just_seen`, in path order).
	// The just-revealed run border renders from this; lasts for the current
	// view only (re-derives on re-render; cleared on navigation and reset).
	justSeenNodeIds: [],
	// Stale-child tracking (per-view session state, NOT synced to the backend):
	// edited non-leaf user message id → the max variant among its children at
	// edit time. Children at or below that variant are stale (written to the
	// old text); later Branch variants (higher) are fresh. Cleared on any
	// conversation (re)fetch — showConversation / createNewConversation.
	staleChildren: {},
	sidebarVisible: { value: true },
	// Per-conversation GENERATION in-flight set (plan 0111 D2, NARROWED by
	// plan 0126 to generation-starting ops, FORK REMOVED by plan 0113 R6):
	// convId → true while a generation (send / continue / branch) for that
	// conversation is running. Fork is a pure write op (the backend never
	// registers a generation for it) — it sets inflightOps only. Replaces the
	// old global `isSending` — generations belong to conversations, not the
	// viewport, so two conversations can generate in parallel. Gate sites
	// check the CURRENT conversation (the #current-conversation-id input);
	// set/clear sites key on the conversation CAPTURED at the op's start.
	// SOLE deleter: the OWNING op's finally (plan 0113 R1 — the terminal no
	// longer deletes it; a reload-resume terminal never set the bit).
	// Non-generation ops (edit / delete / fork) set inflightOps only.
	inflightGenerations: {},
	// Per-conversation write-OP in-flight set (plan 0126, split from
	// inflightGenerations): convId → true while ANY write op (send / continue
	// / branch / fork / edit / delete) for that conversation is running. Pure
	// concurrency control — the per-op guards + the Send-button disable read
	// it; nothing generation-shaped reads it (the ellipsis gate, the
	// Send→Stop morph, and the stream-ownership checks read
	// inflightGenerations).
	inflightOps: {},
	// The SERVER's per-conversation active-generation set (plan 0111 Inc 4,
	// D6/D7): convId → true, sourced from the `GET /generations` status poll.
	// Unlike inflightGenerations (this session's generation ops) it SURVIVES A
	// RELOAD — a
	// generation outlives a client disconnect. OR-ed with inflightGenerations
	// where they meet (isConversationGenerating) so a spinner is immediate on
	// send AND survives a reload. Owners (plan 0113 R1/R7): the poll's
	// wholesale replace (no merge), the terminal's AUTHORITATIVE delete (the
	// stream's terminal line IS the end signal), and the sync seed (a
	// syncConversation seeds it from its OWN response's
	// active_generation_seq, before its render — no open-flash). Op finallys
	// NEVER delete it.
	activeGenerations: {},
	// The in-progress generation's RUN IDENTITY (plan 0131 DD1): convId → the
	// generating run's runId — the gate's discriminator
	// (reapplyInProgressEllipsis asks WHICH run is generating, not just
	// whether the conversation is). Set at the op's ADOPTION — branch:
	// adoptBranchNode (the provisional node carries the run id); chat /
	// continue: the first relayed row carrying a run id (the head at
	// promotion — chat has no provisional node; continue with a known run id
	// sets it at op start) — and re-seeded by the attach-replay after a
	// reload (the ring's message / node-carrying status lines). The runId is
	// stable across promotion (the backend reuses the node id at
	// persist_head). Sole reader: reapplyInProgressEllipsis. Deleters (plan
	// 0113 R1 discipline): the generation terminal (onGenerationTerminal —
	// the reload-resume path) and the owning op's finally (the in-session
	// path); the poll never touches it.
	activeGenerationRun: {},
	// The single view-attached relay stream (plan 0111 Inc 4, D7). FOLLOWS THE
	// VIEWPORT: set on attach (opening an in-flight conversation), dropped on
	// navigation away / a fresh attach / a terminal. null when none attached.
	activeStream: /** @type {JDActiveStream | null} */ (null),
	// The conversation the in-flight guard bubble (plan 0111 D3) refers to —
	// at most one such bubble exists; null when none is shown. The bubble's
	// lifetime is the OPS BIT's (plan 0113 R1): cleared where the ops bit is
	// deleted — every op finally (clearInflightGuard).
	guardBubbleFor: null,
	isFetchingConversation: { value: false },
	// Per-view request lifecycle slots (0034). Each holds the in-flight or
	// completed result of its view's backend request so a view switch never
	// loses state: a completed result stays, a pending request keeps spinning,
	// and the request itself is NEVER cancelled on switch (the promise
	// resolves and updates the slot; the view re-renders from it on show).
	dataExplorer: /** @type {JDDataExplorerState} */ ({
		status: "idle",
		rows: [],
		truncated: false,
		error: "",
		query: "",
	}),
	// Applications view (0035). `items` is also the shared job cache for the
	// conversation header's member chips.
	applications: /** @type {JDApplicationsState} */ ({
		listStatus: "idle",
		items: [],
		listError: "",
		creating: false,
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
	// User background page (0042 Inc 6; 0048 inc 2 D8; 0128 Inc 5 D10): the
	// editor's clean baseline + dirty flag, the DB-backed derive/re-derive
	// draft flow, the saved content's provenance, the in-flight save flag,
	// and the applied flag + model (session-local — dies on a page reload).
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
	// Calibration questions subpage (0036; 0048 inc 2 D7/D8): the global Q&A
	// library, an in-view pane of the user background page (no sidebar entry).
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
	// The open conversation's linked job ids (0044 m2m; from the
	// authoritative GET /conversations/:id/applications). Empty: unlinked /
	// none open. M:N — a conversation can link several jobs (the common
	// case is one, linked at creation).
	currentConversationApplicationIds: [],
	// The conversation LIST (GET /conversations), held in shared state so the
	// sidebar renders from it and the Insights view filters it client-side on
	// kind (plan 0046 D4). Replaced wholesale on every fetchConversations.
	conversations: [],
	// The kind to tag the NEXT created conversation with (plan 0046 D3): set by
	// the Insights launcher ('insight'), consumed (cleared) by the creation POST
	// in sendMessage. Absent → the backend defaults to 'chat'.
	pendingConversationKind: undefined,
	// The tool registry (GET /tools) — the bag tree (plan 0047 D2): one entry
	// per bag, tools in-bag in registry order (flattened order
	// deterministic). The top-bar renders one checkbox per bag.
	toolBags: [],
	// The globally enabled tool NAMES (plan 0041 Phase 3), managed by the
	// top-bar bag toggle (plan 0047 D6). Initialized to ALL tools on load
	// (default-on). Sent dense-in as `tools` on every POST /; an empty set
	// offers the model no tools.
	enabledTools: [],
	// Whether the model may GENERATE reasoning on the next turn (plan 0052),
	// managed by the top-bar toggle. Sent dense-in as `generate_reasoning`
	// on POST / and branch bodies. Controls generation only — reasoning
	// blocks are persisted and re-fed regardless of this flag.
	generateReasoning: true,
	// Developer mode (plan 0043), managed by the top-bar toggle: when true,
	// synthetic staleness notices are rendered fully (preamble + raw
	// @@jd-app marker lines); when false they are hidden.
	developerMode: false,
};

window.state = state;
/** @type {JDNamespace} */
window.JD = { state };
