use serde_json::{json, Value};

use crate::contexts::agent::ai::chat::{
    AttachmentBytes, ChatRequest, HistoryTurn, MidTurnSystemUpdate, PendingAssistantTurn,
    ToolResultMessage,
};

use super::super::common::data_url;
use super::super::openrouter::{
    apply_openrouter_provider_routing, is_openrouter_endpoint, openrouter_wants_image_output,
};

pub(crate) fn build_chat_body(request: &ChatRequest, allow_image_parts: bool) -> Value {
    let user_content = chat_content(
        &request.prompt,
        &request.attachments,
        allow_image_parts,
        true,
    );

    let mut messages: Vec<Value> = Vec::new();
    let sys = request.system_prompt.trim();
    // Echo applies its own system prompt server-side and rejects any
    // client-supplied one, so for that endpoint the system text is folded into
    // the first user turn after `messages` is assembled.
    let echo = is_echo_endpoint(&request.provider.endpoint);
    if !sys.is_empty() && !echo {
        messages.push(json!({ "role": "system", "content": sys }));
    }
    let allow_mid_turn_system = request.supports_mid_turn_system_input();
    for turn in &request.history {
        if turn.role == "assistant" && !turn.timeline.is_empty() {
            // Replay the prior assistant turn segment-by-segment so tool
            // history reads as native assistant{tool_calls} + role:"tool"
            // messages rather than a leak-prone plain-text transcript.
            // AgentStage markers are host-only and dropped.
            for seg in &turn.timeline {
                match seg {
                    crate::contexts::agent::ai::chat::TimelineSegment::Text {
                        text,
                        thinking_content,
                    } => {
                        append_openai_assistant_text_turn(
                            &mut messages,
                            text,
                            thinking_content.as_deref(),
                        );
                    }
                    crate::contexts::agent::ai::chat::TimelineSegment::ToolRound { .. } => {
                        if let Some(round) = seg.to_tool_round() {
                            append_openai_assistant_tool_turn(&mut messages, &round.assistant);
                            append_openai_tool_results(
                                &mut messages,
                                &round.results,
                                allow_image_parts,
                            );
                            if allow_mid_turn_system {
                                append_openai_mid_turn_updates(
                                    &mut messages,
                                    &round.post_system_updates,
                                );
                            }
                        }
                    }
                    crate::contexts::agent::ai::chat::TimelineSegment::SystemUpdate(upd) => {
                        if allow_mid_turn_system {
                            append_openai_mid_turn_updates(
                                &mut messages,
                                std::slice::from_ref(upd),
                            );
                        }
                    }
                    crate::contexts::agent::ai::chat::TimelineSegment::AgentStage { .. } => {}
                }
            }
        } else if let Some(message) = history_turn_to_chat_message(turn, allow_image_parts) {
            messages.push(message);
        }
    }
    if allow_mid_turn_system {
        append_openai_mid_turn_updates(&mut messages, &request.mid_turn_updates);
    }
    messages.push(json!({ "role": "user", "content": user_content }));

    for round in &request.tool_chain {
        append_openai_assistant_tool_turn(&mut messages, &round.assistant);
        append_openai_tool_results(&mut messages, &round.results, allow_image_parts);
        if allow_mid_turn_system {
            append_openai_mid_turn_updates(&mut messages, &round.post_system_updates);
        }
    }
    if let Some(pending) = &request.pending_assistant_turn {
        append_openai_assistant_tool_turn(&mut messages, pending);
    }
    append_openai_tool_results(&mut messages, &request.tool_results, allow_image_parts);
    if allow_mid_turn_system {
        append_openai_mid_turn_updates(&mut messages, &request.pending_post_system_updates);
    }
    if let Some(snap) = request.todo_snapshot_text() {
        messages.push(json!({ "role": "user", "content": snap }));
    }

    if echo {
        fold_system_into_first_user(&mut messages, sys);
    }

    let mut body = json!({
        "model": request.model,
        "messages": messages,
    });

    let map = body.as_object_mut().unwrap();
    request.parameters.apply_model_params(map);
    request
        .parameters
        .apply_thinking_params(map, &request.provider.endpoint, &request.model);
    if echo {
        // Echo requires `persona` on every request; an explicit custom
        // parameter of the same name still takes precedence.
        if let Some(persona) = request.parameters.model.resolved_persona() {
            map.entry("persona").or_insert(Value::String(persona));
        }
    }
    if is_openrouter_endpoint(&request.provider.endpoint) && openrouter_wants_image_output(request)
    {
        if let Some(image_config) = request.parameters.image_config() {
            map.insert("image_config".into(), image_config);
        }
    }
    apply_openrouter_provider_routing(map, request);

    // Surface available tools to the model. Image-generation flows
    // leave `tools` empty so the field is omitted.
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": crate::contexts::agent::ai::chat::with_declared_property_order(&t.schema),
                    }
                })
            })
            .collect();
        map.insert("tools".into(), Value::Array(tools));
    }

    body
}

