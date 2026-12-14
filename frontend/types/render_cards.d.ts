declare function appendNeutralBox(node: Message, onPath: boolean): void;
declare function appendRunCard(
	members: Array<Message>,
	onPath: boolean,
): string;
/**
 * @param info
 */
declare function buildAskCalibrationFormDom(info: {
	id: string;
	question: string;
	choices: string[];
	preamble: string;
	tab_name: string;
}): HTMLElement;
declare function appendUserRun(
	uNode: Message,
	nNode: Message,
	onPath: boolean,
): string;

declare interface Window {
	appendNeutralBox(node: Message, onPath: boolean): void;
}
