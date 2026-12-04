//! DB history → canonical provider messages for LLM consumption.

use crate::content::{system_notice, ContentBlock};
use crate::error::AppError;

use super::{Message, MessageRole};

/// The insight kind notice — a DB-stored synthetic-role message sitting right
/// after the FIRST user message of an insight conversation (`conversations.kind
/// == 'insight'`).
///
/// The const holds the BODY only; [`system_notice`] applies the
/// `[System notice]` preamble (the single owner of it), so the FULL rendered
/// notice is `[System notice] This conversation was started from the Insights
/// page.`. Informational only — no directive: the standard system prompt is
/// unchanged for every kind.
pub const INSIGHT_KIND_NOTICE: &str = "This conversation was started from the Insights page.";

/// One node of the shaped history: a DB message (id + role string) with its
/// regrouped blocks. `id` is `None` for the transient splices (the insight
/// kind notice on the creation request), which have no DB row yet.
#[derive(Clone)]
pub struct ShapedMessage {
    pub id: Option<String>,
    pub role: String,
    pub blocks: Vec<ContentBlock>,
}

/// Build a messages array for LLM consumption.
///
/// Prepends a system message — the startup-loaded `system-prompt.txt` resolved
/// with `{{user_background}}` (the DB background) — if non-empty, then appends
/// all history nodes. If `trailing_user_message` is provided, it is appended
/// as the final user message.
///
/// `history` carries (id, role, blocks) per node; the blocks already encode
/// the full message, so they drive the LLM body. `id` becomes the wire
/// message's `source_id` (the cache marker plan's DB→wire correlation).
///
/// Role mapping (history role string → provider `MessageRole`):
///  - "system"    → System
///  - "user"      → User
///  - "assistant" → Assistant
///  - "tool_use"    → Assistant (the C node: the assistant's tool-call turn)
///  - "tool_result" → User      (the R node: the tool result fed back)
///  - "synthetic"   → Synthetic
///
/// build_messages is the ONLY place where role-specific (tool_use/tool_result/
/// synthetic) DB rows are converted to provider roles; everything downstream
/// sees plain provider roles.
pub async fn build_messages(
    state: &std::sync::Arc<crate::db::AppState>,
    history: &[ShapedMessage],
    trailing_user_message: Option<&str>,
) -> Result<Vec<Message>, AppError> {
    let mut messages = Vec::new();

    let user_bg = crate::db::load_user_background(state).await?;
    let values = std::collections::HashMap::from([("user_background".to_string(), user_bg)]);
    let system_text = crate::llm::template::resolve(&state.system_prompt, &values)
        .map_err(|e| crate::error::AppError::InternalError(anyhow::anyhow!("system-prompt.txt: {e}")))?;
    if !system_text.is_empty() {
        messages.push(Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text { text: system_text }],
            source_id: None,
        });
    }

    for h in history {
        let msg_role = match h.role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool_use" => MessageRole::Assistant,
            "tool_result" => MessageRole::User,
            // Distinct canonical wire role, not the model's own prior output:
            // when the notice read as an assistant turn, the model echoed its
            // `[System notice]` markers verbatim and emitted degenerate (empty
            // / thinking-only) responses.
            "synthetic" => MessageRole::Synthetic,
            other => return Err(AppError::InternalError(anyhow::anyhow!("unknown role in history: {other}"))),
        };
        messages.push(Message { role: msg_role, content: h.blocks.clone(), source_id: h.id.clone() });
    }

    if let Some(text) = trailing_user_message {
        messages.push(Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text { text: text.to_string() }],
            source_id: None,
        });
    }

    // No repositioning: the wire is rendered in the order the history (the DB
    // tree) supplies. A synthetic notice is a run-boundary marker inserted
    // mid-tree, always with the shape U -> N -> head (its parent is a U node
    // and the run head hangs off it), so its slot is a DB insert-order
    // property established by chat.rs / branching.rs, not something
    // build_messages guarantees.
    Ok(coalesce_consecutive_synthetic(messages))
}

