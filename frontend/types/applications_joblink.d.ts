/**
 * Per-row "Chat" action: link-at-birth is gone - the model links the job
 * via its tools.
 */

declare const JOB_LINK_DISPLAY_CAP: number;

declare function chatForApplication(applicationId: string): Promise<void>;
/**
 * The chip list is capped to the most recently linked jobs. Linked-app rows
 * carry no link-creation timestamp, so the endpoint's oldest-first order
 * (ca.created_at ASC) is the only recency signal and the header must keep
 * the array tail. The chip LABEL opens the job edit page, a separate ×
 * affordance unlinks; an id missing from the job cache shows the RAW id
 * (cache-miss title); empty when none linked.
 */
declare function updateConversationJobDisplay(
	applicationIds: string[],
): Promise<void>;
/**
 * Soft-unlink a job from the open conversation - a later touch re-links.
 */
declare function unlinkConversationApplication(
	applicationId: string,
): Promise<void>;
/**
 * Look up a job's "Company — Job title" label in the job cache.
 */
declare function getApplicationLabel(applicationId: string): string | null;

declare interface Window {
	JOB_LINK_DISPLAY_CAP: number;
	chatForApplication(applicationId: string): Promise<void>;
	updateConversationJobDisplay(applicationIds: string[]): Promise<void>;
	unlinkConversationApplication(applicationId: string): Promise<void>;
	getApplicationLabel(applicationId: string): string | null;
}
