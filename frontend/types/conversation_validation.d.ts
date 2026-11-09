type Severity = "error" | "warning";
/** Authoritative contract for the violation types (per-type semantics and the severity semantics): backend/src/handlers/models.rs (ViolationType and Severity enums). */
interface JDViolation {
	type: "invariant" | "misplaced_notice" | "notice_leaf";
	node_id: string;
	on_active_path: boolean;
	level: Severity;
	/** The wire emits one entry per distinct (type, level, on_active_path) identity; count = how many were collapsed, 1 when not collapsed. */
	count: number;
}

interface JDViolationCopy {
	label: string;
	description: string;
	solutions: Array<{ text: string; available: boolean }>;
}

interface JDValidateResponse {
	violations: Array<JDViolation>;
}

declare function openValidation(): Promise<void>;

declare interface Window {
	openValidation(): Promise<void>;
}
