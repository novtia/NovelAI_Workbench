//! Native Google Gemini Interactions API (`v1beta`) provider.
//!
//! Targets `https://generativelanguage.googleapis.com/v1beta/interactions:createPerUserQuota`
//! (or `.../v1beta/interactions`) with `store: false`, `stream: true`, and
//! native mid-conversation `system_input` steps (`added_tools` /
//! `removed_tools`) so Gemini 4 sessions preserve implicit prefix caching
//! (`total_cached_tokens`) across mode switches, stage transitions, Skill
//! mounts, and guardrails.

use std::collections::{HashMap, HashSet};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};

use crate::contexts::agent::ai::chat::{
    emit_text_deltas, emit_thinking_deltas, with_declared_property_order, AttachmentBytes,
    ChatRequest, GenerateResponse, HistoryTurn, MidTurnSystemUpdate, PendingAssistantTurn,
    ProviderToolCall, TextDeltaCallback, TimelineSegment, ToolDefinition, ToolResultMessage,
};
use crate::contexts::agent::ai::providers::openai::common::{
    debug_log_sse_event, debug_log_upstream_request, find_sse_event_end, sse_data_payload,
    stream_read_error,
};
use crate::contexts::agent::ai::providers::{ChatProvider, ProviderFuture, GEMINI_INTERACTIONS_SDK};
use crate::contexts::agent::ai::tokens::TokenUsage;
use crate::contexts::agent::error::{AppError, AppResult};

pub const DEFAULT_INTERACTIONS_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/interactions:createPerUserQuota";
const SKIP_THOUGHT_SIGNATURE: &str = "skip_thought_signature_validator";

pub struct GeminiInteractionsProvider;

impl GeminiInteractionsProvider {
    pub fn new() -> Self {
        Self
    }
}

impl Default for GeminiInteractionsProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatProvider for GeminiInteractionsProvider {
    fn sdk(&self) -> &'static str {
        GEMINI_INTERACTIONS_SDK
    }

    fn chat<'a>(&'a self, request: ChatRequest) -> ProviderFuture<'a> {
        Box::pin(async move { run_interactions_stream(request, None).await })
    }

    fn chat_stream<'a>(
        &'a self,
        request: ChatRequest,
        on_text_delta: TextDeltaCallback,
    ) -> ProviderFuture<'a> {
        Box::pin(async move { run_interactions_stream(request, Some(on_text_delta)).await })
    }
}

fn resolve_endpoint(endpoint: &str) -> String {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        DEFAULT_INTERACTIONS_ENDPOINT.to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_model_and_thinking(raw_model: &str) -> (String, Option<String>) {
    let raw = raw_model.trim();
    let raw = if raw.is_empty() {
        "gemini-4-hydrogen"
    } else {
        raw
    };
    if let Some(colon_idx) = raw.rfind(':') {
        if colon_idx > 0 {
            let candidate = &raw[..colon_idx];
            let level = raw[colon_idx + 1..].to_ascii_lowercase();
            if matches!(
                level.as_str(),
                "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            ) {
                return (candidate.to_string(), Some(level));
            }
        }
    }
    (raw.to_string(), None)
}

fn clamp_thinking_level(model_id: &str, requested: Option<&str>) -> Option<&'static str> {
    let lower = model_id.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(&lower);
    let (supported, default_level): (&[&str], &str) = if tail.starts_with("gemini-3.5-flash-lite") {
        (&["minimal", "low", "medium", "high"], "minimal")
    } else if tail.starts_with("gemini-4-carbon") {
        (&["low", "medium", "high"], "low")
    } else {
        (&["low", "medium", "high", "xhigh"], "low")
    };

    let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Some(default_level);
    };
    let norm = req.to_ascii_lowercase();
    match norm.as_str() {
        "default" => Some(default_level),
        "none" | "off" | "minimal" => {
            if supported.contains(&"minimal") {
                Some("minimal")
            } else {
                Some(supported[0])
            }
        }
        "max" => Some(supported[supported.len() - 1]),
        "low" if supported.contains(&"low") => Some("low"),
        "medium" if supported.contains(&"medium") => Some("medium"),
        "high" if supported.contains(&"high") => Some("high"),
        "xhigh" => {
            if supported.contains(&"xhigh") {
                Some("xhigh")
            } else if supported.contains(&"high") {
                Some("high")
            } else {
                Some(supported[supported.len() - 1])
            }
        }
        _ => Some(default_level),
    }
}

