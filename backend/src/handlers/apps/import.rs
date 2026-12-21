use super::coalesce::coalesce_import_input;
use super::{fetch_application, tool_writes::today};
use crate::db::AppState;
use crate::error::{AppError, AppResult};
use crate::models::ImportApplicationInput;
use sqlx::sqlite::{SqliteConnection, SqliteTransaction};
use sqlx::Connection;

pub async fn import_application_row(
    db: &mut SqliteConnection,
    input: &serde_json::Value,
    // Bulk imports deliberately write no conversation_application link: an
    // import session can carry hundreds of records, and a link is only
    // meaningful when the user talks about one specific application. The
    // targeted tools (create_application, update_progress, edit_job_details,
    // take_ownership) create that link on touch instead.
    _conversation_id: &str,
) -> AppResult<String> {
    let coalesced = coalesce_import_input(input);
    if !coalesced.rejections.is_empty() {
        return Err(AppError::ValidationError(format!(
            "import_application: input rejected ({} problem(s)):\n{}",
            coalesced.rejections.len(),
            coalesced.rejections.join("\n")
        )));
    }
    let fields: ImportApplicationInput = serde_json::from_value(coalesced.row)
        .map_err(|e| AppError::ValidationError(format!("import_application: invalid input: {e}")))?;

    let identity = fields.identity_class.as_ref();
    super::reject_duplicate_identity(
        &mut *db,
        "import_application",
        identity.and_then(|g| g.company_name.as_deref()),
        identity.and_then(|g| g.job_title.as_deref()),
    )
    .await?;

    let app_id = uuid::Uuid::new_v4().to_string();
    let now_stamp = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let today_stamp = today();
    let posting = fields.posting.as_ref();
    let prep = fields.prep.as_ref();
    let journey = fields.journey.as_ref();
    let stages = fields.stages.as_ref();
    let ending_vibe = fields.ending_vibe.as_ref();
    let assessment = fields.assessment.as_ref();
    let stamps = fields.stamps.as_ref();
    let created_at = stamps
        .and_then(|g| g.created_at.as_deref())
        .or(journey.and_then(|g| g.date_applied.as_deref()))
        .unwrap_or(&now_stamp);
    let date_last_activity = stamps.and_then(|g| g.date_last_activity.as_deref()).unwrap_or(&today_stamp);
    let activity_log = match fields.activity_log_entry.as_deref() {
        Some(activity_log_entry) => format!("[{today_stamp}] imported\n[{today_stamp}] {activity_log_entry}"),
        None => format!("[{today_stamp}] imported"),
    };

    sqlx::query!(
        r#"
        INSERT INTO applications (
            id, company_name, company_size, applicants, industry, job_title,
            normalized_role, seniority, work_arrangement, location,
            commute_minutes, employment_type, compensation_listed, job_description_text,
            job_posting_url, date_posted, date_applied, date_first_response,
            date_last_activity, created_at, discovery_source, application_method,
            referral_contact, resume_version, cover_letter_type, work_sample_sent,
            prep_time_minutes, action_state, next_action, nudge_count,
            date_last_nudge, stage_screen, stage_interview_1, stage_interview_2,
            stage_interview_3, stage_trial, trial_effort_minutes, revision, outcome,
            rejection_reason_enum, rejection_wording, vibe_user_to_company_score,
            vibe_company_to_user_score, interview_key_takeaway, offer_details,
            activity_log, verdict_score, company_score, boilerplate, integrity,
            energy_draw
        )
        VALUES (
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?, ?, ?, ?,
            ?, ?, ?
        )
        "#,
        app_id,
        identity.and_then(|g| g.company_name.as_deref()),
        identity.and_then(|g| g.company_size.as_deref()),
        posting.and_then(|g| g.applicants),
        identity.and_then(|g| g.industry.as_deref()),
        identity.and_then(|g| g.job_title.as_deref()),
        identity.and_then(|g| g.normalized_role.as_deref()),
        identity.and_then(|g| g.seniority.as_deref()),
        identity.and_then(|g| g.work_arrangement.as_deref()),
        posting.and_then(|g| g.location.as_deref()),
        posting.and_then(|g| g.commute_minutes),
        identity.and_then(|g| g.employment_type.as_deref()),
        posting.and_then(|g| g.compensation_listed.as_deref()),
        posting.and_then(|g| g.job_description_text.as_deref()),
        posting.and_then(|g| g.job_posting_url.as_deref()),
        posting.and_then(|g| g.date_posted.as_deref()),
        journey.and_then(|g| g.date_applied.as_deref()),
        journey.and_then(|g| g.date_first_response.as_deref()),
        date_last_activity,
        created_at,
        prep.and_then(|g| g.discovery_source.as_deref()),
        prep.and_then(|g| g.application_method.as_deref()),
        prep.and_then(|g| g.referral_contact.as_deref()),
        prep.and_then(|g| g.resume_version.as_deref()),
        prep.and_then(|g| g.cover_letter_type.as_deref()),
        prep.and_then(|g| g.work_sample_sent.as_deref()),
        prep.and_then(|g| g.prep_time_minutes),
        journey.and_then(|g| g.action_state.as_deref()),
        journey.and_then(|g| g.next_action.as_deref()),
        stamps.and_then(|g| g.nudge_count).unwrap_or(0),
        stamps.and_then(|g| g.date_last_nudge.as_deref()),
        stages.and_then(|g| g.stage_screen.as_deref()),
        stages.and_then(|g| g.stage_interview_1.as_deref()),
        stages.and_then(|g| g.stage_interview_2.as_deref()),
        stages.and_then(|g| g.stage_interview_3.as_deref()),
        stages.and_then(|g| g.stage_trial.as_deref()),
        prep.and_then(|g| g.trial_minutes_spent),
        1_i64,
        journey.and_then(|g| g.outcome.as_deref()),
        ending_vibe.and_then(|g| g.rejection_reason_enum.as_deref()),
        ending_vibe.and_then(|g| g.rejection_wording.as_deref()),
        ending_vibe.and_then(|g| g.vibe_user_to_company_score),
        ending_vibe.and_then(|g| g.vibe_company_to_user_score),
        ending_vibe.and_then(|g| g.interview_key_takeaway.as_deref()),
        ending_vibe.and_then(|g| g.offer_details.as_deref()),
        activity_log,
        assessment.and_then(|g| g.verdict_score),
        assessment.and_then(|g| g.company_score),
        assessment.and_then(|g| g.boilerplate.as_deref()),
        assessment.and_then(|g| g.integrity.as_deref()),
        assessment.and_then(|g| g.energy_draw.as_deref()),
    )
    .execute(&mut *db)
    .await
    .map_err(AppError::DatabaseError)?;

    let app = fetch_application(&mut *db, &app_id).await?;

    let mut parts = vec![format!("@@jd-app {} write observed:{}", app.id, app.revision)];
    parts.extend(coalesced.events.iter().map(|event| event.r1_line()));
    parts.push(
        serde_json::to_string(&app)
            .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize application: {e}")))?,
    );
    Ok(parts.join("\n"))
}

