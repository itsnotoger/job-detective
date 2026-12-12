/** translations.d.ts - frontend-owned copy (translations.js). */

declare const VIOLATION_COPY: {
	invariant: JDViolationCopy;
	misplaced_notice: JDViolationCopy;
	notice_leaf: JDViolationCopy;
};
declare function violationSnippet(nodeId: string): string;

declare interface Window {
	VIOLATION_COPY: {
		invariant: JDViolationCopy;
		misplaced_notice: JDViolationCopy;
		notice_leaf: JDViolationCopy;
	};
	violationSnippet(nodeId: string): string;
}