fn tool_def_to_interactions_json(t: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "name": t.name,
        "description": t.description,
        "parameters": with_declared_property_order(&t.schema),
    })
}

fn system_update_to_post_tool_step(update: &MidTurnSystemUpdate) -> Option<Value> {
    let text = update.text.trim();
    if text.is_empty() {
        return None;
    }
    // Google Interactions API rejects `system_input` immediately after
    // `function_result` ("system_input must come directly before a user_input
    // step and can't be sent with function_result steps"). Emit as a
    // cache-preserving `user_input` system-reminder step instead.
    Some(json!({
        "type": "user_input",
        "content": [{
            "type": "text",
            "text": format!("<system-reminder>\n{text}\n</system-reminder>"),
        }],
    }))
}

fn system_update_to_step(update: &MidTurnSystemUpdate) -> Option<Value> {
    let text = update.text.trim();
    if text.is_empty() && update.added_tools.is_empty() && update.removed_tool_names.is_empty() {
        return None;
    }
    let mut step = Map::new();
    step.insert("type".into(), json!("system_input"));
    if !text.is_empty() {
        step.insert("content".into(), json!([{ "type": "text", "text": text }]));
    }
    if !update.removed_tool_names.is_empty() {
        let removed: Vec<Value> = update
            .removed_tool_names
            .iter()
            .filter(|n| !n.trim().is_empty())
            .map(|n| json!({ "type": "function", "name": n }))
            .collect();
        if !removed.is_empty() {
            step.insert("removed_tools".into(), Value::Array(removed));
        }
    }
    if !update.added_tools.is_empty() {
        let added: Vec<Value> = update
            .added_tools
            .iter()
            .map(tool_def_to_interactions_json)
            .collect();
        step.insert("added_tools".into(), Value::Array(added));
    }
    Some(Value::Object(step))
}

fn user_parts(text: Option<&str>, images: &[AttachmentBytes]) -> Vec<Value> {
    let mut parts = Vec::new();
    if let Some(t) = text.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(json!({ "type": "text", "text": t }));
    }
    for img in images {
        parts.push(json!({
            "type": "image",
            "mime_type": img.mime,
            "data": B64.encode(&img.bytes),
        }));
    }
    parts
}

fn append_assistant_turn(
    steps: &mut Vec<Value>,
    pending: &PendingAssistantTurn,
    tool_call_names: &mut HashMap<String, String>,
) {
    let mut signed = false;
    let first_sig = pending
        .tool_calls
        .iter()
        .find_map(|tc| tc.thought_signature.as_deref())
        .filter(|s| !s.trim().is_empty());

    if let Some(thinking) = pending
        .thinking_content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let mut thought = Map::new();
        thought.insert("type".into(), json!("thought"));
        thought.insert(
            "summary".into(),
            json!([{ "type": "text", "text": thinking }]),
        );
        if let Some(sig) = first_sig {
            thought.insert("signature".into(), json!(sig));
            signed = true;
        }
        steps.push(Value::Object(thought));
    } else if let Some(sig) = first_sig {
        steps.push(json!({ "type": "thought", "signature": sig }));
        signed = true;
    }

    if let Some(text) = pending
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        steps.push(json!({
            "type": "model_output",
            "content": [{ "type": "text", "text": text }],
        }));
    }

    if !pending.tool_calls.is_empty() {
        if !signed {
            steps.push(json!({
                "type": "thought",
                "signature": SKIP_THOUGHT_SIGNATURE,
            }));
        }
        for tc in &pending.tool_calls {
            tool_call_names.insert(tc.id.clone(), tc.name.clone());
            steps.push(json!({
                "type": "function_call",
                "id": tc.id,
                "name": tc.name,
                "arguments": tc.arguments,
            }));
        }
    }
}

