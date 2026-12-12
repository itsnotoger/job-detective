/** insights.d.ts - insights + data explorer (insights.js). */

interface JDDataExplorerState {
	status: JDViewStatus;
	rows: Array<Record<string, unknown>>;
	truncated: boolean;
	error: string;
	query: string;
}

interface JDQueryRequest {
	query: string;
}

interface JDQueryResponse {
	data: Array<Record<string, unknown>>;
	truncated: boolean;
}

declare function renderInsightsView(): void;
declare function createInsightConversation(): void;
/**
 * @param question - the example question to prefill.
 */
declare function createInsightConversationWithExample(question: string): void;
declare function renderDataExplorerView(): void;
declare function handleDataExplorerRun(): Promise<void>;

declare interface Window {
	renderInsightsView(): void;
	createInsightConversation(): void;
	createInsightConversationWithExample(question: string): void;
	renderDataExplorerView(): void;
	handleDataExplorerRun(): Promise<void>;
}