/// Echo (`echo.fulcrum.inc`) only accepts user / assistant turns.
pub(crate) fn is_echo_endpoint(endpoint: &str) -> bool {
    endpoint
        .trim()
        .to_ascii_lowercase()
        .contains("echo.fulcrum.inc")
}

/// Prepend `system` to the first user message (creating one if the
/// conversation has none) so that no `system` role is ever sent.
pub(crate) fn fold_system_into_first_user(messages: &mut Vec<Value>, system: &str) {
    let system = system.trim();
    if system.is_empty() {
        return;
    }
    // Defensive: drop any stray system-role message and keep its text.
    let mut extra: Vec<String> = Vec::new();
    messages.retain(|m| {
        if m.get("role").and_then(Value::as_str) == Some("system") {
            if let Some(s) = m.get("content").and_then(Value::as_str) {
                extra.push(s.to_string());
            }
            false
        } else {
            true
        }
    });
    let mut prefix = system.to_string();
    for s in extra {
        prefix.push_str("\n\n");
        prefix.push_str(&s);
    }

    let Some(first_user) = messages
        .iter_mut()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
    else {
        messages.insert(0, json!({ "role": "user", "content": prefix }));
        return;
    };
    match first_user.get_mut("content") {
        Some(Value::String(s)) => {
            *s = if s.trim().is_empty() {
                prefix
            } else {
                format!("{prefix}\n\n{s}")
            };
        }
        Some(Value::Array(parts)) => {
            parts.insert(0, json!({ "type": "text", "text": prefix }));
        }
        _ => {
            first_user["content"] = Value::String(prefix);
        }
    }
}

pub(crate) fn append_openai_assistant_text_turn(
    messages: &mut Vec<Value>,
    text: &str,
    thinking_content: Option<&str>,
) {
    let t = text.trim();
    let thinking = thinking_content.map(str::trim).filter(|s| !s.is_empty());
    if t.is_empty() && thinking.is_none() {
        return;
    }
    let mut msg = json!({ "role": "assistant" });
    let m = msg.as_object_mut().unwrap();
    // DeepSeek rejects assistant messages where `content` is null/absent and
    // `tool_calls` is also absent ("content or tool_calls must be set").
    // Thinking-only turns therefore use an empty string, not null.
    m.insert("content".into(), Value::String(t.to_string()));
    if let Some(thinking) = thinking {
        m.insert("reasoning_content".into(), json!(thinking));
    }
    messages.push(msg);
}