fn append_tool_results(
    steps: &mut Vec<Value>,
    results: &[ToolResultMessage],
    tool_call_names: &HashMap<String, String>,
) {
    let mut trailing_images: Vec<AttachmentBytes> = Vec::new();
    for res in results {
        let result_str = match &res.content {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let name = tool_call_names
            .get(&res.tool_call_id)
            .cloned()
            .unwrap_or_default();
        steps.push(json!({
            "type": "function_result",
            "call_id": res.tool_call_id,
            "name": name,
            "result": result_str,
        }));
        for img in &res.images {
            trailing_images.push(img.clone());
        }
    }
    if !trailing_images.is_empty() {
        let parts = user_parts(
            Some("Attached images returned by the tool above:"),
            &trailing_images,
        );
        if !parts.is_empty() {
            steps.push(json!({ "type": "user_input", "content": parts }));
        }
    }
}

fn append_history_turn(
    steps: &mut Vec<Value>,
    turn: &HistoryTurn,
    tool_call_names: &mut HashMap<String, String>,
    allow_system_input: bool,
) {
    if turn.role == "assistant" && !turn.timeline.is_empty() {
        for seg in &turn.timeline {
            match seg {
                TimelineSegment::Text {
                    text,
                    thinking_content,
                } => {
                    if let Some(thinking) = thinking_content
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        steps.push(json!({
                            "type": "thought",
                            "summary": [{ "type": "text", "text": thinking }],
                        }));
                    }
                    let t = text.trim();
                    if !t.is_empty() {
                        steps.push(json!({
                            "type": "model_output",
                            "content": [{ "type": "text", "text": t }],
                        }));
                    }
                }
                TimelineSegment::ToolRound { .. } => {
                    if let Some(round) = seg.to_tool_round() {
                        append_assistant_turn(steps, &round.assistant, tool_call_names);
                        append_tool_results(steps, &round.results, tool_call_names);
                        if allow_system_input {
                            for upd in &round.post_system_updates {
                                if let Some(step) = system_update_to_post_tool_step(upd) {
                                    steps.push(step);
                                }
                            }
                        }
                    }
                }
                TimelineSegment::SystemUpdate(upd) => {
                    if allow_system_input {
                        if let Some(step) = system_update_to_step(upd) {
                            steps.push(step);
                        }
                    }
                }
                TimelineSegment::AgentStage { .. } => {}
            }
        }
        return;
    }

    if turn.role == "assistant" {
        if let Some(thinking) = turn
            .thinking_content
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            steps.push(json!({
                "type": "thought",
                "summary": [{ "type": "text", "text": thinking }],
            }));
        }
        if let Some(t) = turn.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            steps.push(json!({
                "type": "model_output",
                "content": [{ "type": "text", "text": t }],
            }));
        }
    } else {
        let parts = user_parts(turn.text.as_deref(), &turn.images);
        if !parts.is_empty() {
            steps.push(json!({ "type": "user_input", "content": parts }));
        }
    }
}

pub(crate) fn build_interactions_body(request: &ChatRequest) -> Value {
    let (model_id, suffix_level) = resolve_model_and_thinking(&request.model);
    let allow_system_input = request.supports_mid_turn_system_input();

    let mut steps: Vec<Value> = Vec::new();
    let mut tool_call_names: HashMap<String, String> = HashMap::new();

    for turn in &request.history {
        append_history_turn(&mut steps, turn, &mut tool_call_names, allow_system_input);
    }

    if allow_system_input {
        for upd in &request.mid_turn_updates {
            if let Some(step) = system_update_to_step(upd) {
                steps.push(step);
            }
        }
    }

    let current_parts = user_parts(Some(&request.prompt), &request.attachments);
    if !current_parts.is_empty() {
        steps.push(json!({ "type": "user_input", "content": current_parts }));
    }

    for round in &request.tool_chain {
        append_assistant_turn(&mut steps, &round.assistant, &mut tool_call_names);
        append_tool_results(&mut steps, &round.results, &tool_call_names);
        if allow_system_input {
            for upd in &round.post_system_updates {
                if let Some(step) = system_update_to_post_tool_step(upd) {
                    steps.push(step);
                }
            }
        }
    }

    if let Some(pending) = &request.pending_assistant_turn {
        append_assistant_turn(&mut steps, pending, &mut tool_call_names);
    }
    if !request.tool_results.is_empty() {
        append_tool_results(&mut steps, &request.tool_results, &tool_call_names);
    }
    if allow_system_input {
        for upd in &request.pending_post_system_updates {
            if let Some(step) = system_update_to_post_tool_step(upd) {
                steps.push(step);
            }
        }
    }

    if let Some(snap) = request.todo_snapshot_text() {
        steps.push(json!({
            "type": "user_input",
            "content": [{ "type": "text", "text": snap }],
        }));
    }

    let mut body = Map::new();
    body.insert("model".into(), json!(model_id));
    body.insert("store".into(), json!(false));
    body.insert("stream".into(), json!(true));

    let sys = request.system_prompt.trim();
    if !sys.is_empty() {
        body.insert("system_instruction".into(), json!(sys));
    }

    let mut gen_cfg = Map::new();
    let requested_thinking = suffix_level
        .as_deref()
        .or_else(|| request.parameters.model.thinking_effort.as_deref());
    if let Some(level) = clamp_thinking_level(&model_id, requested_thinking) {
        gen_cfg.insert("thinking_level".into(), json!(level));
        gen_cfg.insert("thinking_summaries".into(), json!("auto"));
    }
    if let Some(max_tokens) = request.parameters.model.max_tokens {
        if max_tokens > 0 {
            gen_cfg.insert("max_output_tokens".into(), json!(max_tokens));
        }
    }
    if !request.tools.is_empty() {
        gen_cfg.insert("tool_choice".into(), json!("auto"));
    }
    if !gen_cfg.is_empty() {
        body.insert("generation_config".into(), Value::Object(gen_cfg));
    }

    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(tool_def_to_interactions_json)
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }

    body.insert("input".into(), Value::Array(steps));
    Value::Object(body)
}

