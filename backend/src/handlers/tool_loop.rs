use std::sync::Arc;
use crate::db::AppState;
use crate::error::AppResult;
use crate::llm::{call_llm, Message, MessageRole};
use crate::models::ChainNode;
use crate::tools::{execute_tool, ToolSpec};

/// The native tool-calling loop, extracted from the chat handler (plan 0050:
/// the run as unit of operation). Each round: call the LLM; if the turn
/// carries tool_use blocks, accumulate the assistant(tool_use) ChainNode,
/// execute each call (enforcement guard: the name must be in the offered set),
/// accumulate the user(tool_result) ChainNode, and feed the results back; a
/// turn with no tool_use is the final text and ends the loop.
///
/// Failure transport (plan 0069): a tool-execution error — or a tool_use whose
/// name is not in the offered set — no longer aborts the run (pre-0069 either
/// case returned an `Err` out of `run_tool_loop` and the whole request wrote
/// zero rows — "divergence E"). Instead the error's raw `Display` text becomes
/// a FAILED tool_result (`is_error: true`) and the loop CONTINUES, so the model
/// can react to the failure and correct it. An LLM error (`call_llm`) still
/// aborts the run — divergence E remains true for LLM failures.
///
/// `generate_reasoning` is the reasoning-generation toggle (plan 0052),
/// forwarded to `call_llm` (the OpenAI `reasoning_effort` knob and the
/// Anthropic `thinking` knob). It does NOT gate persistence or re-feed: a
/// turn's reasoning blocks are always kept.
///
/// `conversation_id` (plan 0045) identifies the conversation this run is
/// being grown into — forwarded to `execute_tool` so the application tools
/// can auto-link the conversation to the applications they touch.
///
/// Returns `(final_text, run_tail)` where `run_tail` is the FULL run: the
/// tool_use/tool_result ChainNodes accumulated by the loop PLUS the final
/// assistant(text) node. The caller persists `[new user(text) node] + run_tail`
/// as one linear tail.
pub async fn run_tool_loop(
    state: &Arc<AppState>,
    model_id: &str,
    in_messages: Vec<Message>,
    resolved_specs: Vec<ToolSpec>,
    generate_reasoning: bool,
    conversation_id: &str,
) -> AppResult<(String, Vec<ChainNode>)> {
    let mut in_messages = in_messages;
    let mut run_tail: Vec<ChainNode> = Vec::new();
    let mut final_turn: Option<(String, Vec<crate::content::ContentBlock>)> = None;

    const MAX_ROUNDS: usize = 10;
    for _round in 0..MAX_ROUNDS {
        let turn = call_llm(
            &state.client,
            state.provider_type,
            &state.api_key,
            &state.api_url,
            &model_id,
            &in_messages,
            &resolved_specs,
            generate_reasoning,
        )
        .await?;

        // Collect the turn's tool_use blocks (id, name, input) in order.
        let uses: Vec<(String, String, serde_json::Value)> = turn.blocks
            .iter()
            .filter_map(|b| match b {
                crate::content::ContentBlock::ToolUse { id, name, input } => {
                    Some((id.clone(), name.clone(), input.clone()))
                }
                _ => None,
            })
            .collect();

        if uses.is_empty() {
            // No tool calls: this turn is the final text. Capture the turn's
            // FULL block array (plan 0052): a final turn may carry a leading
            // Reasoning block alongside the Text, and the persisted A node
            // must keep it verbatim.
            final_turn = Some((turn.text(), turn.blocks.clone()));
            break;
        }

        // Accumulate the C node (role `tool_use`, plan 0050 role split) and
        // replay its blocks.
        let asst_id = uuid::Uuid::new_v4().to_string();
        run_tail.push(ChainNode {
            id: asst_id,
            role: "tool_use".to_string(),
            content_type: "tool_use".to_string(),
            blocks: turn.blocks.clone(),
        });
        in_messages.push(Message {
            role: MessageRole::Assistant,
            content: turn.blocks.clone(),
        });

        // Execute each tool_use (copying the id from the block — never
        // hardcoded) and build the user-side tool_result blocks.
        let mut result_blocks: Vec<crate::content::ContentBlock> = Vec::new();
        for (id, name, input) in &uses {
            // Enforcement guard (plan 0050 → plan 0069): a tool_use whose name
            // is not in the offered set no longer aborts the run — it becomes
            // a FAILED tool_result whose content names the offered set, so the
            // model can react (e.g. "use `puzzle` instead"). The mock provider
            // cannot trigger this (it only offers its tool from the enabled
            // set); real models DO hallucinate names, so the guard transports
            // the failure and the loop continues.
            let (content, is_error) =
                if !resolved_specs.iter().any(|s| s.name == *name) {
                    (
                        format!(
                            "tool '{name}' was requested but is not in the offered set (offered: {})",
                            resolved_specs
                                .iter()
                                .map(|s| s.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        true,
                    )
                } else {
                    // Catch-and-transport (plan 0069): ANY `Err` from
                    // `execute_tool` — bad input shape, unknown tool, anything —
                    // becomes a failed tool_result carrying the error's raw
                    // `Display` text. No error taxonomy, no special cases; never
                    // obfuscate (the raw detail is what the model and a
                    // debugging user need to react).
                    // `&in_messages` is the guard's scan input (plan 0078 Inc
                    // 4): path history + this run's tool results so far,
                    // including the assistant turn that asked for this call.
                    match execute_tool(state, name, input, &in_messages, conversation_id).await {
                        Ok(out) => (out, false),
                        Err(e) => (e.to_string(), true),
                    }
                };
            result_blocks.push(crate::content::ContentBlock::ToolResult {
                tool_use_id: id.clone(),
                content,
                is_error,
            });
        }
        let res_id = uuid::Uuid::new_v4().to_string();
        run_tail.push(ChainNode {
            id: res_id,
            role: "tool_result".to_string(),
            content_type: "tool_result".to_string(),
            blocks: result_blocks.clone(),
        });
        in_messages.push(Message {
            role: MessageRole::User,
            content: result_blocks,
        });
    }

    // A loop that never produced a final text (hit MAX_ROUNDS) is an error —
    // no silent fallback.
    let (final_text, final_blocks) = match final_turn {
        Some((text, blocks)) => (text, blocks),
        None => {
            return Err(crate::error::AppError::InternalError(anyhow::anyhow!(
                "tool loop exceeded {MAX_ROUNDS} rounds without a final text reply"
            )))
        }
    };

    // The final assistant(text) node — the branchable leaf of the run.
    // `final_blocks` is the turn's block array VERBATIM (plan 0052): a final
    // turn may carry a leading Reasoning block alongside the Text. The
    // `content_type` stays "text" — it is the node's kind discriminator, not
    // a description of the block composition.
    let final_id = uuid::Uuid::new_v4().to_string();
    run_tail.push(ChainNode {
        id: final_id,
        role: "assistant".to_string(),
        content_type: "text".to_string(),
        blocks: final_blocks,
    });

    Ok((final_text, run_tail))
}