pub(crate) fn append_openai_assistant_tool_turn(
    messages: &mut Vec<Value>,
    pending: &PendingAssistantTurn,
) {
    let raw_text = pending.text.as_deref().unwrap_or("");
    // Coerce whitespace-only text to "" so DeepSeek sees content as set;
    // keep non-empty text verbatim (do not trim meaningful content).
    let content = if raw_text.trim().is_empty() {
        String::new()
    } else {
        raw_text.to_string()
    };
    let thinking = pending
        .thinking_content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if content.is_empty() && pending.tool_calls.is_empty() && thinking.is_none() {
        return;
    }
    let tool_calls: Vec<Value> = pending
        .tool_calls
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "type": "function",
                "function": {
                    "name": c.name,
                    "arguments": serde_json::to_string(&c.arguments).unwrap_or_else(|_| "{}".into()),
                }
            })
        })
        .collect();
    let mut msg = json!({ "role": "assistant" });
    let m = msg.as_object_mut().unwrap();
    // Prefer "" over null for empty content: DeepSeek treats null content
    // without tool_calls as unset; empty string satisfies its validator and
    // remains accepted by OpenAI-compatible endpoints with tool_calls.
    m.insert("content".into(), Value::String(content));
    if !tool_calls.is_empty() {
        m.insert("tool_calls".into(), Value::Array(tool_calls));
    }
    if let Some(t) = thinking {
        m.insert("reasoning_content".into(), json!(t));
    }
    messages.push(msg);
}

pub(crate) fn append_openai_tool_results(
    messages: &mut Vec<Value>,
    tool_results: &[ToolResultMessage],
    allow_image_parts: bool,
) {
    let mut attached_images: Vec<AttachmentBytes> = Vec::new();
    for tr in tool_results {
        let content = match &tr.content {
            Value::String(s) => Value::String(s.clone()),
            other => Value::String(other.to_string()),
        };
        messages.push(json!({
            "role": "tool",
            "tool_call_id": tr.tool_call_id,
            "content": content,
        }));
        if allow_image_parts && !tr.images.is_empty() {
            attached_images.extend(tr.images.iter().cloned());
        }
    }
    if !attached_images.is_empty() {
        let content = chat_content(
            "[工具返回的图片内容如下，请结合工具 JSON 元信息查看]",
            &attached_images,
            allow_image_parts,
            true,
        );
        messages.push(json!({
            "role": "user",
            "content": content,
        }));
    }
}

pub(crate) fn chat_content(
    text: &str,
    attachments: &[AttachmentBytes],
    allow_image_parts: bool,
    include_empty_text: bool,
) -> Value {
    if attachments.is_empty() || !allow_image_parts {
        return Value::String(text.to_string());
    }

    let mut arr: Vec<Value> = Vec::with_capacity(attachments.len() + 1);
    if include_empty_text || !text.trim().is_empty() {
        arr.push(json!({"type":"text","text":text}));
    }
    for attachment in attachments {
        arr.push(json!({
            "type":"image_url",
            "image_url": { "url": data_url(attachment) }
        }));
    }
    Value::Array(arr)
}

pub(crate) fn history_turn_to_chat_message(
    turn: &HistoryTurn,
    allow_image_parts: bool,
) -> Option<Value> {
    let role = turn.role.trim();
    if role.is_empty() {
        return None;
    }

    let text = turn
        .text
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let role_allows_images = role == "user";
    let content = chat_content(
        &text,
        if role_allows_images {
            &turn.images
        } else {
            &[]
        },
        allow_image_parts,
        false,
    );
    // DeepSeek (and compatible providers) require `reasoning_content` to be
    // echoed back in assistant history turns when the original response
    // included it; omitting it causes a 400 error.
    let thinking = if role == "assistant" {
        turn.thinking_content
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    } else {
        None
    };
    // An assistant turn that was interrupted mid-tool-loop has reasoning but no
    // prose reply. Dropping it for want of visible text is how a stopped turn
    // disappeared from the next request entirely; `content: ""` is the same
    // shape `append_openai_assistant_text_turn` uses for thinking-only turns.
    if matches!(&content, Value::String(s) if s.trim().is_empty()) && thinking.is_none() {
        return None;
    }

    let mut msg = json!({ "role": role, "content": content });
    if let Some(thinking) = thinking {
        msg.as_object_mut()
            .unwrap()
            .insert("reasoning_content".into(), json!(thinking));
    }
    Some(msg)
}

