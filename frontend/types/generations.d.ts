interface JDGenerationStreamLine {
	type?: "message" | "error" | "stopped" | "lagged" | "status";
	seq?: number;
	message?: JDWireMessage;
	error?: string;
	conversation_id?: string;
	missed?: number;
	stage?: string;
	node?: JDWireMessage;
}

interface JDGenerationsList {
	generations: Array<{ conversation_id: string; seq: number }>;
}

interface JDActiveStream {
	conversationId: string;
	controller: AbortController;
}

declare function discoverActiveGenerations(): Promise<void>;
declare function pollGenerations(): void;
declare function pollOnce(): Promise<void>;
/**
 * @param conversationId the in-flight conversation
 * @param watermark the sync's `active_generation_seq` (0 when null)
 */
declare function attachStream(
	conversationId: string,
	watermark: number,
): Promise<void>;
declare function stopGeneration(conversationId: string): Promise<void>;
declare function detachActiveStream(): void;
declare function openConversationId(): string | null;
/**
 * @param conversationId
 */
declare function isOpenConv(conversationId: string): boolean;
declare function isConversationGenerating(conversationId: string): boolean;
declare function isOpenConversationGenerating(): boolean;
declare function setActiveGenerationRun(
	conversationId: string,
	runId: string,
): void;

declare interface Window {
	discoverActiveGenerations(): Promise<void>;
	pollOnce(): Promise<void>;
	pollGenerations(): void;
	attachStream(conversationId: string, watermark: number): Promise<void>;
	stopGeneration(conversationId: string): Promise<void>;
	detachActiveStream(): void;
	openConversationId(): string | null;
	isOpenConv(conversationId: string): boolean;
	isConversationGenerating(conversationId: string): boolean;
	isOpenConversationGenerating(): boolean;
	setActiveGenerationRun(conversationId: string, runId: string): void;
}
