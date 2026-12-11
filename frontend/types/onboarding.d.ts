/**
 * Plan 0152: first-run onboarding landing (frontend only).
 *
 * The landing mounts on the new-chat surface while the user has zero
 * conversations (gate: JD.state.conversations.length === 0, checked once at
 * boot). The two "what can you do" / "get to know you" tags are SEND buttons
 * that fire window.sendOnboardingMessage; the third opens the job-posting
 * sheet overlay, whose valid submit sends through the same path.
 */

/**
 * Result of the pure job-listing validation (start-anchored URL reject per
 * Q8; URLs mid-description are allowed).
 */
declare interface JDListingValidation {
	/** "ok" | "too-short" | "too-long" | "starts-with-url" */
	status: "ok" | "too-short" | "too-long" | "starts-with-url";
	/** whitespace-separated token count of the input */
	words: number;
}

declare function validateListingText(text: string): JDListingValidation;
declare function mountOnboardingLanding(): void;
declare function retireOnboardingLanding(): void;

declare interface Window {
	validateListingText(text: string): JDListingValidation;
	mountOnboardingLanding(): void;
	retireOnboardingLanding(): void;
	sendOnboardingMessage(text: string): Promise<boolean>;
}
