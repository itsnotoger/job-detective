//! DB history → canonical messages: `build_messages`, the ONLY place where
//! role-specific (tool_use / tool_result / synthetic) DB rows are converted
//! to provider `MessageRole`s.

use crate::content::{ContentBlock, system_notice};
use crate::error::AppError;

use super::{Message, MessageRole};

/// (plan 0089 D1 v3) The insight kind notice — a DB-stored synthetic-role
/// message sitting right after the FIRST user message of an insight
/// conversation (`conversations.kind == 'insight'`).
///
/// D7 divergence: the const holds the BODY only; [`system_notice`] applies the
/// `[System notice]` preamble (the single owner of it), so the FULL rendered
/// notice is `[System notice] This conversation was started from the Insights
/// page.`. Informational only — no directive. The standard system prompt is
/// unchanged for every kind: insight conversations also do regular detective
/// work.
///
/// Persistence: inserted ONCE, at conversation creation, in the write
/// transaction after the LLM call succeeds (divergence E) — the 0043 chat-flow
/// notice shape (parent = root U, variant 1, run_id NULL, bvcv 0); the first
/// run head hangs off it. The creation REQUEST splices it transiently
/// ([`insert_insight_kind_notice`]) because the row doesn't exist yet at
/// request time; every SUBSEQUENT request (chat or branch) renders it from the
/// DB row via [`build_messages`].
pub const INSIGHT_KIND_NOTICE: &str = "This conversation was started from the Insights page.";

/// Build a messages array for LLM consumption.
///
/// Prepends a system message (system prompt + user background) if non-empty,
/// then appends all history pairs. If `trailing_user_message` is provided,
/// it is appended as the final user message.
///
/// `history` carries `(role, content_type, blocks)` per message. `content_type`
/// is the DB discriminator (carried for fidelity / Phase-2 validation); the
/// blocks already encode the full message, so they drive the LLM body.
///
/// Role mapping (history role string → provider `MessageRole`):
///  - "system"    → System
///  - "user"      → User
///  - "assistant" → Assistant
///  - "tool_use"    → Assistant (the C node: the assistant's tool-call turn)
///  - "tool_result" → User      (the R node: the tool result fed back)
///  - "synthetic"   → Synthetic (a DISTINCT canonical wire role — 0081
///                                follow-up. Provider specialization decides
///                                the wire rendering: Anthropic → `system`,
///                                OpenAI → `user`. Two sources, both REAL DB
///                                rows: the 0043 staleness notice, inserted
///                                after the TRAILING user turn (the last wire
///                                entry in both flows: chat [.., A, U, N];
///                                branch [.., U, N]); and the 0089 D1 insight
///                                kind notice, a DB-stored row inserted after
///                                the FIRST user message at creation (parent =
///                                root U) — see [`INSIGHT_KIND_NOTICE`]. Both
///                                are rendered in `shaped`'s (= the DB
///                                tree's) order, no repositioning.)
///
/// build_messages is the ONLY place where role-specific (tool_use/tool_result/
/// synthetic) DB rows are converted to provider roles (tool_use→Assistant,
/// tool_result→User, synthetic→Synthetic); everything downstream sees plain
/// provider roles. It renders in the order the history (the DB tree) supplies
/// — the notice's position is a DB insert-order property (chat.rs /
/// branching.rs insert it after the trailing user turn), NOT a render-time
/// transform.
pub async fn build_messages(
    state: &std::sync::Arc<crate::db::AppState>,
    history: &[(String, String, Vec<ContentBlock>)],
    trailing_user_message: Option<&str>,
) -> Result<Vec<Message>, AppError> {
    let mut messages = Vec::new();

    // Prepend system prompt (with user background appended) if non-empty.
    let mut system_text = state.system_prompt.clone();
    let user_bg = crate::db::load_user_background(state).await?;
    if !user_bg.is_empty() {
        system_text.push_str("\n\nUser Background:\n");
        system_text.push_str(&user_bg);
    }
    if !system_text.is_empty() {
        messages.push(Message {
            role: MessageRole::System,
            content: vec![ContentBlock::Text { text: system_text }],
        });
    }

    // Append conversation history. Roles are written only by the backend
    // ("user"/"assistant"/"tool_use"/"tool_result" per the plan 0050
    // two-axis model, plus "synthetic" for 0043 staleness notices);
    // anything else is data corruption, not a client
    // error — reject it instead of defaulting.
    for (role, _content_type, blocks) in history {
        let msg_role = match role.as_str() {
            "system" => MessageRole::System,
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool_use" => MessageRole::Assistant,
            "tool_result" => MessageRole::User,
            // 0043 staleness notice: a `synthetic` node is transparent
            // internally but a DISTINCT canonical wire role (0081 follow-up):
            // it must not read as the model's own prior output (0078 F3 saw
            // the model echo the notice's markers verbatim and emit degenerate
            // empty/thinking-only responses). Provider specialization decides
            // the wire rendering (Anthropic → `system`, OpenAI → `user`).
            // The notice is rendered in the DB tree's order — it is inserted
            // after the trailing user turn (chat.rs / branching.rs), so it is
            // the LAST wire entry in BOTH flows (chat: A, U, N; branch: U, N)
            // and generation stays well-formed.
            "synthetic" => MessageRole::Synthetic,
            other => {
                return Err(AppError::InternalError(anyhow::anyhow!(
                    "unknown role in history: {other}"
                )))
            }
        };
        messages.push(Message {
            role: msg_role,
            content: blocks.clone(),
        });
    }

    // Append optional trailing user message (for new chat turns).
    if let Some(text) = trailing_user_message {
        messages.push(Message {
            role: MessageRole::User,
            content: vec![ContentBlock::Text {
                text: text.to_string(),
            }],
        });
    }

    // No repositioning: the wire is rendered in the order the history (the DB
    // tree) supplies. A synthetic notice is a run-boundary marker inserted
    // mid-tree, always with the shape U -> N -> head (its parent is a U node
    // and the run head hangs off it: the insight kind notice under the root U,
    // the staleness notice under the new U). It is NOT last (the head follows
    // it), so its slot is a DB insert-order property established by chat.rs /
    // branching.rs, not something build_messages guarantees — build_messages
    // renders the notice verbatim in tree order, with no render-time transform.

    Ok(messages)
}