pub async fn defer_import_rows(
    db: &mut SqliteConnection,
    conversation_id: &str,
    input: &serde_json::Value,
) -> AppResult<String> {
    let mut tx = db.begin().await.map_err(AppError::DatabaseError)?;
    let result = defer_rows(&mut tx, conversation_id, input).await;
    match result {
        Ok(out) => {
            tx.commit().await.map_err(AppError::DatabaseError)?;
            Ok(out)
        }
        Err(e) => Err(e),
    }
}

pub async fn pop_import_rows(
    db: &mut SqliteConnection,
    conversation_id: &str,
    input: &serde_json::Value,
) -> AppResult<String> {
    let mut tx = db.begin().await.map_err(AppError::DatabaseError)?;
    let result = pop_rows(&mut tx, conversation_id, input).await;
    match result {
        Ok(out) => {
            tx.commit().await.map_err(AppError::DatabaseError)?;
            Ok(out)
        }
        Err(e) => Err(e),
    }
}

async fn defer_rows(
    tx: &mut SqliteTransaction<'_>,
    conversation_id: &str,
    input: &serde_json::Value,
) -> AppResult<String> {
    const ACCEPTED_KEYS: [&str; 2] = ["reason", "payload"];
    let mut problems: Vec<String> = Vec::new();

    if let serde_json::Value::Object(map) = input {
        let unknown: Vec<&str> = map.keys().map(String::as_str).filter(|k| !ACCEPTED_KEYS.contains(k)).collect();
        if !unknown.is_empty() {
            problems.push(format!(
                "unknown input key(s): {} - accepted top-level keys: {}",
                unknown.join(", "),
                ACCEPTED_KEYS.join(", ")
            ));
        }
    } else {
        problems.push(format!("defer_import_rows input must be a JSON object, got {}", type_name_of(input)));
    }

    let reason = match input.get("reason") {
        None => {
            problems.push("`reason` is required and must state why the row is uncertain".to_string());
            None
        }
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => {
            problems.push("`reason` is required and must not be blank".to_string());
            None
        }
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(other) => {
            problems.push(format!("`reason` must be a string, got {}", type_name_of(other)));
            None
        }
    };

    // payload shape: {row: <wire object>, source_row: string, uncertainties: [string]}
    problems.extend(validate_defer_payload(input.get("payload")));
    if !problems.is_empty() {
        return Err(rejected("defer_import_rows", problems));
    }

    let reason = reason.expect("reason validated above");
    let payload = input.get("payload").expect("payload validated above");
    let id = uuid::Uuid::new_v4().to_string();
    let created_at = chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();
    // Generic bounds are not coercion sites, so bind the deref-coerced
    // connection once and use it for every statement on this transaction.
    let conn: &mut SqliteConnection = &mut *tx;
    sqlx::query!(
        "INSERT INTO import_deferred_rows (id, conversation_id, created_at, reason, payload) VALUES (?, ?, ?, ?, ?)",
        id,
        conversation_id,
        created_at,
        reason,
        payload.to_string()
    )
    .execute(&mut *conn)
    .await
    .map_err(AppError::DatabaseError)?;

    let held: i64 =
        sqlx::query_scalar!("SELECT COUNT(*) FROM import_deferred_rows WHERE conversation_id = ?", conversation_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(AppError::DatabaseError)?;

    serde_json::to_string(&serde_json::json!({
        "held": held,
    }))
    .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize defer result: {e}")))
}

fn validate_defer_payload(payload: Option<&serde_json::Value>) -> Vec<String> {
    const ACCEPTED_KEYS: [&str; 3] = ["row", "source_row", "uncertainties"];
    let mut problems = Vec::new();
    let Some(payload) = payload else {
        problems.push("`payload` is required for defer".to_string());
        return problems;
    };
    let Some(map) = payload.as_object() else {
        problems.push(format!("`payload` must be an object, got {}", type_name_of(payload)));
        return problems;
    };
    let unknown: Vec<&str> = map.keys().map(String::as_str).filter(|k| !ACCEPTED_KEYS.contains(k)).collect();
    if !unknown.is_empty() {
        problems.push(format!(
            "payload has unknown key(s): {} - accepted payload keys: {}",
            unknown.join(", "),
            ACCEPTED_KEYS.join(", ")
        ));
    }
    match map.get("row") {
        None => {
            problems.push("payload `row` is required and must be an object holding the raw wire fields".to_string())
        }
        Some(serde_json::Value::Object(_)) => {}
        Some(other) => problems.push(format!("payload `row` must be an object, got {}", type_name_of(other))),
    }
    match map.get("source_row") {
        None => problems.push("payload `source_row` is required and must be a non-blank string".to_string()),
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => {
            problems.push("payload `source_row` is required and must not be blank".to_string())
        }
        Some(serde_json::Value::String(_)) => {}
        Some(other) => problems.push(format!("payload `source_row` must be a string, got {}", type_name_of(other))),
    }
    match map.get("uncertainties") {
        None => problems.push("payload `uncertainties` is required and must be an array of strings".to_string()),
        Some(serde_json::Value::Array(items)) => {
            for (i, item) in items.iter().enumerate() {
                if !item.is_string() {
                    problems.push(format!("payload `uncertainties[{i}]` must be a string, got {}", type_name_of(item)));
                }
            }
        }
        Some(other) => problems.push(format!("payload `uncertainties` must be an array, got {}", type_name_of(other))),
    }
    problems
}

async fn pop_rows(
    tx: &mut SqliteTransaction<'_>,
    conversation_id: &str,
    input: &serde_json::Value,
) -> AppResult<String> {
    const ACCEPTED_KEYS: [&str; 1] = ["count"];
    let mut problems: Vec<String> = Vec::new();
    let mut count: Option<i64> = None;

    if let serde_json::Value::Object(map) = input {
        let unknown: Vec<&str> = map.keys().map(String::as_str).filter(|k| !ACCEPTED_KEYS.contains(k)).collect();
        if !unknown.is_empty() {
            problems.push(format!(
                "unknown input key(s): {} - accepted top-level keys: {}",
                unknown.join(", "),
                ACCEPTED_KEYS.join(", ")
            ));
        }
        match map.get("count") {
            None => problems.push("`count` is required and must be a positive integer".to_string()),
            Some(value) => match value.as_i64() {
                Some(n) if n > 0 => count = Some(n),
                Some(n) => problems.push(format!("`count` must be a positive integer, got {n}")),
                None => problems.push(format!("`count` must be a positive integer, got {value}")),
            },
        }
    } else {
        problems.push(format!("pop_import_rows input must be a JSON object, got {}", type_name_of(input)));
    }
    if !problems.is_empty() {
        return Err(rejected("pop_import_rows", problems));
    }
    let count = count.expect("count validated above");

    #[derive(sqlx::FromRow)]
    struct HeldRow {
        id: String,
        created_at: String,
        reason: String,
        payload: String,
    }
    let conn: &mut SqliteConnection = &mut *tx;
    let held = sqlx::query_as!(
        HeldRow,
        "SELECT id, CAST(created_at AS TEXT) AS created_at, reason, payload FROM import_deferred_rows WHERE conversation_id = ? ORDER BY created_at, rowid LIMIT ?",
        conversation_id,
        count
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(AppError::DatabaseError)?;

    for row in &held {
        sqlx::query!("DELETE FROM import_deferred_rows WHERE id = ?", row.id)
            .execute(&mut *conn)
            .await
            .map_err(AppError::DatabaseError)?;
    }

    let mut rows = Vec::with_capacity(held.len());
    for row in &held {
        let payload: serde_json::Value = serde_json::from_str(&row.payload).map_err(|e| {
            AppError::InternalError(anyhow::anyhow!("held row {} carries unparseable payload: {e}", row.id))
        })?;
        rows.push(serde_json::json!({
            "created_at": row.created_at,
            "reason": row.reason,
            "payload": payload,
        }));
    }
    serde_json::to_string(&serde_json::json!({
        "rows": rows,
    }))
    .map_err(|e| AppError::InternalError(anyhow::anyhow!("serialize pop result: {e}")))
}

fn type_name_of(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

fn rejected(tool: &str, problems: Vec<String>) -> AppError {
    AppError::ValidationError(format!(
        "{tool}: input rejected ({} problem(s)):\n{}",
        problems.len(),
        problems.join("\n")
    ))
}

const WALL_MARKERS: [&str; 6] =
    ["grecaptcha", "chk_captcha", "cf_chl_", "challenge-platform", "challenges.cloudflare.com", "cf-turnstile"];
// "too many requests" also occurs in legitimate job-posting prose, so it
// counts as a wall signal only when corroborated by WALL_CORROBORATORS.
const AMBIGUOUS_WALL_MARKER: &str = "too many requests";
const WALL_CORROBORATORS: [&str; 5] = ["429", "retry-after", "slow down", "try again later", "captcha"];

pub fn wall_markers_in(body: &str) -> Vec<&'static str> {
    let lower = body.to_lowercase();
    let mut markers: Vec<&'static str> = WALL_MARKERS.iter().copied().filter(|marker| lower.contains(marker)).collect();
    let ambiguous = lower.contains(AMBIGUOUS_WALL_MARKER);
    let corroborated = WALL_CORROBORATORS.iter().any(|corroborator| lower.contains(corroborator));
    if ambiguous && corroborated {
        markers.push(AMBIGUOUS_WALL_MARKER);
    }
    markers
}

pub const FETCH_BODY_CAP: usize = 2 * 1024 * 1024;

pub fn fetch_private_allowed() -> bool {
    match std::env::var("FETCH_ALLOW_PRIVATE") {
        Ok(value) => {
            let value = value.trim();
            !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
        }
        Err(_) => false,
    }
}

fn non_public_ip_reason(ip: std::net::IpAddr) -> Option<&'static str> {
    match ip {
        std::net::IpAddr::V4(ip) => {
            let octets = ip.octets();
            if ip.is_loopback() {
                return Some("loopback 127.0.0.0/8");
            }
            if octets[0] == 0 {
                return Some("this-network 0.0.0.0/8");
            }
            if octets[0] == 10 {
                return Some("private 10.0.0.0/8");
            }
            if octets[0] == 172 && (octets[1] & 0xF0) == 16 {
                return Some("private 172.16.0.0/12");
            }
            if octets[0] == 192 && octets[1] == 168 {
                return Some("private 192.168.0.0/16");
            }
            if octets[0] == 169 && octets[1] == 254 {
                return Some("link-local 169.254.0.0/16 (cloud metadata)");
            }
            if octets[0] == 100 && (octets[1] & 0xC0) == 64 {
                return Some("CGNAT 100.64.0.0/10");
            }
            if octets[0] == 198 && (octets[1] & 0xFE) == 18 {
                return Some("benchmarking 198.18.0.0/15");
            }
            if (224..=239).contains(&octets[0]) {
                return Some("multicast 224.0.0.0/4");
            }
            if octets[0] >= 240 {
                return Some("reserved 240.0.0.0/4 (includes broadcast)");
            }
            None
        }
        std::net::IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return non_public_ip_reason(std::net::IpAddr::V4(mapped));
            }
            if ip.is_loopback() {
                return Some("loopback ::1");
            }
            if ip.is_unspecified() {
                return Some("unspecified ::");
            }
            let segments = ip.segments();
            if (segments[0] & 0xFE00) == 0xFC00 {
                return Some("unique-local fc00::/7");
            }
            if (segments[0] & 0xFFC0) == 0xFE80 {
                return Some("link-local fe80::/10");
            }
            if (segments[0] & 0xFF00) == 0xFF00 {
                return Some("multicast ff00::/8");
            }
            None
        }
    }
}

