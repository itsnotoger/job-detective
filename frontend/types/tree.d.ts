declare function buildTree(): void;
declare function renderTree(): void;
declare function renderNavigation(
	oldPath: Array<[string, number]>,
	newPath: Array<[string, number]>,
): void;
declare function isKeepableRun(runNodes: Array<Message>): boolean;

declare function extendToLeaf(
	path: Array<[string, number]>,
): Array<[string, number]>;
declare function reapplyInProgressEllipsis(): void;
declare function subtreeHasUnseen(nodeId: string): boolean;
declare function justSeenCardIds(): Set<string>;
declare function applyJustSeenBorders(): void;
declare function resolveRunAnchor(head: Message): {
	anchor: Message;
	topmost: Message;
};
declare function branchPointOf(anchor: Message, topmost: Message): Message;
declare function variantCarrierOf(head: Message, branchPoint: Message): Message;
declare function resolveRunTarget(messageId: string): string;

declare interface Window {
	buildTree(): void;
	renderTree(): void;
	renderNavigation(
		oldPath: Array<[string, number]>,
		newPath: Array<[string, number]>,
	): void;
	isKeepableRun(runNodes: Array<Message>): boolean;
	extendToLeaf(path: Array<[string, number]>): Array<[string, number]>;
	resolveRunAnchor(head: Message): {
		anchor: Message;
		topmost: Message;
	};
	branchPointOf(anchor: Message, topmost: Message): Message;
	variantCarrierOf(head: Message, branchPoint: Message): Message;
	resolveRunTarget(messageId: string): string;
	reapplyInProgressEllipsis(): void;
	subtreeHasUnseen(nodeId: string): boolean;
	applyJustSeenBorders(): void;
}
