/**
 * One relay line from the generation stream. Every line except the `lagged`
 * control line is seq'd and published into a replay ring, which a re-attach
 * is replayed from before continuing live. The type-less FINAL line (the full
 * response JSON verbatim) is the completion marker — absence of `type` is
 * terminal.
 */
interface JDGenerationStreamLine {
	/** Absent on the final line — that absence is the completion marker. */
	type?: "message" | "error" | "stopped" | "lagged" | "status";
	/** Watermark seq; absent on the `lagged` line. */
	seq?: number;
	message?: JDWireMessage;
	error?: string;
	/**
	 * The failing run's conversation id (on `error` lines) — for a NEW chat
	 * this is the only place the backend-minted id reaches the client (the
	 * success final line never arrives), so the caller keys its U11 record
	 * off it. Absent on lines from backends that predate the field.
	 */
	conversation_id?: string;
	/** An upper bound on the trimmed lines (not an exact count). */
	missed?: number;
	/** The provider-activity stage; never terminal. */
	stage?: string;
	/**
	 * The BRANCH run's provisional node (the full run-start placeholder row),
	 * carried on the FIRST status line of a branch generation (not all status
	 * lines) for id-adoption — the client-side node mint is retired. Absent
	 * on non-branch runs and once consumed.
	 */
	node?: JDWireMessage;
}

interface JDGenerationsList {
	generations: Array<{ conversation_id: string; seq: number }>;
}

interface JDActiveStream {
	conversationId: string;
	controller: AbortController;
}

declare function discoverActiveGenerations(): Promise<void>;
/**
 * Start the generations poll loop (generations.js): a setInterval of poll
 * ticks, idempotent (a second call is a no-op — the timer-handle guard).
 * Each tick is serialized by the in-flight guard: a tick that fires while
 * the previous poll is still running skips (no overlapping polls).
 */
declare function pollGenerations(): void;
/**
 * One poll tick of the generation discovery loop (generations.js): fetch
 * GET /generations, diff the active set against the previous tick, and —
 * when it changed — refresh the conversation list. Failure modes are
 * recorded per the failure-streak logging contract (recordRequestFailure /
 * recordRequestSuccess).
 */
declare function pollOnce(): Promise<void>;
/**
 * Attach to an in-flight generation's relay stream. The caller has already
 * synced — `watermark` is that sync's `active_generation_seq`
 * (every unit with `seq <= watermark` is in the snapshot). Applies a line only
 * if `seq > watermark` AND its id is unknown (id-dedup); a `lagged` line
 * re-syncs and continues on the same receiver (never re-attach); terminal /
 * stream-close reconciles via a final sync; a 409 (ended before attach) is a
 * state — re-sync the open conversation.
 * @param conversationId the in-flight conversation
 * @param watermark the sync's `active_generation_seq` (0 when null)
 */
declare function attachStream(
	conversationId: string,
	watermark: number,
): Promise<void>;
declare function stopGeneration(conversationId: string): Promise<void>;
declare function detachActiveStream(): void;
declare function openConversationId(): string | null;
/**
 * True iff the given conversation is the one currently open in the view.
 * Used by U11's appendConversationError to decide whether the red bubble is
 * rendered now (open) as well as recorded, and by U11's
 * recordConversationError / clearConversationError (the `viewed` flag of the
 * record, and the live-DOM removal of the rendered error bubble).
 * @param conversationId
 */
declare function isOpenConv(conversationId: string): boolean;
/**
 * Server active set OR session generation-ops bit. The single source of truth
 * for the four UI consumers: the spinner, the Send→Stop morph, the stop
 * button, and the in-progress ellipsis.
 */
declare function isConversationGenerating(conversationId: string): boolean;
declare function isOpenConversationGenerating(): boolean;
/** Records the run id; first-learned wins. */
declare function setActiveGenerationRun(
	conversationId: string,
	runId: string,
): void;

declare interface Window {
	discoverActiveGenerations(): Promise<void>;
	pollOnce(): Promise<void>;
	pollGenerations(): void;
	attachStream(conversationId: string, watermark: number): Promise<void>;
	stopGeneration(conversationId: string): Promise<void>;
	detachActiveStream(): void;
	openConversationId(): string | null;
	isOpenConv(conversationId: string): boolean;
	isConversationGenerating(conversationId: string): boolean;
	isOpenConversationGenerating(): boolean;
	setActiveGenerationRun(conversationId: string, runId: string): void;
}
