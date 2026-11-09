declare function showMultiInputBar(
	terminalId: string,
	askInfos: Array<{
		id: string;
		question: string;
		choices: string[];
		preamble: string;
		tab_name: string;
	}>,
): void;
declare function hideMultiInputBar(): void;
declare function isMultiInputBarActive(): boolean;
declare function isMultiInputBarReady(): boolean;
declare function submitMultiInputBar(): Promise<boolean>;

declare interface Window {
	showMultiInputBar(
		terminalId: string,
		askInfos: Array<{
			id: string;
			question: string;
			choices: string[];
			preamble: string;
			tab_name: string;
		}>,
	): void;
	hideMultiInputBar(): void;
	isMultiInputBarActive(): boolean;
	isMultiInputBarReady(): boolean;
	submitMultiInputBar(): Promise<boolean>;
}
