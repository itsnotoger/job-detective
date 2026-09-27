/**
 * table.d.ts — the shared data table renderer (table.js, 0046 D7).
 *
 * The app's only table renderer: the Data explorer (POST /query) and the
 * in-chat `execute_sql` tool results both render through `buildDataTable`.
 * Pulled into the program by `global.d.ts` via a triple-slash reference.
 */

// Table
/**
 * Build the shared data table (table.js) from the union of row keys
 * (first-seen order). Zero rows render a "0 rows" placeholder. When `total`
 * (the full result count) exceeds the row count, a truncation banner
 * ("showing first N of M rows") is prepended above the table. Cell content is
 * written via innerText (no HTML injection). Returns the wrapper div.
 * @param rows — the rows to render.
 * @param total — the full result count (the backend's total), or null/undefined
 * when the result is complete (no banner).
 */
declare function buildDataTable(
	rows: Array<Record<string, unknown>>,
	total?: number | null,
): HTMLDivElement;

/**
 * Parse an `execute_sql` tool result (table.js, 0046 D2/D7): a compact JSON
 * array of row objects, optionally followed by the truncation marker
 * `// [truncated: showing first 100 of {total} rows]` (appended after a space
 * when the row cap is exceeded). Returns `{ rows, total }` — `total` the full
 * result count, null when the result is complete — or null when the text is
 * not that shape (a guard rejection or error: the raw text renders as-is,
 * never a fallback).
 * @param text — the tool result content.
 */
declare function parseExecuteSqlResult(text: string): {
	rows: Array<Record<string, unknown>>;
	total: number | null;
} | null;

// --- Window augmentation (table) ---
declare interface Window {
	// Table (0046 D7)
	buildDataTable(
		rows: Array<Record<string, unknown>>,
		total?: number | null,
	): HTMLDivElement;
	parseExecuteSqlResult(text: string): {
		rows: Array<Record<string, unknown>>;
		total: number | null;
	} | null;
}