#[derive(Default)]
struct StreamAccumulator {
    text: String,
    thinking: String,
    tool_calls: Vec<ProviderToolCall>,
    seen_call_ids: HashSet<String>,
    last_thought_signature: Option<String>,
    usage: TokenUsage,
}

impl StreamAccumulator {
    fn apply_frame(&mut self, frame: &Value, on_delta: Option<&TextDeltaCallback>) {
        let event_type = frame
            .get("event_type")
            .and_then(Value::as_str)
            .unwrap_or("");

        // Capture any thought signature carried at frame/delta/step level.
        if let Some(sig) = frame
            .get("delta")
            .and_then(|d| d.get("signature"))
            .and_then(Value::as_str)
            .or_else(|| {
                frame
                    .get("step")
                    .and_then(|s| s.get("signature"))
                    .and_then(Value::as_str)
            })
        {
            if !sig.trim().is_empty() {
                self.last_thought_signature = Some(sig.to_string());
            }
        }

        if let Some(delta) = frame.get("delta") {
            let delta_type = delta.get("type").and_then(Value::as_str).unwrap_or("");
            match delta_type {
                "thought_summary" => {
                    let chunk = delta
                        .get("content")
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                        .or_else(|| delta.get("text").and_then(Value::as_str))
                        .unwrap_or("");
                    if !chunk.is_empty() {
                        self.thinking.push_str(chunk);
                        if let Some(cb) = on_delta {
                            emit_thinking_deltas(cb, chunk);
                        }
                    }
                }
                "text" => {
                    let chunk = delta.get("text").and_then(Value::as_str).unwrap_or("");
                    if !chunk.is_empty() {
                        self.text.push_str(chunk);
                        if let Some(cb) = on_delta {
                            emit_text_deltas(cb, chunk);
                        }
                    }
                }
                "thought_signature" => {
                    if let Some(sig) = delta.get("signature").and_then(Value::as_str) {
                        if !sig.trim().is_empty() {
                            self.last_thought_signature = Some(sig.to_string());
                        }
                    }
                }
                "function_call" => {
                    self.record_function_call(delta);
                }
                _ => {}
            }
        }

        if let Some(step) = frame.get("step") {
            if step.get("type").and_then(Value::as_str) == Some("function_call") {
                self.record_function_call(step);
            }
        }

        if event_type == "interaction.completed" || frame.get("interaction").is_some() {
            if let Some(interaction) = frame.get("interaction") {
                if let Some(outputs) = interaction.get("outputs").and_then(Value::as_array) {
                    for out in outputs {
                        if out.get("type").and_then(Value::as_str) == Some("thought") {
                            if let Some(sig) = out.get("signature").and_then(Value::as_str) {
                                if !sig.trim().is_empty() {
                                    self.last_thought_signature = Some(sig.to_string());
                                }
                            }
                        } else if out.get("type").and_then(Value::as_str) == Some("function_call") {
                            self.record_function_call(out);
                        }
                    }
                }
                if let Some(usage) = interaction.get("usage") {
                    self.usage = extract_interactions_usage(usage);
                }
            }
        }
    }

