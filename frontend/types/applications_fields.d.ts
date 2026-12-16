declare const APPS_ACTION_STATES: Array<string>;
declare const APPS_OUTCOMES: Array<string>;
declare const APPS_DISCOVERY_SOURCES: Array<string>;
declare const APPS_COVER_LETTER_TYPES: Array<string>;
declare const APPS_CREATE_REQUIRED_TEXT: Array<keyof Application>;
declare const APPS_CREATE_OPTIONAL_TEXT: Array<keyof Application>;
declare const APPS_CREATE_LIFECYCLE_SELECTS: Array<keyof Application>;
declare const APPS_CREATE_REQUIRED_SELECTS: Array<keyof Application>;
declare const APPS_CREATE_OPTIONAL_SELECTS: Array<keyof Application>;
declare const APPS_CREATE_SCORE_FIELDS: Array<keyof Application>;
declare const APPS_CREATE_COUNT_FIELDS: Array<keyof Application>;
declare const APPS_EDIT_TEXT_FIELDS: Array<keyof Application>;
declare const APPS_EDIT_SELECT_FIELDS: Array<keyof Application>;
declare const APPS_EDIT_NUMERIC_FIELDS: Array<keyof Application>;
declare const APPS_DETAIL_GROUPS: Array<{
	title: string;
	fields: Array<[string, keyof Application]>;
}>;
declare const APPS_SCORE_FIELDS: Set<keyof Application>;
declare const APPS_LIST_COLUMNS: Array<string>;
declare const APPS_STAGE_COLUMNS: Array<keyof Application>;
declare function formatAppFieldValue(value: unknown): string;
declare function formatAppScore(value: number | null): string;
declare function formatAppStage(value: string | null): string;
declare function formatAppStageGlyph(value: string | null): string;
declare function formatAppDateTime(value: string | null): string;
declare function formatAppDate(value: string | null): string;
declare function formatAppOutcome(value: string | null): string;
declare function readAppFieldText(form: HTMLFormElement, name: string): string;
declare function readAppFieldSelect(
	form: HTMLFormElement,
	name: string,
): string;
declare function appScoreValidationError(raw: string): string;
declare function appCountValidationError(raw: string): string;
declare function appLifecycleValidationError(
	actionState: string,
	outcome: string,
): string;

declare interface Window {
	APPS_ACTION_STATES: Array<string>;
	APPS_OUTCOMES: Array<string>;
	APPS_DISCOVERY_SOURCES: Array<string>;
	APPS_COVER_LETTER_TYPES: Array<string>;
	APPS_CREATE_REQUIRED_TEXT: Array<keyof Application>;
	APPS_CREATE_OPTIONAL_TEXT: Array<keyof Application>;
	APPS_CREATE_LIFECYCLE_SELECTS: Array<keyof Application>;
	APPS_CREATE_REQUIRED_SELECTS: Array<keyof Application>;
	APPS_CREATE_OPTIONAL_SELECTS: Array<keyof Application>;
	APPS_CREATE_SCORE_FIELDS: Array<keyof Application>;
	APPS_CREATE_COUNT_FIELDS: Array<keyof Application>;
	APPS_EDIT_TEXT_FIELDS: Array<keyof Application>;
	APPS_EDIT_SELECT_FIELDS: Array<keyof Application>;
	APPS_EDIT_NUMERIC_FIELDS: Array<keyof Application>;
	APPS_DETAIL_GROUPS: Array<{
		title: string;
		fields: Array<[string, keyof Application]>;
	}>;
	APPS_SCORE_FIELDS: Set<keyof Application>;
	APPS_LIST_COLUMNS: Array<string>;
	APPS_STAGE_COLUMNS: Array<keyof Application>;
	formatAppFieldValue(value: unknown): string;
	formatAppScore(value: number | null): string;
	formatAppStage(value: string | null): string;
	formatAppStageGlyph(value: string | null): string;
	formatAppDateTime(value: string | null): string;
	formatAppDate(value: string | null): string;
	formatAppOutcome(value: string | null): string;
	readAppFieldText(form: HTMLFormElement, name: string): string;
	readAppFieldSelect(form: HTMLFormElement, name: string): string;
	appScoreValidationError(raw: string): string;
	appCountValidationError(raw: string): string;
	appLifecycleValidationError(actionState: string, outcome: string): string;
}
