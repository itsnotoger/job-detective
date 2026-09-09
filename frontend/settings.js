/// <reference path="./global.d.ts" />
/**
 * User-background editor: load/save the LLM user background via the backend.
 *
 * The old localStorage image-URL behavior (which stored the string "undefined"
 * and set the page background) is gone — it was the wrong feature. This now
 * round-trips the real background via GET/PUT /user-background.
 */

/**
 * Load the stored user background (GET /user-background → {content}) into the
 * editor textarea. Called when the Background view is opened.
 */
async function loadBackground() {
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const statusEl = document.getElementById("background-status");
	if (statusEl) statusEl.innerText = "Loading…";
	try {
		const response = await fetch(api("/user-background"));
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			if (statusEl) statusEl.innerText = `Load failed: ${errMsg}`;
			console.error("loadBackground failed:", errMsg);
			return;
		}
		const data = /** @type {{ content: string }} */ (await response.json());
		if (textarea) textarea.value = data.content;
		if (statusEl) statusEl.innerText = "";
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		if (statusEl) statusEl.innerText = `Load failed: ${msg}`;
		console.error("loadBackground failed:", err);
	}
}

/**
 * Save the editor's current value via PUT /user-background {content}.
 * Shows success or the raw error detail (no obfuscation, no fallbacks).
 */
async function saveBackground() {
	const textarea = /** @type {HTMLTextAreaElement | null} */ (
		document.getElementById("user-background-textarea")
	);
	const statusEl = document.getElementById("background-status");
	const content = textarea ? textarea.value : "";
	if (statusEl) statusEl.innerText = "Saving…";
	try {
		const response = await fetch(api("/user-background"), {
			method: "PUT",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ content }),
		});
		if (!response.ok) {
			const errMsg = await extractErrorMessage(response);
			if (statusEl)
				statusEl.innerText = `Save failed (HTTP ${response.status}): ${errMsg}`;
			console.error("saveBackground failed:", errMsg);
			return;
		}
		if (statusEl) statusEl.innerText = "Saved.";
	} catch (err) {
		const msg = err instanceof Error ? err.message : String(err);
		if (statusEl) statusEl.innerText = `Save failed: ${msg}`;
		console.error("saveBackground failed:", err);
	}
}

window.loadBackground = loadBackground;
window.saveBackground = saveBackground;