pub fn fetch_url_denial(url: &str, allow_private: bool) -> Option<String> {
    let parsed = match url::Url::parse(url) {
        Ok(parsed) => parsed,
        Err(e) => return Some(format!("not a valid absolute URL: {e}")),
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Some(format!("scheme `{}` is not http/https", parsed.scheme()));
    }
    if allow_private {
        return None;
    }
    match parsed.host() {
        Some(url::Host::Ipv4(ip)) => non_public_ip_reason(std::net::IpAddr::V4(ip))
            .map(|reason| format!("host `{ip}` is a non-public address: {reason}")),
        Some(url::Host::Ipv6(ip)) => non_public_ip_reason(std::net::IpAddr::V6(ip))
            .map(|reason| format!("host `[{ip}]` is a non-public address: {reason}")),
        Some(url::Host::Domain(domain)) => {
            let domain = domain.trim_end_matches('.');
            if domain == "localhost" || domain.ends_with(".localhost") {
                Some(format!("host `{domain}` is a loopback hostname"))
            } else {
                None
            }
        }
        None => Some("URL has no host".to_string()),
    }
}

// Domain hosts can resolve to private addresses; reject non-public answers.
// DNS rebinding between this lookup and reqwest's own resolution is a known
// accepted gap.
async fn dns_denial(url: &str) -> AppResult<Option<String>> {
    let parsed =
        url::Url::parse(url).map_err(|e| AppError::InternalError(anyhow::anyhow!("fetch: re-parse {url}: {e}")))?;
    let Some(url::Host::Domain(domain)) = parsed.host() else {
        return Ok(None);
    };
    let domain = domain.to_string();
    let closure_domain = domain.clone();
    let resolved = tokio::task::spawn_blocking(move || -> Result<Vec<std::net::IpAddr>, String> {
        std::net::ToSocketAddrs::to_socket_addrs(&(closure_domain.as_str(), 0u16))
            .map(|addrs| addrs.map(|addr| addr.ip()).collect())
            .map_err(|e| format!("DNS resolution failed for host `{closure_domain}`: {e}"))
    })
    .await
    .map_err(|e| AppError::InternalError(anyhow::anyhow!("fetch: DNS lookup task failed: {e}")))?;
    let addrs = resolved.map_err(AppError::BadGateway)?;
    Ok(addrs.iter().find_map(|ip| {
        non_public_ip_reason(*ip).map(|reason| format!("host `{domain}` resolved to non-public address {ip}: {reason}"))
    }))
}

