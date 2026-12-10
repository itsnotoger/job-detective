/** Fixed at creation. An 'insight' conversation is a regular chat whose first user message is followed by a synthetic [System notice] marking Insights-page origin. */
type JDConversationKind = "chat" | "insight";

interface JDConversationListItem {
	id: string;
	title: string;
	model_id: string | null;
	kind: JDConversationKind;
	unseen: boolean;
	revision: number;
	/** Server sets this in the same DB transaction as the view-GET snapshot, so the seen-mark and the returned snapshot can never disagree. */
	last_seen_revision: number;
	/** Sidebar sort key (updated_at DESC); viewing a conversation does not bump it, so patches reposition the cached entry in place without a jump. */
	updated_at: string;
}

interface JDMenuItem {
	label: string;
	className?: string;
	onclick: () => void;
}

declare function openJdMenu(anchor: HTMLElement, items: JDMenuItem[]): void;
declare function closeJdMenu(): void;
declare function toggleSidebar(): void;
declare function fetchConversations(): Promise<void>;
declare function renderConversationList(): void;
/** unseen reflects any-message granularity across all branches; viewing one branch does not clear the conversation dot while sibling branches remain unseen. */
declare function patchConversationListEntry(
	convId: string,
	lastSeenRevision: number,
	updatedAt: string,
	unseen: boolean,
): void;
declare function refetchConversationsIfClosed(endedConvId: string): void;
declare function setOnConversationSelected(
	fn: ((convId: string, modelId: string) => void) | null,
): void;

declare interface Window {
	openJdMenu(anchor: HTMLElement, items: JDMenuItem[]): void;
	closeJdMenu(): void;
	toggleSidebar(): void;
	fetchConversations(): Promise<void>;
	renderConversationList(): void;
	patchConversationListEntry(
		convId: string,
		lastSeenRevision: number,
		updatedAt: string,
		unseen: boolean,
	): void;
	refetchConversationsIfClosed(endedConvId: string): void;
	setOnConversationSelected(
		fn: ((convId: string, modelId: string) => void) | null,
	): void;
}