    fn record_function_call(&mut self, obj: &Value) {
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            return;
        };
        if name.trim().is_empty() {
            return;
        }
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{}", self.tool_calls.len() + 1));
        if !self.seen_call_ids.insert(id.clone()) {
            return;
        }
        let arguments = obj
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.tool_calls.push(ProviderToolCall {
            id,
            name: name.to_string(),
            arguments,
            thought_signature: self.last_thought_signature.clone(),
        });
    }

    fn into_response(self) -> GenerateResponse {
        GenerateResponse {
            images: Vec::new(),
            videos: Vec::new(),
            text: if self.text.trim().is_empty() {
                None
            } else {
                Some(self.text)
            },
            thinking_content: if self.thinking.trim().is_empty() {
                None
            } else {
                Some(self.thinking)
            },
            usage: self.usage,
            tool_calls: self.tool_calls,
            response_id: None,
        }
    }
}

pub(crate) fn extract_interactions_usage(usage: &Value) -> TokenUsage {
    let prompt_tokens = usage.get("total_input_tokens").and_then(Value::as_i64);
    let cached_tokens = usage.get("total_cached_tokens").and_then(Value::as_i64);
    let output_tokens = usage.get("total_output_tokens").and_then(Value::as_i64);
    let thought_tokens = usage.get("total_thought_tokens").and_then(Value::as_i64);
    let total_tokens = usage.get("total_tokens").and_then(Value::as_i64);
    let completion_tokens = match (output_tokens, thought_tokens) {
        (Some(o), Some(t)) => Some(o + t),
        (Some(o), None) => Some(o),
        (None, Some(t)) => Some(t),
        (None, None) => None,
    };
    TokenUsage {
        prompt_tokens,
        completion_tokens,
        total_tokens,
        last_prompt_tokens: prompt_tokens,
        cache_read_tokens: cached_tokens,
        cache_write_tokens: None,
    }
}

