/// <reference path="./global.d.ts" />
/**
 * Settings: load/save user background image.
 */

/**
 * Load user's background image from localStorage and apply it.
 */
function loadUserBackground() {
	const savedBg = localStorage.getItem("jd-background");
	if (savedBg) {
		document.body.style.backgroundImage = `url('${savedBg.replace(/'/g, "\\'")}')`;
		document.body.style.backgroundSize = "cover";
		document.body.style.backgroundPosition = "center";
	}
}

/**
 * Save a background image URL to localStorage.
 * @param {string} url
 */
function saveUserBackground(url) {
	localStorage.setItem("jd-background", url);
	document.body.style.backgroundImage = `url('${url.replace(/'/g, "\\'")}')`;
}

window.loadUserBackground = loadUserBackground;
window.saveUserBackground = saveUserBackground;
