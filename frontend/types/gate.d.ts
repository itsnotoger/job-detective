/** gate.d.ts - the full-page connection gate (plan 0159, gate.js). */

/**
 * "setup-missing": .jd-config.js absent or incomplete, so setup never ran.
 * Static gate, no polling (the port is unknown until the config exists);
 * recovery is the gate's Reload button.
 * "backend-down": config exists but the health ping failed. The gate polls
 * GET / every 2s and lifts itself (removing the overlay) when the ping
 * succeeds, at which point init continues.
 */
type JDGateState = "setup-missing" | "backend-down" | "provider-unreachable";

declare function mountConnectionGate(
	state: JDGateState,
	detail?: string,
): Promise<void>;

declare interface Window {
	mountConnectionGate(state: JDGateState, detail?: string): Promise<void>;
}
