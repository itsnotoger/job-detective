(() => {
	const TEXTS = {
		/* newspaper element: opens the job-posting sheet overlay */
		tagSheet:
			"A shiny new posting from a company with a checkered past. Tell me if this is my big break or just another dead end.",
		tagHow:
			"Before I trust you with my next move, tell me how you dig up the truth when a company’s PR department has covered the tracks.",
		tagIntro:
			"Pull up a chair, detective. Before we look at a single listing, let’s have a cup of joe and get my story straight.",
		sceneAlt:
			"A noir detective office at night. A detective in a fedora smokes a pipe behind his desk. A newspaper lies on the desk, a corkboard of job-posting clues hangs behind him, and a visitor's chair and coffee cup sit on the right.",
		sheetTitle: "Slide me the posting.",
		sheetHow:
			"Paste the whole text: title, duties, requirements, the fine print. I can't follow links, so copy the words, not the address.",
		sheetPlaceholder:
			"Rockstar wanted. Must thrive in chaos. We're a family. Unlimited PTO*...",
		pullBack: "Pull back",
		investigate: "Investigate",
		opened: "OPENED",
		filedUnder: "Filed under: Help wanted",
		caseFile: "Case file No.",
		msgEmpty: "Nothing here yet. Paste the posting text.",
		msgLeadingUrl:
			"That opening line is a link. I can't follow addresses. Copy the posting's text and paste that instead.",
		backLabel: "Back to chat",
		backTitle: "Leave the scene and return to the chat composer",
	};

	const MIN_WORDS = 30;
	const MAX_CHARS = 12000;

	/** Start-anchored so URLs inside a pasted posting are not rejected. */
	const LEADING_URL =
		/^\s*(?:https?:\/\/|www\.|[a-z0-9-]+(?:\.[a-z0-9-]+)*\.(?:com|net|org|io|co|de|uk|jobs|careers|ai|app|dev|me|eu|us|ly|gl|ch|at|fr|nl|info|biz|work|tech)\b)/i;

	const RM = !!window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
	/** @param {number} ms */
	const T = (ms) => (RM ? 0 : ms);

	/** @type {HTMLElement | null} */
	let wrapEl = null;
	/** @type {HTMLElement | null} */
	let sheetWrapEl = null;
	/** @type {HTMLFormElement | null} */
	let sheetFormEl = null;
	/** @type {HTMLTextAreaElement | null} */
	let listingEl = null;
	/** @type {HTMLElement | null} */
	let msgEl = null;
	/** @type {HTMLElement | null} */
	let countEl = null;
	/** @type {HTMLButtonElement | null} */
	let stampEl = null;
	/** @type {HTMLElement | null} */
	let markEl = null;
	/** @type {HTMLElement | null} */
	let caseNoEl = null;
	/** @type {boolean | "filing"} */
	let busy = false;
	let touched = false;

	/**
	 * @param {string} text
	 * @returns {number}
	 */
	function countWords(text) {
		const m = text.trim().match(/\S+/g);
		return m ? m.length : 0;
	}

	/**
	 * @param {string} text
	 * @returns {JDListingValidation}
	 */
	function validateListingText(text) {
		const words = countWords(text);
		if (text.length > MAX_CHARS) return { status: "too-long", words };
		if (LEADING_URL.test(text)) return { status: "starts-with-url", words };
		if (words < MIN_WORDS) return { status: "too-short", words };
		return { status: "ok", words };
	}

	/**
	 * @param {JDListingValidation["status"]} status
	 * @param {number} words
	 * @returns {string}
	 */
	function failureMessage(status, words) {
		if (status === "too-short") {
			return words === 0
				? TEXTS.msgEmpty
				: `A bit thin. I need at least ${MIN_WORDS} words to work with.`;
		}
		if (status === "too-long") {
			return `That is a novel. Trim it to under ${MAX_CHARS.toLocaleString("en-US")} characters.`;
		}
		return TEXTS.msgLeadingUrl;
	}

	/**
	 * @param {number} cx
	 * @param {number} cy
	 * @param {number} rx
	 * @param {number} ry
	 * @param {number} rot
	 * @param {number} seed
	 * @returns {string}
	 */
	function ring(cx, cy, rx, ry, rot, seed) {
		const pts = [];
		const n = 64;
		const a0 = -0.5;
		const a1 = Math.PI * 2 + 0.55;
		const c = Math.cos(rot);
		const s = Math.sin(rot);
		for (let i = 0; i <= n; i++) {
			const t = a0 + ((a1 - a0) * i) / n;
			const k =
				1 +
				0.035 * Math.sin(3 * t + seed) +
				0.02 * Math.sin(7 * t + seed * 2) +
				(0.07 * (t - a0)) / (a1 - a0);
			const x = Math.cos(t) * rx * k;
			const y = Math.sin(t) * ry * k;
			pts.push(
				`${(cx + x * c - y * s).toFixed(1)} ${(cy + x * s + y * c).toFixed(1)}`,
			);
		}
		return `M${pts.join(" L")}`;
	}

	/**
	 * @returns {HTMLElement}
	 */
	function buildLanding() {
		const landing = document.createElement("section");
		landing.id = "onboarding-landing";
		landing.innerHTML =
			`<button type="button" class="ob-back" title="${TEXTS.backTitle}">${TEXTS.backLabel}</button>` +
			`<div class="ob-wrap" data-hot="">` +
			`<div class="ob-stage">` +
			`<img class="ob-scene" src="./img/noir-detective-office.svg" alt="${TEXTS.sceneAlt}">` +
			`<div class="ob-dim"></div>` +
			`<svg class="ob-fx" viewBox="0 0 800 600" preserveAspectRatio="none" aria-hidden="true">` +
			`<defs><radialGradient id="ob-glow"><stop offset="0" stop-color="#ffd890" stop-opacity=".55"/><stop offset=".6" stop-color="#ffc870" stop-opacity=".16"/><stop offset="1" stop-color="#ffc870" stop-opacity="0"/></radialGradient></defs>` +
			`<ellipse class="spot spot1" cx="226" cy="436" rx="112" ry="62" fill="url(#ob-glow)"/>` +
			`<ellipse class="spot spot2" cx="390" cy="138" rx="168" ry="96" fill="url(#ob-glow)"/>` +
			`<ellipse class="spot spot3" cx="622" cy="522" rx="130" ry="118" fill="url(#ob-glow)"/>` +
			`<path class="ring ring1" pathLength="1" d=""/>` +
			`<path class="ring ring2" pathLength="1" d=""/>` +
			`<path class="ring ring3" pathLength="1" d=""/>` +
			`<polygon class="hit" data-id="1" points="168,468 203,402 285,404 268,466"/>` +
			`<polygon class="hit" data-id="2" points="288,84 492,84 492,192 288,192"/>` +
			`<polygon class="hit" data-id="3" points="543,438 581,438 585,457 704,443 706,600 540,600 540,530 560,466 543,466"/>` +
			`</svg>` +
			`</div>` +
			`<div class="ob-tags">` +
			`<button type="button" class="ob-tag" data-id="1" style="--x:84;--y:484;--w:296;--i:0"><span class="ob-say">${TEXTS.tagSheet}</span></button>` +
			`<button type="button" class="ob-tag" data-id="2" style="--x:226;--y:28;--w:360;--i:1"><span class="ob-say">${TEXTS.tagHow}</span></button>` +
			`<button type="button" class="ob-tag" data-id="3" style="--x:392;--y:484;--w:316;--i:2"><span class="ob-say">${TEXTS.tagIntro}</span></button>` +
			`</div>` +
			`</div>`;
		return landing;
	}

	/**
	 * @param {HTMLElement} landing
	 */
	function wireLanding(landing) {
		const ring1 = landing.querySelector(".ring1");
		const ring2 = landing.querySelector(".ring2");
		const ring3 = landing.querySelector(".ring3");
		if (ring1) ring1.setAttribute("d", ring(226, 436, 96, 44, -0.14, 1));
		if (ring2) ring2.setAttribute("d", ring(390, 138, 134, 74, 0.02, 2.2));
		if (ring3) ring3.setAttribute("d", ring(622, 522, 100, 96, 0.05, 4));

		wrapEl = landing.querySelector(".ob-wrap");

		landing.querySelectorAll(".ob-tag, .hit").forEach((el) => {
			const id = el.getAttribute("data-id") ?? "";
			el.addEventListener("pointerenter", () => hot(id));
			el.addEventListener("pointerleave", () => hot(""));
			el.addEventListener("focus", () => hot(id));
			el.addEventListener("blur", () => hot(""));
			el.addEventListener("click", () => choose(id));
		});

		landing.querySelector(".ob-back")?.addEventListener("click", () => {
			retireOnboardingLanding();
		});
	}

	/**
	 * @param {string} id
	 */
	function hot(id) {
		if (wrapEl) wrapEl.setAttribute("data-hot", id || "");
	}

	/**
	 * @param {string} id
	 */
	function choose(id) {
		if (busy) return;
		busy = true;
		if (id === "1") {
			hot("");
			openSheet();
		} else if (id === "2") {
			sendFromTag(TEXTS.tagHow);
		} else if (id === "3") {
			sendFromTag(TEXTS.tagIntro);
		}
	}

	/**
	 * @param {string} text
	 */
	function sendFromTag(text) {
		window.sendOnboardingMessage(text).then(
			() => {
				busy = false;
			},
			() => {
				busy = false;
			},
		);
	}

	function ensureSheet() {
		if (sheetFormEl) return;
		const wrap = document.createElement("div");
		wrap.id = "onboarding-sheet";
		wrap.className = "ob-sheetwrap";
		wrap.setAttribute("aria-hidden", "true");
		wrap.innerHTML =
			`<form class="ob-sheet" id="onboarding-sheet-form" role="dialog" aria-modal="true" aria-labelledby="onboarding-sheet-title" novalidate>` +
			`<p class="ob-eyebrow"><span>${TEXTS.caseFile} <span id="onboarding-case-no">0247</span></span><span>${TEXTS.filedUnder}</span></p>` +
			`<h2 id="onboarding-sheet-title">${TEXTS.sheetTitle}</h2>` +
			`<p class="ob-how">${TEXTS.sheetHow}</p>` +
			`<div class="ob-pad"><textarea id="onboarding-listing" aria-describedby="onboarding-listing-msg onboarding-listing-count" placeholder="${TEXTS.sheetPlaceholder}" spellcheck="false"></textarea></div>` +
			`<div class="ob-meta"><p class="ob-msg" id="onboarding-listing-msg" role="status" aria-live="polite"></p><span class="ob-count" id="onboarding-listing-count">0 words</span></div>` +
			`<div class="ob-foot">` +
			`<button type="button" class="ob-pull" id="onboarding-pull-back">${TEXTS.pullBack}</button>` +
			`<button type="submit" class="ob-stamp" id="onboarding-investigate" aria-disabled="true">${TEXTS.investigate}</button>` +
			`</div>` +
			`<div class="ob-stampmark" id="onboarding-stamp-mark" aria-hidden="true">${TEXTS.opened}</div>` +
			`</form>`;
		document.body.appendChild(wrap);

		sheetWrapEl = wrap;
		sheetFormEl = wrap.querySelector(".ob-sheet");
		listingEl = wrap.querySelector("#onboarding-listing");
		msgEl = wrap.querySelector("#onboarding-listing-msg");
		countEl = wrap.querySelector("#onboarding-listing-count");
		stampEl = wrap.querySelector("#onboarding-investigate");
		markEl = wrap.querySelector("#onboarding-stamp-mark");
		caseNoEl = wrap.querySelector("#onboarding-case-no");
		if (
			!sheetFormEl ||
			!listingEl ||
			!msgEl ||
			!countEl ||
			!stampEl ||
			!markEl ||
			!caseNoEl
		) {
			throw new Error("onboarding: sheet markup failed to assemble");
		}

		const form = sheetFormEl;
		const listing = listingEl;
		listing.addEventListener("input", renderValidation);
		listing.addEventListener("blur", () => {
			if (listing.value) {
				touched = true;
				renderValidation();
			}
		});
		listing.addEventListener("paste", () => {
			setTimeout(() => {
				touched = true;
				renderValidation();
			}, 0);
		});
		listing.addEventListener("keydown", (event) => {
			if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
				event.preventDefault();
				/** @type {{ requestSubmit?: () => void }} */ (form).requestSubmit?.();
			}
		});
		form.addEventListener("submit", onSheetSubmit);
		wrap
			.querySelector("#onboarding-pull-back")
			?.addEventListener("click", () => closeSheet(true));
	}

	/**
	 * @returns {JDListingValidation}
	 */
	function renderValidation() {
		if (!listingEl || !msgEl || !countEl || !stampEl) {
			return { status: "ok", words: 0 };
		}
		const text = listingEl.value;
		const result = validateListingText(text);
		countEl.textContent =
			result.words +
			" word" +
			(result.words === 1 ? "" : "s") +
			" · " +
			text.length.toLocaleString("en-US") +
			" / " +
			MAX_CHARS.toLocaleString("en-US");
		const ok = result.status === "ok";
		stampEl.setAttribute("aria-disabled", ok ? "false" : "true");
		const key =
			!touched || ok
				? ""
				: result.status +
					(result.status === "too-short" && result.words === 0 ? "0" : "");
		if (msgEl.getAttribute("data-key") === key) return result;
		msgEl.setAttribute("data-key", key);
		msgEl.textContent = "";
		if (!key) return result;
		msgEl.textContent = failureMessage(result.status, result.words);
		return result;
	}

	function openSheet() {
		ensureSheet();
		if (!sheetWrapEl || !caseNoEl) return;
		caseNoEl.textContent = String(Math.floor(Math.random() * 9000) + 1000);
		sheetWrapEl.classList.remove("leaving");
		/* Force style commit before .open so the first-open entrance transition animates (dynamic creation; without the flush the browser never paints the start state). */
		void sheetWrapEl.offsetWidth;
		sheetWrapEl.classList.add("open");
		sheetWrapEl.setAttribute("aria-hidden", "false");
		const landing = document.getElementById("onboarding-landing");
		if (landing) landing.setAttribute("inert", "");
		renderValidation();
		setTimeout(() => {
			if (listingEl) listingEl.focus({ preventScroll: true });
		}, T(450));
	}

	/**
	 * @param {boolean} refocus
	 */
	function closeSheet(refocus) {
		if (!sheetWrapEl) return;
		sheetWrapEl.classList.remove("open");
		sheetWrapEl.setAttribute("aria-hidden", "true");
		const landing = document.getElementById("onboarding-landing");
		if (landing) landing.removeAttribute("inert");
		busy = false;
		setTimeout(() => {
			if (refocus) {
				const tag = document.querySelector('.ob-tag[data-id="1"]');
				if (tag instanceof HTMLButtonElement)
					tag.focus({ preventScroll: true });
			}
		}, T(100));
	}

	/**
	 * @param {Event} event
	 */
	function onSheetSubmit(event) {
		event.preventDefault();
		if (busy === "filing") return;
		touched = true;
		const result = renderValidation();
		if (result.status !== "ok") {
			if (sheetFormEl) {
				sheetFormEl.classList.remove("shake");
				void sheetFormEl.offsetWidth;
				sheetFormEl.classList.add("shake");
			}
			return;
		}
		busy = "filing";
		const listing = listingEl ? listingEl.value.trim() : "";
		const text = `${TEXTS.tagSheet}\n\n${listing}`;
		if (stampEl) stampEl.classList.add("down");
		setTimeout(() => {
			if (markEl) markEl.classList.add("on");
		}, T(90));
		setTimeout(() => {
			if (stampEl) stampEl.classList.remove("down");
		}, T(220));
		setTimeout(() => {
			if (sheetWrapEl) sheetWrapEl.classList.add("leaving");
		}, T(1000));
		setTimeout(() => {
			if (sheetWrapEl) {
				sheetWrapEl.classList.remove("open", "leaving");
				sheetWrapEl.setAttribute("aria-hidden", "true");
			}
			const landing = document.getElementById("onboarding-landing");
			if (landing) landing.removeAttribute("inert");
			if (markEl) markEl.classList.remove("on");
			busy = false;
			sendFromTag(text);
		}, T(1750));
	}

	document.addEventListener("keydown", (event) => {
		if (
			event.key === "Escape" &&
			sheetWrapEl &&
			sheetWrapEl.classList.contains("open") &&
			busy !== "filing"
		) {
			closeSheet(true);
		}
	});

	function mountOnboardingLanding() {
		const existing = document.getElementById("onboarding-landing");
		const messages = document.getElementById("messages");
		if (existing) {
			if (messages) messages.hidden = true;
			return;
		}
		const view = document.getElementById("conversation-view");
		if (!view || !messages) return;
		const landing = buildLanding();
		view.insertBefore(landing, messages);
		messages.hidden = true;
		wireLanding(landing);
	}

	function retireOnboardingLanding() {
		const landing = document.getElementById("onboarding-landing");
		if (landing) landing.remove();
		const sheet = document.getElementById("onboarding-sheet");
		if (sheet) sheet.remove();
		const messages = document.getElementById("messages");
		if (messages) messages.hidden = false;
		wrapEl = null;
		sheetWrapEl = null;
		sheetFormEl = null;
		listingEl = null;
		msgEl = null;
		countEl = null;
		stampEl = null;
		markEl = null;
		caseNoEl = null;
		busy = false;
		touched = false;
	}

	/** Badge press is the only way back into the scene; trigger is ungated by design (desktop-only for now). */
	const DWELL_MS = 1000;
	const HIDE_GRACE_MS = 200;

	/** @type {ReturnType<typeof setTimeout> | null} */
	let badgeDwellTimer = null;
	/** @type {ReturnType<typeof setTimeout> | null} */
	let badgeHideTimer = null;
	/** @type {HTMLButtonElement | null} */
	let badgeBtn = null;

	/**
	 * @param {boolean} shown
	 */
	function setBadgeShown(shown) {
		if (!badgeBtn) return;
		badgeBtn.classList.toggle("on", shown);
	}

	function badgeShown() {
		return badgeBtn?.classList.contains("on") === true;
	}

	function cancelBadgeDwell() {
		if (badgeDwellTimer !== null) {
			clearTimeout(badgeDwellTimer);
			badgeDwellTimer = null;
		}
	}

	function cancelBadgeHide() {
		if (badgeHideTimer !== null) {
			clearTimeout(badgeHideTimer);
			badgeHideTimer = null;
		}
	}

	function scheduleBadgeHide() {
		cancelBadgeHide();
		badgeHideTimer = setTimeout(() => {
			badgeHideTimer = null;
			setBadgeShown(false);
		}, T(HIDE_GRACE_MS));
	}

	function wireBadgeTrigger() {
		const btn = /** @type {HTMLButtonElement | null} */ (
			document.getElementById("new-conv-btn")
		);
		const badge = /** @type {HTMLButtonElement | null} */ (
			document.getElementById("onboarding-badge-btn")
		);
		if (!btn || !badge) return;
		badgeBtn = badge;

		btn.addEventListener("mouseenter", () => {
			cancelBadgeHide();
			cancelBadgeDwell();
			badgeDwellTimer = setTimeout(() => {
				badgeDwellTimer = null;
				setBadgeShown(true);
			}, T(DWELL_MS));
		});
		btn.addEventListener("mouseleave", () => {
			cancelBadgeDwell();
			if (badgeShown()) scheduleBadgeHide();
		});
		/* Only keyboard focus reveals the badge; mouse-click focus must not pop it. Mobile taps emulate hover, so the dwell path still works. */
		btn.addEventListener("focus", () => {
			if (btn.matches(":focus-visible")) setBadgeShown(true);
		});
		btn.addEventListener("blur", () => {
			if (badgeShown()) scheduleBadgeHide();
		});

		badge.addEventListener("mouseenter", cancelBadgeHide);
		badge.addEventListener("mouseleave", () => {
			if (badgeShown()) scheduleBadgeHide();
		});
		badge.addEventListener("focus", () => setBadgeShown(true));
		badge.addEventListener("blur", () => {
			if (badgeShown()) scheduleBadgeHide();
		});

		badge.addEventListener("click", (event) => {
			event.stopPropagation();
			event.preventDefault();
			cancelBadgeDwell();
			cancelBadgeHide();
			window.createNewConversation();
			window.mountOnboardingLanding();
			setBadgeShown(false);
		});
	}

	wireBadgeTrigger();

	window.mountOnboardingLanding = mountOnboardingLanding;
	window.retireOnboardingLanding = retireOnboardingLanding;
	window.validateListingText = validateListingText;
})();