fn append_openai_mid_turn_updates(messages: &mut Vec<Value>, updates: &[MidTurnSystemUpdate]) {
    for upd in updates {
        let text = upd.text.trim();
        if text.is_empty() && upd.added_tools.is_empty() && upd.removed_tool_names.is_empty() {
            continue;
        }
        let mut msg = serde_json::Map::new();
        msg.insert("role".into(), json!("developer"));
        msg.insert("content".into(), json!(text));
        if !upd.removed_tool_names.is_empty() {
            msg.insert("x_removed_tools".into(), json!(upd.removed_tool_names));
        }
        if !upd.added_tools.is_empty() {
            let added: Vec<Value> = upd
                .added_tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "name": t.name,
                        "description": t.description,
                        "parameters": crate::contexts::agent::ai::chat::with_declared_property_order(&t.schema),
                    })
                })
                .collect();
            msg.insert("x_added_tools".into(), Value::Array(added));
        }
        messages.push(Value::Object(msg));
    }
}

#[cfg(test)]
mod mid_turn_tests {
    use super::*;
    use crate::contexts::agent::ai::chat::{
        MidTurnUpdateReason, ProviderConfig, ToolDefinition,
    };
    use crate::contexts::agent::ai::parameters;
    use crate::contexts::agent::types::ModelParamSettings;

    fn make_req(endpoint: &str, model: &str) -> ChatRequest {
        ChatRequest {
            provider: ProviderConfig {
                id: "p".into(),
                name: "Bridge".into(),
                sdk: "openai".into(),
                endpoint: endpoint.into(),
                api_key: "sk-test".into(),
                context_cache_enabled: false,
                safety_threshold: None,
                paygo: None,
                batch_mode: false,
                batch_gcs_bucket: String::new(),
            },
            model: model.into(),
            prompt: "hi".into(),
            attachments: Vec::new(),
            system_prompt: "BASE".into(),
            history: Vec::new(),
            parameters: parameters::factory().build(
                "auto".into(),
                "auto".into(),
                ModelParamSettings::default(),
            ),
            tools: Vec::new(),
            tool_chain: Vec::new(),
            tool_results: Vec::new(),
            pending_assistant_turn: None,
            previous_response_id: None,
            context_cache_enabled: false,
            context_window: None,
            todo_snapshot: None,
            route_providers: Vec::new(),
            forced_tools: Vec::new(),
            mid_turn_updates: vec![MidTurnSystemUpdate {
                text: "Switch to PostDraw".into(),
                added_tools: vec![ToolDefinition {
                    name: "ComicTypeset".into(),
                    description: "Typeset".into(),
                    schema: json!({ "type": "object" }),
                }],
                removed_tool_names: vec!["GallerySearch".into()],
                reason: MidTurnUpdateReason::SettingChange,
            }],
            pending_post_system_updates: Vec::new(),
        }
    }

    #[test]
    fn emits_developer_updates_only_for_gemini4_bridge() {
        let bridge_req = make_req("http://127.0.0.1:8787/v1/chat/completions", "gemini-4-neon");
        let bridge_body = build_chat_body(&bridge_req, true);
        let msgs = bridge_body["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[1]["role"], "developer");
        assert_eq!(msgs[1]["content"], "Switch to PostDraw");
        assert_eq!(msgs[1]["x_removed_tools"][0], "GallerySearch");
        assert_eq!(msgs[1]["x_added_tools"][0]["name"], "ComicTypeset");
        assert_eq!(msgs[2]["role"], "user");

        let standard_req = make_req("https://api.openai.com/v1/chat/completions", "gpt-5");
        let standard_body = build_chat_body(&standard_req, true);
        let std_msgs = standard_body["messages"].as_array().unwrap();
        assert_eq!(std_msgs.len(), 2);
        assert_eq!(std_msgs[0]["role"], "system");
        assert_eq!(std_msgs[1]["role"], "user");
    }
}
