declare const messagesDiv: HTMLDivElement;
declare function plainTextBlocks(blocks: Array<JDContentBlock>): string;
declare function clearMessages(): void;
declare function clearMessagesExcept(keptIds: Set<string>): void;
declare function appendInProgressEllipsis(): void;
declare function removeInProgressEllipsis(): void;
declare function refreshCardActionChrome(): void;
declare function buildActivityEntry(
	block: JDContentBlock,
	nodeId: string,
	toolName: string | undefined,
): HTMLDetailsElement;
declare function buildReasoningEntry(block: JDContentBlock): HTMLDetailsElement;
declare function appendCardBody(
	cardEl: HTMLElement,
	body: Array<Message>,
	mapNodes: Array<Message>,
): void;
// Declared var (not function): the DOM test harness reassigns it with a capture-spy (render_cards_dom_test.js); declare function globals aren't assignable (TS2630).
declare var attachMessageChrome: (
	messageEl: HTMLElement,
	role: JDRole,
	messageId: string,
	options?: {
		hideEdit?: boolean;
		hideFork?: boolean;
		hideDelete?: boolean;
		hideContinue?: boolean;
		showContinue?: boolean;
		showSiblings?: boolean;
		showBranch?: boolean;
	},
) => void;

declare interface Window {
	plainTextBlocks(blocks: Array<JDContentBlock>): string;
	clearMessages(): void;
	clearMessagesExcept(keptIds: Set<string>): void;
	appendInProgressEllipsis(): void;
	removeInProgressEllipsis(): void;
	refreshCardActionChrome(): void;
}