/// (plan 0089 D1 v3) Transient creation-case splice: for an insight
/// conversation's FIRST (creation) request, insert the kind notice into
/// `shaped` right after the FIRST user message — the model sees it as a
/// system-delivered note (wire role `synthetic`, rendered per-provider exactly
/// like the staleness notice), never as the model's own prior output.
///
/// Why transient (documented divergence): the kind notice is a REAL DB row
/// (house policy — the DB is as close to the wire as possible), inserted in
/// the write transaction AFTER the LLM call succeeds (divergence E). At
/// request time the row does not yet exist, so the creation request cannot
/// render it from the DB and must splice it here instead. Every SUBSEQUENT
/// request (chat or branch) renders the notice from the persisted row via
/// [`build_messages`] — this splice is NOT called there. No-op for every kind
/// other than `'insight'` — a chat-kind request is byte-identical.
///
/// The single production call site is chat.rs's CREATION path, which pushes
/// the new user turn before calling, so `shaped` always carries at least one
/// user message here; a `shaped` without any user message is a caller bug —
/// rejected loudly, never defaulted.
pub fn insert_insight_kind_notice(
    shaped: &mut Vec<(String, String, Vec<ContentBlock>)>,
    kind: &str,
) -> Result<(), AppError> {
    if kind != "insight" {
        return Ok(());
    }
    let first_user = shaped
        .iter()
        .position(|(role, _, _)| role == "user")
        .ok_or_else(|| {
            AppError::InternalError(anyhow::anyhow!(
                "insight kind notice: no user message in the shaped history to anchor after"
            ))
        })?;
    shaped.insert(
        first_user + 1,
        (
            "synthetic".to_string(),
            "text".to_string(),
            vec![ContentBlock::Text {
                text: system_notice(INSIGHT_KIND_NOTICE),
            }],
        ),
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

    /// (plan 0043, Inc 1; flipped by 0081; distinct-role re-pin, 0081
    /// follow-up) The `synthetic` role — the staleness-notice node,
    /// transparent internally — must map to the DISTINCT
    /// `MessageRole::Synthetic` in `build_messages`, rendered in the DB tree's
    /// order (NO render-time repositioning — the notice's position is a DB
    /// insert-order property, established by chat.rs / branching.rs). The
    /// load-bearing invariant holds in BOTH flows: the notice lands AFTER the
    /// trailing user turn, so the wire ends on it and generation stays
    /// well-formed, and the provider decides the notice's wire rendering
    /// (Anthropic → `system`, OpenAI → `user`) with IDENTICAL message order.
    /// Chat flow (assistant leaf → new user turn → notice) yields wire roles
    /// `[.., Assistant, User, Synthetic]`; branch flow (user turn → notice →
    /// generation) yields `[.., User, Synthetic]`. The fixtures SUPPLY the DB
    /// order; `build_messages` renders it verbatim. The notice must not read
    /// as the model's own prior output (0078 F3).
    #[tokio::test]
    async fn synthetic_role_renders_distinct_in_tree_order() {
        // build_messages → load_user_background performs a real query
        // (`SELECT content FROM user_background WHERE key = 'default'` on
        // `state.db`), so the test builds an AppState from in-memory sqlite
        // pools (tools.rs `test_state` pattern) with the `user_background`
        // table created EMPTY — no .env, no ./data. Empty background + empty
        // system prompt ⇒ build_messages can never emit a System prefix here.
        let in_memory = || {
            sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect("sqlite::memory:")
        };
        let db = in_memory()
            .await
            .expect("failed to open in-memory sqlite pool");
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&db)
            .await
            .expect("failed to create user_background table");
        let db_ro = in_memory()
            .await
            .expect("failed to open in-memory sqlite pool");
        let state = std::sync::Arc::new(crate::db::AppState {
            db,
            db_ro,
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            // Empty system prompt + empty (in-memory) user background: no
            // System prefix is possible, so the assertions below pin the
            // full role vectors directly.
            system_prompt: String::new(),
            default_model: None,
        });

        // assistant leaf → new user turn → synthetic notice (the 0081
        // follow-up DB order: A_leaf → U_new → N). build_messages renders
        // this verbatim — no repositioning.
        let history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "assistant".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "assistant leaf".to_string(),
                }],
            ),
            (
                "user".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "new user turn".to_string(),
                }],
            ),
            (
                "synthetic".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "staleness notice".to_string(),
                }],
            ),
        ];

        let msgs = build_messages(&state, &history, None)
            .await
            .expect("build_messages failed");

        let roles: Vec<MessageRole> = msgs.iter().map(|m| m.role).collect();
        // No System prefix is possible (empty system prompt + empty
        // in-memory background), so pin the FULL role vector exactly.
        assert_eq!(
            &roles[..],
            &[MessageRole::Assistant, MessageRole::User, MessageRole::Synthetic],
            "synthetic must be a distinct wire role positioned after the trailing user turn (chat: A, U, N)"
        );

        // Branch flow: user turn → synthetic notice → generation (no trailing
        // user turn). The wire ends on the synthetic notice here too —
        // immediately after the user turn, so the shape is [.., User, N].
        let branch_history: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "user".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "user turn".to_string(),
                }],
            ),
            (
                "synthetic".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "staleness notice".to_string(),
                }],
            ),
        ];

        let branch_msgs = build_messages(&state, &branch_history, None)
            .await
            .expect("build_messages failed");

        let branch_roles: Vec<MessageRole> = branch_msgs
            .iter()
            .map(|m| m.role)
            .collect();
        assert_eq!(
            &branch_roles[..],
            &[MessageRole::User, MessageRole::Synthetic],
            "synthetic must be a distinct wire role and the branch-flow wire must end on the notice (branch: U, N)"
        );
    }

    /// (plan 0089 D1) An insight conversation gets the notice
    /// ([`INSIGHT_KIND_NOTICE`]) as a SYNTHETIC message right after the FIRST
    /// user message (ephemeral — shaped-level, never persisted); a chat-kind
    /// conversation's request carries no notice at all. The standard system
    /// prompt is byte-identical for both kinds.
    #[tokio::test]
    async fn insight_kind_inserts_synthetic_notice_after_first_user_message() {
        let in_memory = || {
            sqlx::sqlite::SqlitePoolOptions::new()
                .max_connections(1)
                .connect("sqlite::memory:")
        };
        let db = in_memory()
            .await
            .expect("failed to open in-memory sqlite pool");
        sqlx::query("CREATE TABLE user_background (key TEXT PRIMARY KEY NOT NULL, content TEXT NOT NULL DEFAULT '')")
            .execute(&db)
            .await
            .expect("failed to create user_background table");
        let state = std::sync::Arc::new(crate::db::AppState {
            db,
            db_ro: in_memory()
                .await
                .expect("failed to open in-memory sqlite pool"),
            api_key: "test".to_string(),
            api_url: "http://localhost:1234".to_string(),
            provider_type: ProviderType::Mock,
            client: reqwest::Client::new(),
            system_prompt: "BASE PROMPT".to_string(),
            default_model: None,
        });

        // Two-turn shaped history in the chat-flow shape: the first user
        // message, its assistant reply, and the trailing new user turn.
        let base_shaped: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "user".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "first user message".to_string(),
                }],
            ),
            (
                "assistant".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "assistant reply".to_string(),
                }],
            ),
            (
                "user".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "new user turn".to_string(),
                }],
            ),
        ];

        fn system_text(msgs: &[Message]) -> &str {
            match &msgs[0] {
                Message {
                    role: MessageRole::System,
                    content,
                } => match &content[0] {
                    ContentBlock::Text { text } => text.as_str(),
                    _ => panic!("expected a text block in the system message"),
                },
                _ => panic!("expected the first message to be the System prefix"),
            }
        }

        // kind 'insight': a Synthetic notice lands right after the FIRST user
        // message — wire order [System, U0, N, A0, U1].
        let mut insight_shaped = base_shaped.clone();
        insert_insight_kind_notice(&mut insight_shaped, "insight")
            .expect("insert_insight_kind_notice failed");
        let insight_msgs = build_messages(&state, &insight_shaped, None)
            .await
            .expect("build_messages failed");
        assert_eq!(
            insight_msgs.len(),
            5,
            "insight: system prefix + 3 history entries + the inserted notice"
        );
        assert!(
            matches!(insight_msgs[1].role, MessageRole::User),
            "the first user message stays second on the wire"
        );
        let notice = &insight_msgs[2];
        assert!(
            matches!(notice.role, MessageRole::Synthetic),
            "the kind notice is a distinct synthetic wire role (never the model's own output)"
        );
        assert_eq!(
            notice.content,
            vec![ContentBlock::Text {
                text: system_notice(INSIGHT_KIND_NOTICE)
            }],
            "the notice carries exactly the prefixed kind-notice text ([System notice] …)"
        );
        assert!(
            matches!(insight_msgs[3].role, MessageRole::Assistant),
            "the assistant reply follows the notice"
        );
        assert!(
            matches!(insight_msgs[4].role, MessageRole::User),
            "the trailing user turn stays last"
        );

        // kind 'chat': the notice is absent — [System, U0, A0, U1].
        let mut chat_shaped = base_shaped.clone();
        insert_insight_kind_notice(&mut chat_shaped, "chat")
            .expect("insert_insight_kind_notice failed");
        let chat_msgs = build_messages(&state, &chat_shaped, None)
            .await
            .expect("build_messages failed");
        assert_eq!(
            chat_msgs.len(),
            4,
            "chat: system prefix + 3 history entries, no notice"
        );
        assert!(
            !chat_msgs
                .iter()
                .any(|m| matches!(m.role, MessageRole::Synthetic)),
            "chat kind must not carry a synthetic notice"
        );

        // The standard system prompt is byte-identical for both kinds —
        // the notice lives in the message array, not the prompt.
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

        // Edge: an empty standard prompt + empty background — no System
        // prefix at all, yet the notice still reaches the model as its own
        // message (wire: [U0, N, A0, U1]).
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
            default_model: None,
        });
        let mut empty_shaped = base_shaped.clone();
        insert_insight_kind_notice(&mut empty_shaped, "insight")
            .expect("insert_insight_kind_notice failed");
        let edge_msgs = build_messages(&empty_state, &empty_shaped, None)
            .await
            .expect("build_messages failed");
        assert_eq!(
            edge_msgs.len(),
            4,
            "empty prompt: no System prefix, but the notice is still present"
        );
        assert!(
            matches!(edge_msgs[0].role, MessageRole::User),
            "no System prefix when the prompt is empty"
        );
        assert!(
            matches!(edge_msgs[1].role, MessageRole::Synthetic),
            "the notice must reach the model even with an empty prompt"
        );
    }

    /// (plan 0089 D1) Caller-bug pin: an insight-kind `shaped` without ANY
    /// user message is rejected loudly — never defaulted, never silently
    /// dropped.
    #[test]
    fn insight_kind_notice_without_user_message_is_an_error() {
        let mut shaped: Vec<(String, String, Vec<ContentBlock>)> = vec![
            (
                "assistant".to_string(),
                "text".to_string(),
                vec![ContentBlock::Text {
                    text: "assistant only".to_string(),
                }],
            ),
        ];
        let err = insert_insight_kind_notice(&mut shaped, "insight")
            .expect_err("an insight kind with no user message must be rejected");
        assert!(
            matches!(err, AppError::InternalError(_)),
            "the missing anchor is an internal error, not a validation error: {err:?}"
        );
    }

    /// (0081 follow-up) Per-provider WIRE role of the synthetic staleness
    /// notice: the DISTINCT canonical role survives into
    /// provider-specialization, and each provider renders it its own way —
    /// Anthropic as an in-array `{"role":"system",...}` message (mid-
    /// conversation system message; no `mid_conv_system` block, no beta
    /// header), OpenAI as a plain `{"role":"user",...}` text message
    /// (documented provider default — `developer` is a later option). Pinned
    /// at the body-construction seam: `anthropic_body` (the exact wire body
    /// the real Anthropic send arm builds, shared with the `[MOCK_ANTHROPIC]`
    /// gate) and `openai_messages_for` (the per-message OpenAI wire
    /// decomposition).
    #[test]
    fn synthetic_role_wire_rendering_is_provider_specific() {
        let notice_text = "[System notice] Application data changed since you last saw it:";
        let notice = Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text {
                text: notice_text.to_string(),
            }],
        };

        // Anthropic wire: the notice renders as role "system", last entry.
        let msgs = vec![
            Message {
                role: MessageRole::User,
                content: vec![ContentBlock::Text {
                    text: "new user turn".to_string(),
                }],
            },
            notice,
        ];
        let body = anthropic_body("mock-model", &msgs, &[], false);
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

        // OpenAI wire: the same canonical notice renders as a plain user
        // text message (the documented provider default).
        let notice = Message {
            role: MessageRole::Synthetic,
            content: vec![ContentBlock::Text {
                text: notice_text.to_string(),
            }],
        };
        let wire = openai_messages_for(notice.role, &notice.content).expect("openai wire");
        assert_eq!(
            wire,
            vec![json!({ "role": "user", "content": notice_text })],
            "OpenAI must render the synthetic notice as a plain role:\"user\" text message"
        );
    }
}
