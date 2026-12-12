/// <reference path="./global.d.ts" />
const state = {
	models: [],
	activePath: [],
	messageById: {}, // id → {role, content (block array), run_id, variant, parent_id}
	childrenByParent: new Map(), // parent_id → [message objects]
	bvcv: {},
	justSeenNodeIds: [],
	staleChildren: {},
	sidebarVisible: { value: true },
	// Generation-cluster ownership (canonical):
	// - inflightGenerations (this session's generation ops): two deleters - the
	//   owning op's finally, and stopGeneration's eager delete (stop clears the
	//   session bits the owning op's finally would clear on stream termination;
	//   the op's finally re-deletes are no-ops). Gate sites check the CURRENT
	//   conv; set/clear key on the CAPTURED conv. Fork is a pure write op -
	//   sets inflightOps only.
	// - activeGenerations (the server's set, from the `GET /generations` poll;
	//   survives reload): the poll wholesale-replaces it, the stream's terminal
	//   line is its AUTHORITATIVE delete, a syncConversation seeds it from its
	//   OWN response (no open-flash); op finallys NEVER delete it.
	// - activeGenerationRun (the ellipsis gate's run discriminator): set at the
	//   op's ADOPTION (branch: the provisional node's run id; chat/continue: the
	//   first relayed row carrying one), re-seeded by attach-replay after reload;
	//   the poll never touches it; the runId is stable across promotion (the
	//   backend reuses the node id at persist_head).
	// - inflightOps: pure concurrency control (per-op guards + Send-button
	//   disable read it); nothing generation-shaped reads it.
	inflightGenerations: {}, // per-conversation generation-in-flight (send/continue/branch)
	inflightOps: {}, // per-conversation write-op in-flight set (any write op)
	activeGenerations: {}, // the SERVER's per-conversation active-generation set
	activeGenerationRun: {}, // convId → the generating run's runId
	activeGenerationAnchor: {}, // convId → the poll's anchor_node; strict identity check at the ellipsis gate (tree.js)
	activeStream: /** @type {JDActiveStream | null} */ (null),
	// convId → { text, viewed }. Errors for non-open conversations are recorded,
	// not dropped; opening marks viewed and KEEPS the record. Sidebar precedence:
	// spinner > error > dot > empty. Deleted by the next edit op / sibling switch
	// (error-guard tests enforce).
	conversationErrors: /** @type {Record<string, JDConversationError>} */ ({}),
	guardBubbleFor: null,
	isFetchingConversation: { value: false },
	dataExplorer: /** @type {JDDataExplorerState} */ ({
		status: "idle",
		rows: [],
		truncated: false,
		error: "",
		query: "",
	}),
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
	conversations: [],
	pendingConversationKind: undefined,
	toolBags: [],
	enabledTools: [],
	// Whether the model may GENERATE reasoning on the next turn, managed by the
	// top-bar toggle. Sent dense-in as `generate_reasoning` on POST /, branch,
	// continue, and derive bodies. Controls generation only - reasoning blocks
	// are persisted and re-fed regardless of this flag.
	generateReasoning: true,
	// The prompt-cache marker TTL setting (top-bar select), sent dense-in as
	// `cache_ttl` on POST /, branch, continue, and derive. TTL constants and the
	// None→Short default parse: backend/src/llm/cache.rs.
	cacheTtl: /** @type {JDCacheTtl} */ ("short"),
	developerMode: false,
};

window.state = state;
/** @type {JDNamespace} */
window.JD = { state };
