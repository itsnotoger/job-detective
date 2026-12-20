interface JDModel {
	id: string;
	name: string;
}

interface JDTool {
	name: string;
	description: string;
	input_schema: Record<string, unknown>;
	await_user_input: boolean;
	records_calibration: boolean;
}

interface JDToolBag {
	name: string;
	description: string;
	/** Absent in test stubs; treat as false. */
	default_off?: boolean;
	tools: Array<JDTool>;
}

interface JDConfig {
	port: number;
	requestTimeout: number;
}

/**
 * Result of the one-time health ping of GET / (plan 0159). On failure the
 * raw detail (method + URL + provider error) travels with it: the project
 * policy is no obfuscation, and the connection gate shows it verbatim.
 */
type JDConnectivityResult =
	| { ok: true; provider: string }
	| { ok: false; detail: string };

type JDProviderProbeResult = { ok: true } | { ok: false; detail: string };

type JDViewStatus = "idle" | "pending" | "done" | "error";

type JDCacheTtl = "off" | "short" | "long";

interface JDConversationError {
	text: string;
	viewed: boolean;
}

interface JDState {
	models: Array<JDModel>;
	activePath: Array<[string, number]>;
	messageById: Record<string, JDMessage>;
	childrenByParent: Map<string, Array<JDMessage>>;
	bvcv: JDBvcv;
	justSeenNodeIds: string[];
	staleChildren: Record<string, number>;
	sidebarVisible: { value: boolean };
	inflightGenerations: Record<string, true>;
	inflightOps: Record<string, true>;
	activeGenerations: Record<string, boolean>;
	activeGenerationRun: Record<string, { runId: string }>;
	activeGenerationAnchor: Record<string, string>;
	activeStream: JDActiveStream | null;
	conversationErrors: Record<string, JDConversationError>;
	guardBubbleFor: string | null;
	isFetchingConversation: { value: boolean };
	dataExplorer: JDDataExplorerState;
	applications: JDApplicationsState;
	background: JDBackgroundState;
	calibrationQuestions: JDQuestionsState;
	currentConversationApplicationIds: string[];
	conversations: Array<JDConversationListItem>;
	pendingConversationKind?: JDConversationKind;
	toolBags: Array<JDToolBag>;
	enabledTools: Array<string>;
	generateReasoning: boolean;
	cacheTtl: JDCacheTtl;
	developerMode: boolean;
}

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
			signature: string | null;
	  };

type JDRole = "user" | "assistant" | "tool_use" | "tool_result" | "synthetic";

interface JDMessage {
	id: string;
	role: JDRole;
	content: JDContentBlock[];
	run_id: string | null;
	stop_reason: string | null;
	variant: number;
	parent_id: string | null;
	/**
	 * What: `true` while this node is an in-flight branch generation's
	 * run-start placeholder (see the glossary for the promotion lifecycle).
	 * Chrome rule: the variant switcher (◀/▶) and Delete stay; edit/fork/
	 * continue/branch and the stale indicator hide.
	 * Whys: Delete stays as the escape hatch (branching from a provisional
	 * node 400s and would leave an orphan, a permanently-flagged empty node,
	 * that only Delete clears); the stale indicator hides because a
	 * provisional node is always the max variant at its branch point (never
	 * stale).
	 */
	provisional: boolean;
	unseen: boolean;
}

/** The dense bvcv map; full contract: backend/src/handlers/bvcv.rs module doc. */
interface JDBvcv {
	[messageId: string]: number;
}

type State = JDState;
type Message = JDMessage;
type Model = JDModel;
type Tool = JDTool;

interface JDNamespace {
	state: JDState;
}

declare const JD: JDNamespace;

declare const KIND_FORCED_BAGS: Partial<
	Record<JDConversationKind, ReadonlyArray<string>>
>;
declare function viewedConversationKind(): JDConversationKind | undefined;
declare function forcedBagsForViewedKind(): ReadonlyArray<string>;
declare function effectiveEnabledTools(): Array<string>;

declare interface Window {
	state: JDState;
	JD: JDNamespace;
	KIND_FORCED_BAGS: Partial<Record<JDConversationKind, ReadonlyArray<string>>>;
	viewedConversationKind(): JDConversationKind | undefined;
	forcedBagsForViewedKind(): ReadonlyArray<string>;
	effectiveEnabledTools(): Array<string>;
}
