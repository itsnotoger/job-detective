/**
 * @returns the rendered node's id.
 */
declare function appendMessage(
	role: JDRole,
	contentType: string,
	blocks: Array<JDContentBlock>,
	messageId: string,
	onPath?: boolean,
): string;
/**
 * @param run — the turn's nodes in path order
 * @param onPath — whether this turn is on the active path
 * @returns the run's terminal node's id
 */
declare function appendTurn(run: Array<Message>, onPath: boolean): string;

declare interface Window {
	appendMessage(
		role: JDRole,
		contentType: string,
		blocks: Array<JDContentBlock>,
		messageId: string,
		onPath?: boolean,
	): string;
	appendTurn(run: Array<Message>, onPath: boolean): string;
}