pub async fn read_body_bounded(mut response: reqwest::Response, url: &str) -> AppResult<String> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|e| AppError::BadGateway(format!("fetch: GET {url} body read failed: {e}")))?;
        let Some(chunk) = chunk else { break };
        buf.extend_from_slice(&chunk);
        if buf.len() > FETCH_BODY_CAP {
            return Err(AppError::BadGateway(format!(
                "fetch: GET {url} response body exceeded the {FETCH_BODY_CAP}-byte cap (buffered {} bytes before aborting)",
                buf.len()
            )));
        }
    }
    String::from_utf8(buf)
        .map_err(|e| AppError::BadGateway(format!("fetch: GET {url} response body is not valid UTF-8: {e}")))
}

pub async fn fetch(input: &serde_json::Value, state: &AppState, model_id: &str) -> AppResult<String> {
    let url = input
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::ValidationError("fetch requires a string `url`".to_string()))?;
    let purpose = input
        .get("purpose")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::ValidationError("fetch requires a string `purpose`".to_string()))?;
    let allow_private = fetch_private_allowed();
    if let Some(reason) = fetch_url_denial(url, allow_private) {
        return Err(AppError::ValidationError(format!("fetch: URL {url:?} rejected: {reason}")));
    }
    if !allow_private {
        if let Some(reason) = dns_denial(url).await? {
            return Err(AppError::ValidationError(format!("fetch: URL {url:?} rejected: {reason}")));
        }
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("fetch: build HTTP client: {e}")))?;
    let response =
        client.get(url).send().await.map_err(|e| AppError::BadGateway(format!("fetch: GET {url} failed: {e}")))?;
    let status = response.status().as_u16();
    let body = read_body_bounded(response, url).await?;

    let walled = !wall_markers_in(&body).is_empty();
    let non_2xx = !(200..300).contains(&status);
    if walled || non_2xx {
        return Err(wall_error(non_2xx.then_some(status)));
    }

    let values = std::collections::HashMap::from([("purpose".to_string(), purpose.to_string())]);
    let system_content = crate::llm::template::resolve(&state.fetch_prompt, &values)
        .map_err(|e| AppError::InternalError(anyhow::anyhow!("fetch-prompt.txt: {e}")))?;
    let messages = vec![
        crate::llm::Message {
            role: crate::llm::MessageRole::System,
            content: vec![crate::content::ContentBlock::Text { text: system_content }],
            source_id: None,
        },
        crate::llm::Message {
            role: crate::llm::MessageRole::User,
            content: vec![crate::content::ContentBlock::Text { text: body }],
            source_id: None,
        },
    ];
    let turn = crate::llm::call_llm(
        &state.client,
        crate::llm::LlmCallParams {
            provider_type: state.provider_type,
            api_key: &state.api_key,
            base_url: &state.api_url,
            chat_path: state.chat_path(),
            model: model_id,
            messages: &messages,
            tools: &[],
            generate_reasoning: false,
            max_completion_tokens: state.max_completion_tokens,
            thinking_budget_tokens: state.thinking_budget_tokens,
            cache_ttl: crate::llm::CacheTtl::Off,
            branch_points: &[],
            started_relay: None,
        },
    )
    .await?;
    let text = strip_outer_code_fence(&turn.text());
    if declares_extractor_wall(&text) {
        return Err(wall_error(extractor_reported_status(&text)));
    }
    Ok(text)
}

