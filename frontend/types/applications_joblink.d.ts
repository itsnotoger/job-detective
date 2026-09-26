/**
 * applications_joblink.d.ts — conversation ⇄ job linking (applications_joblink.js).
 *
 * The per-job "Chat" action, the conversation header's linked-job member
 * chips, and the soft unlink. Pulled into the program by `global.d.ts` via a
 * triple-slash reference.
 */

// Applications job-link (0044/0045)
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
 * application (pill shape reuses the .branch-badge convention). Each chip's
 * LABEL opens the job's edit page (0086 I2: openApplication) and carries a
 * × affordance that unlinks (unlinkConversationApplication) — two separate
 * affordances. An id missing from the job cache shows the RAW id (no
 * obfuscation) with a title explaining the cache miss. The element stays
 * empty when the id list is empty (no linked jobs).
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

// --- Window augmentation (applications job-link) ---
declare interface Window {
	// Applications job-link (0044/0045)
	chatForApplication(applicationId: string): Promise<void>;
	updateConversationJobDisplay(applicationIds: string[]): Promise<void>;
	unlinkConversationApplication(applicationId: string): Promise<void>;
	getApplicationLabel(applicationId: string): string | null;
}
