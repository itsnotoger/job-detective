interface JDApplicationsState {
	listStatus: JDViewStatus;
	items: Array<ApplicationListItem>;
	listError: string;
	createFormOpen: boolean;
	createError: string;
	selectedId: string | null;
	expandedId: string | null;
	detailStatus: JDViewStatus;
	detail: Application | null;
	detailError: string;
	editing: boolean;
	editError: string;
	editEntry: "detail" | "expanded-row";
	linkedConvsStatus: JDViewStatus;
	linkedConvs: Array<JDJobConversationItem>;
	linkedConvsError: string;
	notice: string;
}

interface ApplicationListItem {
	id: string;
	company: string;
	company_score: number | null;
	llm_score: number | null;
	source: string | null;
	resume_version: string | null;
	job_title: string | null;
	job_description: string | null;
	applicants: number | null;
	cover_letter: string | null;
	response_delay: number | null;
	initial_response: string | null;
	interview_invite: boolean | null;
	code_challenge: boolean | null;
	first_interview: boolean | null;
	tech_interview: boolean | null;
	declined_referred: boolean | null;
	score: number | null;
	reasons: string | null;
	job_type: string | null;
	extra_stats: string | null;
	created_at: string | null;
}

interface Application {
	id: string;
	company: string;
	company_score: number | null;
	llm_score: number | null;
	source: string | null;
	resume_version: string | null;
	job_title: string | null;
	job_description: string | null;
	applicants: number | null;
	cover_letter: string | null;
	response_delay: number | null;
	initial_response: string | null;
	interview_invite: boolean | null;
	code_challenge: boolean | null;
	first_interview: boolean | null;
	tech_interview: boolean | null;
	declined_referred: boolean | null;
	score: number | null;
	reasons: string | null;
	job_type: string | null;
	extra_stats: string | null;
}

interface JDApplicationCreateResponse {
	id: string;
}

/**
 * PUT /applications/:id response. Partial update: absent or null leaves the column unchanged (text/bool present even as "" sets); numeric is tri-state — a value sets, an explicit null clears to NULL. fields_updated counts the columns the request actually set (a clear counts).
 */
interface JDApplicationUpdateResponse {
	status: "updated";
	application_id: string;
	fields_updated: number;
}

/**
 * DELETE /applications/:id response. links_removed counts the conversation_applications link rows removed (counted in the same transaction — it is the authoritative count); the durable calibration Q&A library is NOT touched.
 */
interface JDApplicationDeleteResponse {
	status: "deleted";
	application_id: string;
	links_removed: number;
}

interface JDJobConversationItem {
	id: string;
	title: string;
	model_id: string | null;
	created_at: string;
}

declare function renderApplicationsView(): void;
declare function fetchApplications(): Promise<void>;
declare function openApplication(applicationId: string): Promise<void>;

declare interface Window {
	renderApplicationsView(): void;
	fetchApplications(): Promise<void>;
	openApplication(applicationId: string): Promise<void>;
}