pub fn strip_outer_code_fence(text: &str) -> String {
    let mut lines = text.split('\n');
    let first = lines.next().unwrap_or_default();
    if !first.starts_with("```") {
        return text.to_string();
    }
    let rest: Vec<&str> = lines.collect();
    let Some(close) = rest.iter().rposition(|line| !line.trim().is_empty()) else {
        return text.to_string();
    };
    if rest[close].trim_end() != "```" {
        return text.to_string();
    }
    rest[..close].join("\n")
}

pub fn declares_extractor_wall(text: &str) -> bool {
    let Some(idx) = text.find("\"wall_detected\"") else {
        return false;
    };
    if !text[..idx].trim_end().ends_with('{') {
        return false;
    }
    let after_key = text[idx + "\"wall_detected\"".len()..].trim_start();
    let Some(value) = after_key.strip_prefix(':') else {
        return false;
    };
    value.trim_start().starts_with("true")
}

/// Deliberately minimal and uniform: embedding extractor output here would invite
/// the import model to dwell on the wall instead of deferring the row and moving on
/// (exception to the raw-errors policy).
pub fn wall_error(status: Option<u16>) -> AppError {
    match status {
        Some(status) => AppError::BadGateway(format!("fetch: wall hit (HTTP {status})")),
        None => AppError::BadGateway("fetch: wall hit".to_string()),
    }
}

pub fn extractor_reported_status(output: &str) -> Option<u16> {
    let bytes = output.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i - start == 3 && (b'1'..=b'5').contains(&bytes[start]) {
            if let Some(status) = std::str::from_utf8(&bytes[start..i]).ok().and_then(|s| s.parse::<u16>().ok()) {
                return Some(status);
            }
        }
    }
    if output.to_lowercase().contains(AMBIGUOUS_WALL_MARKER) {
        return Some(429);
    }
    None
}
