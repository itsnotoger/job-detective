declare function appendTurnRobust(run: Array<Message>, onPath: boolean): void;
declare function splitTrailingSynthetics(run: Array<Message>): {
	proper: Array<Message>;
	trailing: Array<Message>;
} | null;
declare function markFallbackMessages(startCount: number, err: unknown): void;

declare interface Window {
	appendTurnRobust(run: Array<Message>, onPath: boolean): void;
	splitTrailingSynthetics(run: Array<Message>): {
		proper: Array<Message>;
		trailing: Array<Message>;
	} | null;
	markFallbackMessages(startCount: number, err: unknown): void;
}