/// Merge runs of >=2 CONSECUTIVE Synthetic messages (adjacent in the rendered
/// `messages` vector) into a single Synthetic whose Text body is each member's
/// body joined with `"\n\n"`.
///
/// Why: providers reject two ADJACENT synthetic notices on the wire, so such a
/// run is illegal as separate wire messages and must be collapsed to one. Each
/// notice body already carries its own `[System notice]` prefix, preserved
/// verbatim in the joined text.
fn coalesce_consecutive_synthetic(messages: Vec<Message>) -> Vec<Message> {
    let mut out = Vec::with_capacity(messages.len());
    let mut i = 0;
    while i < messages.len() {
        if messages[i].role == MessageRole::Synthetic {
            let mut j = i;
            while j < messages.len() && messages[j].role == MessageRole::Synthetic {
                j += 1;
            }
            let mergeable =
                (j - i) >= 2 && messages[i..j].iter().all(|m| matches!(&m.content[..], [ContentBlock::Text { .. }]));
            if mergeable {
                let joined = messages[i..j]
                    .iter()
                    .map(|m| match &m.content[0] {
                        ContentBlock::Text { text } => text.clone(),
                        _ => unreachable!("mergeable synthetic run guarantees a single Text block"),
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                // The merged message carries the FIRST merged node's id (the
                // marker plan correlates a branch-point run onto the wire via a
                // node-id SET, so the coalesced id stays in the set).
                out.push(Message {
                    role: MessageRole::Synthetic,
                    content: vec![ContentBlock::Text { text: joined }],
                    source_id: messages[i].source_id.clone(),
                });
            } else {
                out.extend(messages[i..j].iter().cloned());
            }
            i = j;
        } else {
            out.push(messages[i].clone());
            i += 1;
        }
    }
    out
}

/// Transient creation-case splice: for an insight conversation's FIRST
/// (creation) request, insert the kind notice into `shaped` right after the
/// FIRST user message, so the model sees it as a system-delivered note (wire
/// role `synthetic`), never as its own prior output.
///
/// Why transient: the kind notice is a REAL DB row (house policy — the DB is
/// as close to the wire as possible), inserted in the write transaction AFTER
/// the LLM call succeeds. At creation-request time the row does not yet exist,
/// so that request cannot render it from the DB and must splice it here; every
/// SUBSEQUENT request (chat or branch) renders the notice from the persisted
/// row via [`build_messages`] — this splice is NOT called there. No-op for
/// every kind other than `'insight'`.
///
/// A `shaped` without any user message is a caller bug — rejected loudly,
/// never defaulted.
pub fn insert_insight_kind_notice(shaped: &mut Vec<ShapedMessage>, kind: &str) -> Result<(), AppError> {
    if kind != "insight" {
        return Ok(());
    }
    let first_user = shaped.iter().position(|h| h.role == "user").ok_or_else(|| {
        AppError::InternalError(anyhow::anyhow!(
            "insight kind notice: no user message in the shaped history to anchor after"
        ))
    })?;
    shaped.insert(
        first_user + 1,
        ShapedMessage {
            // No DB row yet: the kind notice is persisted after the LLM call.
            id: None,
            role: "synthetic".to_string(),
            blocks: vec![ContentBlock::Text { text: system_notice(INSIGHT_KIND_NOTICE) }],
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::db::ProviderType;
    use serde_json::json;

    use crate::llm::anthropic::anthropic_body;
    use crate::llm::openai::openai_messages_for;

    #[tokio::test]
    async fn synthetic_role_renders_distinct_in_tree_order() {
        let in_memory = || sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:");
        let db = in_memory().await.expect("failed to open in-memory sqlite pool");
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&db)
            .await
            .expect("failed to create user_background table");
        let db_ro = in_memory().await.expect("failed to open in-memory sqlite pool");
        let state = std::sync::Arc::new(crate::db::AppState {
            db,
            db_ro,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            system_prompt: String::new(),
            derive_prompt: String::new(),
            inclusion_prompt: String::new(),
            default_model: None,
            generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
            tools: Vec::new(),
        });

        let history: Vec<ShapedMessage> = vec![
            sh(None, "assistant", "assistant leaf"),
            sh(None, "user", "new user turn"),
            sh(None, "synthetic", "staleness notice"),
        ];

        let msgs = build_messages(&state, &history, None).await.expect("build_messages failed");

        let roles: Vec<MessageRole> = msgs.iter().map(|m| m.role).collect();
        assert_eq!(
            &roles[..],
            &[MessageRole::Assistant, MessageRole::User, MessageRole::Synthetic],
            "synthetic must be a distinct wire role positioned after the trailing user turn (chat: A, U, N)"
        );

        let branch_history: Vec<ShapedMessage> =
            vec![sh(None, "user", "user turn"), sh(None, "synthetic", "staleness notice")];

        let branch_msgs = build_messages(&state, &branch_history, None).await.expect("build_messages failed");

        let branch_roles: Vec<MessageRole> = branch_msgs.iter().map(|m| m.role).collect();
        assert_eq!(
            &branch_roles[..],
            &[MessageRole::User, MessageRole::Synthetic],
            "synthetic must be a distinct wire role and the branch-flow wire must end on the notice (branch: U, N)"
        );
    }

    #[tokio::test]
    async fn insight_kind_inserts_synthetic_notice_after_first_user_message() {
        let in_memory = || sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:");
        let db = in_memory().await.expect("failed to open in-memory sqlite pool");
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&db)
            .await
            .expect("failed to create user_background table");
        let state = std::sync::Arc::new(crate::db::AppState {
            db,
            db_ro: in_memory().await.expect("failed to open in-memory sqlite pool"),
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            system_prompt: "BASE PROMPT".to_string(),
            derive_prompt: String::new(),
            inclusion_prompt: String::new(),
            default_model: None,
            generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
            tools: Vec::new(),
        });

        let base_shaped: Vec<ShapedMessage> = vec![
            sh(None, "user", "first user message"),
            sh(None, "assistant", "assistant reply"),
            sh(None, "user", "new user turn"),
        ];

        fn system_text(msgs: &[Message]) -> &str {
            match &msgs[0] {
                Message { role: MessageRole::System, content, .. } => match &content[0] {
                    ContentBlock::Text { text } => text.as_str(),
                    _ => panic!("expected a text block in the system message"),
                },
                _ => panic!("expected the first message to be the System prefix"),
            }
        }

        let mut insight_shaped = base_shaped.clone();
        insert_insight_kind_notice(&mut insight_shaped, "insight").expect("insert_insight_kind_notice failed");
        let insight_msgs = build_messages(&state, &insight_shaped, None).await.expect("build_messages failed");
        assert_eq!(insight_msgs.len(), 5, "insight: system prefix + 3 history entries + the inserted notice");
        assert!(matches!(insight_msgs[1].role, MessageRole::User), "the first user message stays second on the wire");
        let notice = &insight_msgs[2];
        assert!(
            matches!(notice.role, MessageRole::Synthetic),
            "the kind notice is a distinct synthetic wire role (never the model's own output)"
        );
        assert_eq!(
            notice.content,
            vec![ContentBlock::Text { text: system_notice(INSIGHT_KIND_NOTICE) }],
            "the notice carries exactly the prefixed kind-notice text ([System notice] …)"
        );
        assert!(matches!(insight_msgs[3].role, MessageRole::Assistant), "the assistant reply follows the notice");
        assert!(matches!(insight_msgs[4].role, MessageRole::User), "the trailing user turn stays last");

        let mut chat_shaped = base_shaped.clone();
        insert_insight_kind_notice(&mut chat_shaped, "chat").expect("insert_insight_kind_notice failed");
        let chat_msgs = build_messages(&state, &chat_shaped, None).await.expect("build_messages failed");
        assert_eq!(chat_msgs.len(), 4, "chat: system prefix + 3 history entries, no notice");
        assert!(
            !chat_msgs.iter().any(|m| matches!(m.role, MessageRole::Synthetic)),
            "chat kind must not carry a synthetic notice"
        );

        assert_eq!(
            system_text(&insight_msgs),
            system_text(&chat_msgs),
            "the standard system prompt is byte-identical for both kinds"
        );
        assert_eq!(
            system_text(&chat_msgs),
            "BASE PROMPT",
            "the standard prompt is unchanged (no notice line appended)"
        );

        let empty_db = in_memory().await.expect("failed to open in-memory sqlite pool");
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&empty_db)
            .await
            .expect("failed to create user_background table");
        let empty_state = std::sync::Arc::new(crate::db::AppState {
            db: empty_db,
            db_ro: in_memory().await.expect("failed to open in-memory sqlite pool"),
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            system_prompt: String::new(),
            derive_prompt: String::new(),
            inclusion_prompt: String::new(),
            default_model: None,
            generations: std::sync::Arc::new(crate::generation::GenerationRegistry::new()),
            tools: Vec::new(),
        });
        let mut empty_shaped = base_shaped.clone();
        insert_insight_kind_notice(&mut empty_shaped, "insight").expect("insert_insight_kind_notice failed");
        let edge_msgs = build_messages(&empty_state, &empty_shaped, None).await.expect("build_messages failed");
        assert_eq!(edge_msgs.len(), 4, "empty prompt: no System prefix, but the notice is still present");
        assert!(matches!(edge_msgs[0].role, MessageRole::User), "no System prefix when the prompt is empty");
        assert!(
            matches!(edge_msgs[1].role, MessageRole::Synthetic),
            "the notice must reach the model even with an empty prompt"
        );
    }

    #[test]
    fn insight_kind_notice_without_user_message_is_an_error() {
        let mut shaped: Vec<ShapedMessage> = vec![sh(None, "assistant", "assistant only")];
        let err = insert_insight_kind_notice(&mut shaped, "insight")
            .expect_err("an insight kind with no user message must be rejected");
        assert!(
            matches!(err, AppError::InternalError(_)),
            "the missing anchor is an internal error, not a validation error: {err:?}"
        );
    }

    #[test]
    fn synthetic_role_wire_rendering_is_provider_specific() {
        let notice_text = "[System notice] Application data changed since you last saw it:";
        let notice = Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text { text: notice_text.to_string() }],
            source_id: None,
        };

        let msgs = vec![
            Message {
                role: MessageRole::User,
                content: vec![ContentBlock::Text { text: "new user turn".to_string() }],
                source_id: None,
            },
            notice,
        ];
        let body = anthropic_body("mock-model", &msgs, &[], false, crate::llm::cache::CacheTtl::Off, &[]);
        let wire = body["messages"].as_array().expect("messages array");
        assert_eq!(wire.len(), 2, "the notice stays a single wire message");
        assert_eq!(
            wire[1],
            json!({
                "role": "system",
                "content": [{ "type": "text", "text": notice_text }]
            }),
            "Anthropic must render the synthetic notice as an in-array role:\"system\" message, positioned last"
        );

        let notice = Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text { text: notice_text.to_string() }],
            source_id: None,
        };
        let wire = openai_messages_for(notice.role, &notice.content).expect("openai wire");
        assert_eq!(
            wire,
            vec![json!({ "role": "user", "content": notice_text })],
            "OpenAI must render the synthetic notice as a plain role:\"user\" text message"
        );
    }

    fn sh(id: Option<&str>, role: &str, text: &str) -> ShapedMessage {
        ShapedMessage {
            id: id.map(|s| s.to_string()),
            role: role.to_string(),
            blocks: vec![ContentBlock::Text { text: text.to_string() }],
        }
    }
    fn synth(text: &str) -> Message {
        Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text { text: text.to_string() }],
            source_id: None,
        }
    }
    fn user(text: &str) -> Message {
        Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text { text: text.to_string() }],
            source_id: None,
        }
    }
    fn asst(text: &str) -> Message {
        Message {
            role: MessageRole::Assistant,
            content: vec![ContentBlock::Text { text: text.to_string() }],
            source_id: None,
        }
    }
    fn text_of(m: &Message) -> String {
        match &m.content[0] {
            ContentBlock::Text { text } => text.clone(),
            _ => panic!("expected a Text block, got {:?}", m.content),
        }
    }

    #[test]
    fn isolated_mid_run_synthetic_stays_distinct() {
        let n_trunc = "[System notice] truncated — continue";
        let input = vec![asst("assistant leaf (A_trunc)"), synth(n_trunc), asst("continuation (A_continuation)")];

        let out = coalesce_consecutive_synthetic(input);

        assert_eq!(out.len(), 3, "a lone mid-run Synthetic must not change the entry count");
        let synthetic_count = out.iter().filter(|m| matches!(m.role, MessageRole::Synthetic)).count();
        assert_eq!(synthetic_count, 1, "the mid-run Synthetic stays a single, distinct entry");
        assert!(matches!(out[0].role, MessageRole::Assistant));
        assert!(
            matches!(out[1].role, MessageRole::Synthetic),
            "the notice keeps its position between the two assistants"
        );
        assert_eq!(text_of(&out[1]), n_trunc, "the notice text is emitted verbatim (not merged)");
        assert!(matches!(out[2].role, MessageRole::Assistant));
    }

    #[test]
    fn stacked_synthetic_notices_merge_into_one() {
        let n1 = "[System notice] Application data changed since you last saw it:";
        let n2 = "[System notice] Your previous response was truncated by the token limit.";
        let input = vec![user("user turn"), synth(n1), synth(n2), asst("assistant reply")];

        let out = coalesce_consecutive_synthetic(input);

        assert_eq!(out.len(), 3, "the two stacked notices collapse to one entry (U, N, A)");
        assert!(matches!(out[0].role, MessageRole::User), "the leading User stays first");
        let synthetic_count = out.iter().filter(|m| matches!(m.role, MessageRole::Synthetic)).count();
        assert_eq!(synthetic_count, 1, "exactly ONE Synthetic remains between the User and the Assistant");
        assert!(matches!(out[1].role, MessageRole::Synthetic));
        assert_eq!(
            text_of(&out[1]),
            format!("{n1}\n\n{n2}"),
            "the merged body joins both notices with a blank line, preserving each [System notice] prefix"
        );
        assert!(matches!(out[2].role, MessageRole::Assistant), "the Assistant follows the merged notice");
    }

    #[test]
    fn single_trailing_synthetic_is_left_distinct() {
        let n = "[System notice] Application data changed since you last saw it:";
        let input = vec![asst("assistant"), user("new user turn"), synth(n)];

        let out = coalesce_consecutive_synthetic(input);

        assert_eq!(out.len(), 3, "a lone trailing Synthetic does not change the entry count");
        assert!(matches!(out[2].role, MessageRole::Synthetic), "the trailing notice stays last and distinct");
        assert_eq!(text_of(&out[2]), n, "the trailing notice text is emitted verbatim");
    }
}
