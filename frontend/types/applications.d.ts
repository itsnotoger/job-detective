type StageLabel = "not_applicable" | "scheduled" | "passed" | "failed";

interface Application {
	id: string;
	created_at: string | null;
	company_name: string;
	company_size: string | null;
	applicants: number | null;
	industry: string | null;
	job_title: string;
	normalized_role: string | null;
	seniority: string | null;
	work_arrangement: string | null;
	location: string | null;
	commute_minutes: number | null;
	employment_type: string | null;
	compensation_listed: string | null;
	job_description_text: string | null;
	job_posting_url: string | null;
	date_posted: string | null;
	date_applied: string | null;
	date_first_response: string | null;
	date_last_activity: string | null;
	discovery_source: string | null;
	application_method: string | null;
	referral_contact: string | null;
	resume_version: string | null;
	cover_letter_type: string | null;
	work_sample_sent: string | null;
	prep_time_minutes: number | null;
	action_state: string;
	next_action: string | null;
	nudge_count: number | null;
	date_last_nudge: string | null;
	stage_screen: StageLabel | null;
	stage_interview_1: StageLabel | null;
	stage_interview_2: StageLabel | null;
	stage_interview_3: StageLabel | null;
	stage_trial: StageLabel | null;
	trial_effort_minutes: number | null;
	revision: number;
	outcome: string | null;
	rejection_reason_enum: string | null;
	rejection_wording: string | null;
	vibe_user_to_company_score: number | null;
	vibe_company_to_user_score: number | null;
	interview_key_takeaway: string | null;
	offer_details: string | null;
	activity_log: string | null;
	/** Aggregate verdict (composition per backend/.config/system-prompt.txt, "The verdict"). */
	verdict_score: number | null;
	company_score: number | null;
	/** Information density of the application listing. */
	boilerplate: string | null;
	integrity: string | null;
	energy_draw: string | null;
}

interface ApplicationInput {
	company_name: string;
	job_title: string;
	action_state: string;
	verdict_score: number;
	company_score: number;
	boilerplate: string;
	integrity: string;
	energy_draw: string;
	normalized_role: string;
	seniority: string;
	work_arrangement: string;
	employment_type: string;
	location: string;
	job_description_text: string;
	discovery_source: string;
	outcome?: string;
	industry?: string;
	company_size?: string;
	applicants?: number;
	commute_minutes?: number;
	compensation_listed?: string;
	job_posting_url?: string;
	date_posted?: string;
	date_applied?: string;
	next_action?: string;
}

interface ApplicationUpdate {
	observed_revision: number;
	company_name?: string | null;
	job_title?: string | null;
	normalized_role?: string | null;
	seniority?: string | null;
	work_arrangement?: string | null;
	company_size?: string | null;
	industry?: string | null;
	location?: string | null;
	commute_minutes?: number | null;
	employment_type?: string | null;
	compensation_listed?: string | null;
	applicants?: number | null;
	date_posted?: string | null;
	date_applied?: string | null;
	date_first_response?: string | null;
	date_last_activity?: string | null;
	/** Client-sent timeline stamps: the manual PUT stores exactly what the client sends. */
	created_at?: string | null;
	nudge_count?: number | null;
	date_last_nudge?: string | null;
	discovery_source?: string | null;
	application_method?: string | null;
	referral_contact?: string | null;
	resume_version?: string | null;
	cover_letter_type?: string | null;
	work_sample_sent?: string | null;
	prep_time_minutes?: number | null;
	action_state?: string;
	next_action?: string | null;
	stage_screen?: StageLabel | null;
	stage_interview_1?: StageLabel | null;
	stage_interview_2?: StageLabel | null;
	stage_interview_3?: StageLabel | null;
	stage_trial?: StageLabel | null;
	trial_effort_minutes?: number | null;
	outcome?: string | null;
	rejection_reason_enum?: string | null;
	rejection_wording?: string | null;
	interview_key_takeaway?: string | null;
	offer_details?: string | null;
	vibe_user_to_company_score?: number | null;
	vibe_company_to_user_score?: number | null;
	verdict_score?: number | null;
	company_score?: number | null;
	boilerplate?: string | null;
	integrity?: string | null;
	energy_draw?: string | null;
	job_posting_url?: string | null;
	job_description_text?: string | null;
	activity_note?: string;
}

interface JDApplicationsState {
	listStatus: JDViewStatus;
	items: Array<Application>;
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

interface JDApplicationCreateResponse {
	id: string;
}

interface JDApplicationUpdateResponse {
	status: "updated";
	application_id: string;
	fields_updated: number;
}

/**
 * links_removed: conversation_applications rows removed with this application (counted pre-delete, same transaction). Calibration Q&A library is untouched.
 */
interface JDApplicationDeleteResponse {
	status: "deleted";
	application_id: string;
	links_removed: number;
}

interface JDApplicationDeleteAllResponse {
	status: "deleted";
	applications_deleted: number;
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
