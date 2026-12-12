/** applications_fields.js - text fields (empty input = empty string on save; omitted on create). */
declare const APPS_TEXT_FIELDS: Array<keyof Application>;
/** applications_fields.js - integer fields (empty input = clears the column on save, sent as an explicit null; omitted on create). */
declare const APPS_NUMBER_FIELDS: Array<keyof Application>;
declare const APPS_BOOL_FIELDS: Array<keyof Application>;
declare const APPS_DETAIL_FIELDS: Array<[string, keyof Application]>;
declare const APPS_LIST_COLUMNS: Array<string>;
/** applications_fields.js - format a stored field value for the read-only detail (null → "—", booleans → yes/no). */
declare function formatAppFieldValue(value: unknown): string;
/** applications_fields.js - format a created_at timestamp string for the list (renders raw on parse failure). */
declare function formatAppDateTime(value: string | null): string;
declare function readAppFieldText(form: HTMLFormElement, name: string): string;

declare interface Window {
	APPS_TEXT_FIELDS: Array<keyof Application>;
	APPS_NUMBER_FIELDS: Array<keyof Application>;
	APPS_BOOL_FIELDS: Array<keyof Application>;
	APPS_DETAIL_FIELDS: Array<[string, keyof Application]>;
	APPS_LIST_COLUMNS: Array<string>;
	formatAppFieldValue(value: unknown): string;
	formatAppDateTime(value: string | null): string;
	readAppFieldText(form: HTMLFormElement, name: string): string;
}
