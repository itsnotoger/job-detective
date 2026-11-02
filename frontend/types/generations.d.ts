/**
 * generations.d.ts — generation lifecycle (generations.js).
 *
 * Plan 0111 Inc 4 (D5/D6/D7): the server-driven per-conversation generation
 * status — the sidebar status poll (`GET /generations`), the view-attached
 * relay stream (`GET /conversations/:id/stream`), and the explicit stop
 * (`POST /conversations/:id/stop`). Pulled into the program by `global.d.ts`
 * via a triple-slash reference.
 */

/**
 * One relay line from the generation stream (plan 0111 Inc 4, D7). Every line
 * EXCEPT the `lagged` control line carries a `seq` (the registry seq, stamped
 * by the backend's `publish`) — including the `status` line (plan 0114 Inc 1,
 * D2): it is seq'd, enters the replay ring, and advances the watermark, so it
 * is replayed on re-attach. The type-less FINAL line (the full response JSON
 * verbatim — absence of `type` is the completion marker) is the terminal. A
 * flat (all-optional) shape: the consumer guards each access.
 */
interface JDGenerationStreamLine {
	/**
	 * The line kind. Present on message / error / stopped / lagged / status;
	 * ABSENT on the final line (the completion marker).
	 */
	type?: "message" | "error" | "stopped" | "lagged" | "status";
	/** The registry seq (watermark). Absent on the `lagged` line. */
	seq?: number;
	/** `type === "message"`: the committed run node (the full persisted row). */
	message?: JDWireMessage;
	/** `type === "error"`: the raw error detail (surfaced, never swallowed). */
	error?: string;
	/** `type === "lagged"`: an upper bound on the trimmed (missed) lines. */
	missed?: number;
	/**
	 * `type === "status"`: the provider-activity stage (plan 0114 Inc 1,
	 * D2/D4). A Stream-2 (status/progress) line — Stream 1 is content
	 * (`message`). NEVER terminal: the run continues after it. Inc 1 emits
	 * only `"started"` (the dispatch is in flight / started — the provider is
	 * actually working); the recurring ticker is Inc 2+.
	 */
	stage?: string;
	/**
	 * `type === "status"` (plan 0123 Inc 4, Option B): the BRANCH run's
	 * provisional node — the full run-start placeholder row (id, provisional
	 * flag, variant, …), carried on the FIRST status line of a branch
	 * generation so the frontend can adopt it by id (the client-side mint is
	 * retired). Absent on status lines of non-branch runs (chat, continue)
	 * and on the status line of a branch run once consumed.
	 */
	node?: JDWireMessage;
}

/**
 * `GET /generations` response (plan 0111 Inc 4, D6/D7): the active
 * conversation ids with their current `seq` (the registry watermark). Empty
 * when idle. The sidebar's coarse status poll — CONTENT never flows over it.
 */
interface JDGenerationsList {
	generations: Array<{ conversation_id: string; seq: number }>;
}

/**
 * The single view-attached relay stream slot (plan 0111 Inc 4, D7). It
 * FOLLOWS THE VIEWPORT: set on attach (opening an in-flight conversation),
 * dropped on navigation away (detachActiveStream) and on terminal (the
 * generation ended). `controller.abort()` releases the reader (no dangling
 * readers); the generation continues server-side (D6).
 */
interface JDActiveStream {
	/** The conversation the stream is attached to. */
	conversationId: string;
	/** Aborting it drops the stream (navigation / a fresh attach). */
	controller: AbortController;
}

// Generation lifecycle (generations.js)
/**
 * Boot discovery (plan 0111 Inc 4): the first `GET /generations` (spinners for
 * every active conversation) + the start of the continuous status poll. If a
 * conversation is open AND active, attach its stream (no-op at a cold boot).
 */
declare function discoverActiveGenerations(): Promise<void>;
/**
 * Attach to an in-flight generation's relay stream (plan 0111 Inc 4, D7). The
 * caller has already synced — `watermark` is that sync's `active_generation_seq`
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
/**
 * Explicitly stop a conversation's generation (plan 0111 Inc 4, D5) — the
 * morphed Send button (open) and the sidebar per-row stop (non-open active)
 * both call this. A 409 (no active generation) is a client-side race —
 * surfaced, and the view re-synced.
 * @param conversationId the conversation to stop
 */
declare function stopGeneration(conversationId: string): Promise<void>;
/**
 * Drop the current view-attached stream (plan 0111 Inc 4, D7): navigation
 * away. Aborting releases the reader (no dangling readers); the generation
 * continues server-side (D6).
 */
declare function detachActiveStream(): void;
/**
 * The id of the currently open conversation (the #current-conversation-id
 * input), or null when none / the input is absent.
 */
declare function openConversationId(): string | null;
/**
 * True iff the conversation has a GENERATION in flight (plan 0111 Inc 4; plan
 * 0126 narrowed the session disjunct to generation-starting ops) — the
 * SERVER's active set (survives reloads) OR this session's generation-ops bit
 * (immediate on send / continue / branch / fork). The single source for the
 * per-row spinner, the Send→Stop morph, the sidebar stop button, and the
 * in-pane ellipsis gate.
 * @param conversationId
 */
declare function isConversationGenerating(conversationId: string): boolean;
/**
 * True iff the OPEN conversation has a generation in flight (drives the
 * Send→Stop morph).
 */
declare function isOpenConversationGenerating(): boolean;
/**
 * Plan 0131 (DD1): record the in-progress generation's run identity (the
 * runId the ellipsis gate discriminates on). First-learned wins: once set it
 * stays for the generation's life (the runId is stable across promotion).
 * Setters: the op's adoption sites (branch: adoptBranchNode; chat / continue:
 * the first relayed row carrying a run id) and the attach-replay
 * (reload-resume re-seed). Deleters: the generation terminal and the owning
 * op's finally (disjoint paths); the poll never touches it.
 * @param conversationId
 * @param runId
 */
declare function setActiveGenerationRun(
	conversationId: string,
	runId: string,
): void;

// --- Window augmentation (generations) ---
declare interface Window {
	discoverActiveGenerations(): Promise<void>;
	attachStream(conversationId: string, watermark: number): Promise<void>;
	stopGeneration(conversationId: string): Promise<void>;
	detachActiveStream(): void;
	openConversationId(): string | null;
	isConversationGenerating(conversationId: string): boolean;
	isOpenConversationGenerating(): boolean;
	setActiveGenerationRun(conversationId: string, runId: string): void;
}