async fn run_interactions_stream(
    request: ChatRequest,
    on_text_delta: Option<TextDeltaCallback>,
) -> AppResult<GenerateResponse> {
    let url = resolve_endpoint(&request.provider.endpoint);
    let body = build_interactions_body(&request);
    debug_log_upstream_request("gemini-interactions", &url, &body);

    let client = crate::contexts::agent::ai::providers::build_chat_client()?;
    let api_key = request.provider.api_key.trim();
    let use_bearer = api_key.starts_with("ya29")
        || api_key.starts_with("eyJ")
        || url.contains("createPerUserQuota");

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .header("User-Agent", "pi/0.0.0 (win32; moyan-workbench; x64)");
    req = if use_bearer {
        req.bearer_auth(api_key)
    } else {
        req.header("x-goog-api-key", api_key)
    };

    let resp = req.json(&body).send().await?;
    let status = resp.status();
    if !status.is_success() {
        let raw = resp.text().await.unwrap_or_default();
        return Err(AppError::Upstream(format!(
            "Gemini Interactions HTTP {}: {}",
            status,
            raw.trim()
        )));
    }

    let mut acc = StreamAccumulator::default();
    let mut byte_stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut logged_sse: u32 = 0;

    while let Some(chunk) = byte_stream.next().await {
        let chunk = chunk.map_err(stream_read_error)?;
        buf.extend_from_slice(&chunk);

        while let Some((end_idx, sep_len)) = find_sse_event_end(&buf) {
            let raw_event = String::from_utf8_lossy(&buf[..end_idx]).into_owned();
            buf.drain(..end_idx + sep_len);
            if let Some(payload) = sse_data_payload(&raw_event) {
                if payload == "[DONE]" {
                    continue;
                }
                debug_log_sse_event(&mut logged_sse, 64, &payload);
                if let Ok(frame) = serde_json::from_str::<Value>(&payload) {
                    acc.apply_frame(&frame, on_text_delta.as_ref());
                }
            }
        }
    }

    if !buf.is_empty() {
        let tail = String::from_utf8_lossy(&buf).into_owned();
        if let Some(payload) = sse_data_payload(&tail) {
            if payload != "[DONE]" {
                if let Ok(frame) = serde_json::from_str::<Value>(&payload) {
                    acc.apply_frame(&frame, on_text_delta.as_ref());
                }
            }
        }
    }

    Ok(acc.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::agent::ai::chat::{MidTurnUpdateReason, ProviderConfig};
    use crate::contexts::agent::ai::parameters;
    use crate::contexts::agent::types::ModelParamSettings;

    fn sample_interactions_request() -> ChatRequest {
        ChatRequest {
            provider: ProviderConfig {
                id: "gi".into(),
                name: "Gemini Interactions".into(),
                sdk: GEMINI_INTERACTIONS_SDK.into(),
                endpoint: DEFAULT_INTERACTIONS_ENDPOINT.into(),
                api_key: "ya29.test".into(),
                context_cache_enabled: false,
                safety_threshold: None,
                paygo: None,
                batch_mode: false,
                batch_gcs_bucket: String::new(),
            },
            model: "gemini-4-hydrogen:high".into(),
            prompt: "开始出图".into(),
            attachments: Vec::new(),
            system_prompt: "BASE SYSTEM PROMPT".into(),
            history: vec![HistoryTurn {
                role: "user".into(),
                text: Some("先做分镜规划".into()),
                images: Vec::new(),
                thinking_content: None,
                timeline: Vec::new(),
            }],
            parameters: parameters::factory().build(
                "auto".into(),
                "auto".into(),
                ModelParamSettings::default(),
            ),
            tools: vec![ToolDefinition {
                name: "GallerySearch".into(),
                description: "Search gallery".into(),
                schema: json!({ "type": "object", "properties": { "q": { "type": "string" } } }),
            }],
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
                text: "Switch from Plan mode to execution mode.".into(),
                added_tools: vec![ToolDefinition {
                    name: "NovelAI".into(),
                    description: "Generate image".into(),
                    schema: json!({ "type": "object", "properties": { "prompt": { "type": "string" } } }),
                }],
                removed_tool_names: vec!["GallerySearch".into()],
                reason: MidTurnUpdateReason::ModeSwitch,
            }],
            pending_post_system_updates: Vec::new(),
        }
    }

    #[test]
    fn builds_system_input_with_added_and_removed_tools() {
        let req = sample_interactions_request();
        let body = build_interactions_body(&req);
        assert_eq!(body["model"], "gemini-4-hydrogen");
        assert_eq!(body["store"], false);
        assert_eq!(body["stream"], true);
        assert_eq!(body["system_instruction"], "BASE SYSTEM PROMPT");
        assert_eq!(body["generation_config"]["thinking_level"], "high");

        let input = body["input"].as_array().expect("input array");
        assert_eq!(input.len(), 3);
        assert_eq!(input[0]["type"], "user_input");
        assert_eq!(input[1]["type"], "system_input");
        assert_eq!(
            input[1]["content"][0]["text"],
            "Switch from Plan mode to execution mode."
        );
        assert_eq!(input[1]["removed_tools"][0]["name"], "GallerySearch");
        assert_eq!(input[1]["added_tools"][0]["name"], "NovelAI");
        assert_eq!(input[2]["type"], "user_input");
        assert_eq!(input[2]["content"][0]["text"], "开始出图");
    }

    #[test]
    fn parses_sse_deltas_tool_calls_and_cached_usage() {
        let mut acc = StreamAccumulator::default();
        acc.apply_frame(
            &json!({
                "event_type": "step.delta",
                "delta": { "type": "thought_summary", "content": { "text": "先思考" } }
            }),
            None,
        );
        acc.apply_frame(
            &json!({
                "event_type": "step.delta",
                "delta": { "type": "text", "text": "好的，马上出图。" }
            }),
            None,
        );
        acc.apply_frame(
            &json!({
                "event_type": "interaction.completed",
                "interaction": {
                    "status": "completed",
                    "outputs": [
                        { "type": "thought", "signature": "sig-abc" },
                        { "type": "function_call", "id": "call_1", "name": "NovelAI", "arguments": { "prompt": "1girl" } }
                    ],
                    "usage": {
                        "total_tokens": 12407,
                        "total_input_tokens": 12291,
                        "total_cached_tokens": 10211,
                        "total_output_tokens": 4,
                        "total_thought_tokens": 112
                    }
                }
            }),
            None,
        );
        let resp = acc.into_response();
        assert_eq!(resp.thinking_content.as_deref(), Some("先思考"));
        assert_eq!(resp.text.as_deref(), Some("好的，马上出图。"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "NovelAI");
        assert_eq!(resp.tool_calls[0].thought_signature.as_deref(), Some("sig-abc"));
        assert_eq!(resp.usage.prompt_tokens, Some(12291));
        assert_eq!(resp.usage.cache_read_tokens, Some(10211));
        assert_eq!(resp.usage.completion_tokens, Some(116));
    }
}
