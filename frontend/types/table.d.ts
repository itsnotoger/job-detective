/**
 * Shared data-table renderer for query results (the Data explorer and the
 * `query_sql` tool).
 */
declare function buildDataTable(
	rows: Array<Record<string, unknown>>,
	total?: number | null,
): HTMLDivElement;

/**
 * Parse a `query_sql` tool result: a compact JSON array of row objects,
 * optionally followed by the truncation marker
 * `// [truncated: showing first 100 of {total} rows]` (appended after a space
 * when the backend's 100-row cap is exceeded). Returns `{ rows, total }` -
 * `total` the full result count, null when the result is complete - or null
 * when the text is not that shape (a guard rejection or error: the raw text
 * renders as-is, never a fallback).
 */
declare function parseQuerySqlResult(text: string): {
	rows: Array<Record<string, unknown>>;
	total: number | null;
} | null;

declare interface Window {
	buildDataTable(
		rows: Array<Record<string, unknown>>,
		total?: number | null,
	): HTMLDivElement;
	parseQuerySqlResult(text: string): {
		rows: Array<Record<string, unknown>>;
		total: number | null;
	} | null;
}
