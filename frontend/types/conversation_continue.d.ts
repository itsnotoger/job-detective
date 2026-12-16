declare function pendingToolUses(leaf: Message): Array<{
	id: string;
	name: string;
}>;
declare function isContinuationTool(name: string): boolean;
declare function pendingAskCalibration(leaf: Message): {
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
} | null;
declare function pendingAskCalibrations(leaf: Message): Array<{
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
}>;
declare function isTruncatedALeaf(message: Message): boolean;
declare function isTruncatedStopReason(stopReason: string | null): boolean;
declare function continueLeafForNode(nodeId: string): {
	runId: string | null;
} | null;
/**
 * @param preAnswers pre-answers for the pending calibration asks; `"[skipped]"`
 *   is the literal wire value used when the user skips a question (produced by
 *   frontend/multi_input_bar.js).
 */
declare function continueRun(
	nodeId: string,
	preAnswers?: Array<JDContinuationAnswer>,
): Promise<boolean>;

declare interface Window {
	pendingToolUses(leaf: Message): Array<{ id: string; name: string }>;
	isContinuationTool(name: string): boolean;
	pendingAskCalibration(leaf: Message): {
		id: string;
		question: string;
		choices: string[];
		preamble: string;
		tab_name: string;
	} | null;
	pendingAskCalibrations(leaf: Message): Array<{
		id: string;
		question: string;
		choices: string[];
		preamble: string;
		tab_name: string;
	}>;
	isTruncatedStopReason(stopReason: string | null): boolean;
	isTruncatedALeaf(message: Message): boolean;
	continueLeafForNode(nodeId: string): { runId: string | null } | null;
	continueRun(
		nodeId: string,
		preAnswers?: Array<JDContinuationAnswer>,
	): Promise<boolean>;
}
