use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::contexts::agent::ai::tokens::TokenUsage;
use crate::contexts::agent::types::ModelParamSettings;

#[derive(Debug, Clone, Copy, Serialize)]
pub enum ParameterScope {
    Model,
    Image,
    Video,
    Custom,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ParameterRegistration {
    pub key: &'static str,
    pub scope: ParameterScope,
}

const REGISTERED_PARAMETERS: &[ParameterRegistration] = &[
    ParameterRegistration {
        key: "temperature",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "top_p",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "max_tokens",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "frequency_penalty",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "presence_penalty",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "thinking_enabled",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "thinking_effort",
        scope: ParameterScope::Model,
    },
    ParameterRegistration {
        key: "aspect_ratio",
        scope: ParameterScope::Image,
    },
    ParameterRegistration {
        key: "image_size",
        scope: ParameterScope::Image,
    },
    ParameterRegistration {
        key: "video_mode",
        scope: ParameterScope::Video,
    },
    ParameterRegistration {
        key: "video_duration",
        scope: ParameterScope::Video,
    },
    ParameterRegistration {
        key: "video_resolution",
        scope: ParameterScope::Video,
    },
    ParameterRegistration {
        key: "generate_audio",
        scope: ParameterScope::Video,
    },
    ParameterRegistration {
        key: "watermark",
        scope: ParameterScope::Video,
    },
    ParameterRegistration {
        key: "custom",
        scope: ParameterScope::Custom,
    },
];

#[derive(Debug, Clone)]
pub struct ParameterFactory;

impl ParameterFactory {
    pub fn registered(&self) -> &'static [ParameterRegistration] {
        REGISTERED_PARAMETERS
    }

    pub fn build(
        &self,
        aspect_ratio: String,
        image_size: String,
        model: ModelParamSettings,
    ) -> GenerationParameters {
        let _ = self.registered();
        GenerationParameters {
            aspect_ratio,
            image_size,
            model,
            video_mode: None,
            video_duration: None,
            video_resolution: None,
            generate_audio: None,
            watermark: None,
            camera_fixed: None,
            seed: None,
            custom: Map::new(),
        }
    }
}

pub fn factory() -> ParameterFactory {
    ParameterFactory
}

#[derive(Debug, Clone)]
pub struct GenerationParameters {
    pub aspect_ratio: String,
    pub image_size: String,
    pub model: ModelParamSettings,
    pub video_mode: Option<String>,
    pub video_duration: Option<i64>,
    pub video_resolution: Option<String>,
    pub generate_audio: Option<bool>,
    pub watermark: Option<bool>,
    pub camera_fixed: Option<bool>,
    pub seed: Option<i64>,
    pub custom: Map<String, Value>,
}

impl GenerationParameters {
    #[allow(clippy::too_many_arguments)]
    pub fn with_video(
        mut self,
        mode: String,
        duration: i64,
        resolution: String,
        generate_audio: bool,
        watermark: bool,
        camera_fixed: Option<bool>,
        seed: Option<i64>,
    ) -> Self {
        self.video_mode = Some(mode);
        self.video_duration = Some(duration);
        self.video_resolution = Some(resolution);
        self.generate_audio = Some(generate_audio);
        self.watermark = Some(watermark);
        self.camera_fixed = camera_fixed;
        self.seed = seed;
        self
    }

    pub fn apply_model_params(&self, body: &mut Map<String, Value>) {
        if let Some(v) = self.model.temperature {
            body.insert("temperature".into(), json!(v));
        }
        if let Some(v) = self.model.top_p {
            body.insert("top_p".into(), json!(v));
        }
        if let Some(v) = self.model.max_tokens {
            body.insert("max_tokens".into(), json!(v));
        }
        if let Some(v) = self.model.frequency_penalty {
            body.insert("frequency_penalty".into(), json!(v));
        }
        if let Some(v) = self.model.presence_penalty {
            body.insert("presence_penalty".into(), json!(v));
        }
        for (key, value) in &self.custom {
            body.insert(key.clone(), value.clone());
        }
    }

    /// OpenAI Chat Completions / compatible endpoints: `reasoning_effort`.
    /// When set to `"default"` (or empty), omit `reasoning_effort` so the model
    /// uses its native default.
    pub fn apply_openai_reasoning_effort(&self, body: &mut Map<String, Value>) {
        if let Some(effort) = self.model.explicit_thinking_effort() {
            body.insert("reasoning_effort".into(), json!(effort));
        }
    }

    /// OpenAI Responses API (`sdk = "openai-responses"`, non-Volcengine):
    /// `reasoning: { effort?, summary: "auto" }`.
    pub fn apply_openai_responses_reasoning(&self, body: &mut Map<String, Value>) {
        if !self.model.is_thinking_enabled() {
            return;
        }
        let mut reasoning = Map::new();
        if let Some(effort) = self.model.explicit_thinking_effort() {
            reasoning.insert("effort".into(), json!(effort));
        }
        reasoning.insert("summary".into(), json!("auto"));
        body.insert("reasoning".into(), Value::Object(reasoning));
    }

    /// OpenRouter normalizes reasoning via the top-level `reasoning` object.
    /// Do not combine this with `reasoning_effort` or DeepSeek's `thinking` field.
    ///
    /// `exclude: false` asks the gateway to stream thought tokens. Gemini 3
    /// (and other reasoning models) otherwise think silently until OpenRouter's
    /// ~150s idle timeout kills the socket — typical on the post-tool writing
    /// turn of a long generation.
    pub fn apply_openrouter_reasoning(&self, body: &mut Map<String, Value>) {
        if self.model.is_thinking_enabled() {
            let mut reasoning = Map::new();
            if let Some(effort) = self.model.explicit_thinking_effort() {
                reasoning.insert("effort".into(), json!(effort));
            }
            reasoning.insert("enabled".into(), json!(true));
            reasoning.insert("exclude".into(), json!(false));
            body.insert("reasoning".into(), Value::Object(reasoning));
        } else if self.model.thinking_enabled == Some(false) {
            body.insert("reasoning".into(), json!({ "enabled": false }));
        }
    }

    /// DeepSeek Chat API: `thinking.type` + optional `reasoning_effort`
    /// (`none` / `low` / `high` / `max`).
    pub fn apply_deepseek_thinking(&self, body: &mut Map<String, Value>) {
        if self.model.is_thinking_enabled() {
            let effort = self.model.explicit_thinking_effort();
            if effort.as_deref() == Some("none") {
                body.insert("thinking".into(), json!({ "type": "disabled" }));
                body.insert("reasoning_effort".into(), json!("none"));
            } else {
                body.insert("thinking".into(), json!({ "type": "enabled" }));
                if let Some(e) = effort {
                    body.insert("reasoning_effort".into(), json!(e));
                }
            }
        } else {
            body.insert("thinking".into(), json!({ "type": "disabled" }));
        }
    }

    /// Volcengine Ark (Doubao) Chat Completions API requires an explicit
    /// `thinking.type`. If `reasoning_effort` is sent without
    /// `thinking.type: "enabled"`, Doubao defaults thinking to `disabled`
    /// and rejects the request.
    pub fn apply_volcengine_chat_thinking(&self, body: &mut Map<String, Value>) {
        if self.model.is_thinking_enabled() {
            body.insert("thinking".into(), json!({ "type": "enabled" }));
            if let Some(effort) = self.model.explicit_thinking_effort() {
                body.insert("reasoning_effort".into(), json!(effort));
            }
        } else {
            body.insert("thinking".into(), json!({ "type": "disabled" }));
        }
    }

    /// Volcengine Ark Responses API thinking controls.
    ///
    /// Docs use both:
    /// - `thinking.type`: `enabled` / `disabled` / `auto` (whether to think)
    /// - `reasoning.effort`: `minimal` | `low` | `medium` | `high` | `max`
    ///
    /// Without `thinking.type: "enabled"`, Ark may still bill reasoning tokens but
    /// only dump the chain on `response.completed` — skipping live
    /// `response.reasoning_summary_text.delta` SSE events.
    /// Ark rejects OpenAI-style `reasoning.summary` (`unknown field "summary"`)
    /// and Chat Completions top-level `reasoning_effort`.
    pub fn apply_volcengine_responses_reasoning(&self, body: &mut Map<String, Value>) {
        if self.model.is_thinking_enabled() {
            body.insert("thinking".into(), json!({ "type": "enabled" }));
            if let Some(effort) = self.model.explicit_thinking_effort() {
                body.insert("reasoning".into(), json!({ "effort": effort }));
            }
        } else {
            body.insert("thinking".into(), json!({ "type": "disabled" }));
            body.insert("reasoning".into(), json!({ "effort": "minimal" }));
        }
    }

    /// Moonshot / Kimi:
    /// - Kimi K3+ series (`kimi-k3*`): native thinking is always on and accepts
    ///   only top-level `reasoning_effort` (`low` / `high` / `max`); sending a
    ///   nested `thinking` object causes `invalid_request_error`.
    /// - Older Kimi K2 models: use `thinking: { type: "enabled", keep: "all" }`
    ///   / `{ type: "disabled" }`.
    pub fn apply_moonshot_thinking(&self, body: &mut Map<String, Value>, model: &str) {
        if is_kimi_k3_model(model) {
            if let Some(effort) = self.model.explicit_thinking_effort() {
                body.insert("reasoning_effort".into(), json!(effort));
            }
            return;
        }
        if self.model.is_thinking_enabled() {
            body.insert(
                "thinking".into(),
                json!({ "type": "enabled", "keep": "all" }),
            );
        } else {
            body.insert("thinking".into(), json!({ "type": "disabled" }));
        }
    }

    /// Route thinking/reasoning controls to the shape each upstream expects.
    pub fn apply_thinking_params(&self, body: &mut Map<String, Value>, endpoint: &str, model: &str) {
        if is_openrouter_endpoint(endpoint) {
            self.apply_openrouter_reasoning(body);
            return;
        }
        if is_deepseek_endpoint(endpoint) {
            self.apply_deepseek_thinking(body);
            return;
        }
        if is_volcengine_endpoint(endpoint) {
            self.apply_volcengine_chat_thinking(body);
            return;
        }
        if is_moonshot_endpoint(endpoint) {
            self.apply_moonshot_thinking(body, model);
            return;
        }
        self.apply_openai_reasoning_effort(body);
    }

    pub fn image_config(&self) -> Option<Value> {
        let mut image_config = Map::new();
        if self.aspect_ratio != "auto" {
            image_config.insert(
                "aspect_ratio".into(),
                Value::String(self.aspect_ratio.clone()),
            );
        }
        if self.image_size != "auto" {
            image_config.insert("image_size".into(), Value::String(self.image_size.clone()));
        }
        if image_config.is_empty() {
            None
        } else {
            Some(Value::Object(image_config))
        }
    }

    pub fn to_message_params_json(&self) -> Value {
        let mut params = Map::new();
        params.insert("aspect_ratio".into(), json!(self.aspect_ratio));
        params.insert("image_size".into(), json!(self.image_size));
        if let Some(value) = self.video_mode.as_ref() {
            params.insert("video_mode".into(), json!(value));
        }
        if let Some(value) = self.video_duration {
            params.insert("video_duration".into(), json!(value));
        }
        if let Some(value) = self.video_resolution.as_ref() {
            params.insert("video_resolution".into(), json!(value));
        }
        if let Some(value) = self.generate_audio {
            params.insert("generate_audio".into(), json!(value));
        }
        if let Some(value) = self.watermark {
            params.insert("watermark".into(), json!(value));
        }
        if let Some(value) = self.camera_fixed {
            params.insert("camera_fixed".into(), json!(value));
        }
        if let Some(value) = self.seed {
            params.insert("seed".into(), json!(value));
        }
        Value::Object(params)
    }

    pub fn to_message_params_with_usage(&self, usage: &TokenUsage) -> Value {
        let mut params = self
            .to_message_params_json()
            .as_object()
            .cloned()
            .unwrap_or_default();
        if !usage.is_empty() {
            params.insert("usage".into(), json!(usage));
        }
        Value::Object(params)
    }

    /// Same as [`Self::to_message_params_with_usage`], plus optional
    /// model thinking/reasoning text returned on the assistant turn.
    pub fn to_assistant_message_params(
        &self,
        usage: &TokenUsage,
        thinking_content: Option<&str>,
    ) -> Value {
        let mut v = self.to_message_params_with_usage(usage);
        let Some(t) = thinking_content.map(str::trim).filter(|s| !s.is_empty()) else {
            return v;
        };
        if let Some(obj) = v.as_object_mut() {
            obj.insert("thinking_content".into(), json!(t));
        }
        v
    }
}

fn is_openrouter_endpoint(endpoint: &str) -> bool {
    endpoint
        .trim()
        .to_ascii_lowercase()
        .contains("openrouter.ai")
}

fn is_deepseek_endpoint(endpoint: &str) -> bool {
    let e = endpoint.trim().to_ascii_lowercase();
    e.contains("deepseek.com") || e.contains("deepseek.ai")
}

pub fn is_volcengine_endpoint(endpoint: &str) -> bool {
    let e = endpoint.trim().to_ascii_lowercase();
    // Domestic Ark (`*.volces.com`) and international BytePlus Ark
    // (`*.bytepluses.com` / `*.byteplus.com`).
    e.contains("volces.com")
        || e.contains("volcengine.com")
        || e.contains("volcengine.cn")
        || e.contains("bytepluses.com")
        || e.contains("byteplus.com")
}

/// Stable key for Volcengine Session-cache thinking consistency checks.
/// Matches Responses `reasoning.effort` (or `default` / `minimal`).
pub fn thinking_cache_key(params: &GenerationParameters) -> String {
    if !params.model.is_thinking_enabled() {
        return "minimal".into();
    }
    params
        .model
        .explicit_thinking_effort()
        .unwrap_or_else(|| "default".into())
}

fn is_moonshot_endpoint(endpoint: &str) -> bool {
    let e = endpoint.trim().to_ascii_lowercase();
    e.contains("moonshot.cn")
        || e.contains("moonshot.ai")
        || e.contains("kimi.com")
        || e.contains("kimi.ai")
}

fn is_kimi_k3_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    m.contains("kimi-k3") || m.contains("kimi-k4")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contexts::agent::types::ModelParamSettings;

    fn params(thinking_enabled: bool) -> GenerationParameters {
        params_with(thinking_enabled, Some("high"))
    }

    fn params_with(thinking_enabled: bool, effort: Option<&str>) -> GenerationParameters {
        factory().build(
            "auto".into(),
            "auto".into(),
            ModelParamSettings {
                thinking_enabled: Some(thinking_enabled),
                thinking_effort: effort.map(str::to_string),
                ..Default::default()
            },
        )
    }

    #[test]
    fn volcengine_thinking_enabled_sends_reasoning_effort_and_enabled_type() {
        let p = params(true);
        let mut body = Map::new();
        p.apply_thinking_params(
            &mut body,
            "https://ark.cn-beijing.volces.com/api/v3/chat/completions",
            "doubao-seed-2.1-pro",
        );
        assert_eq!(
            body.get("reasoning_effort").and_then(Value::as_str),
            Some("high")
        );
        assert_eq!(
            body.get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("enabled")
        );

        let p_def = params_with(true, Some("default"));
        let mut body_def = Map::new();
        p_def.apply_thinking_params(
            &mut body_def,
            "https://ark.cn-beijing.volces.com/api/v3/chat/completions",
            "doubao-seed-2.1-pro",
        );
        assert!(!body_def.contains_key("reasoning_effort"));
        assert_eq!(
            body_def
                .get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("enabled")
        );
    }

    #[test]
    fn byteplus_is_volcengine_endpoint() {
        assert!(is_volcengine_endpoint(
            "https://ark.ap-southeast.bytepluses.com/api/v3/responses"
        ));
        assert!(is_volcengine_endpoint(
            "https://ark.ap-southeast.byteplus.com/api/v3/responses"
        ));
        assert!(!is_volcengine_endpoint(
            "https://api.openai.com/v1/responses"
        ));
    }

    #[test]
    fn openai_responses_uses_reasoning_object_with_summary() {
        let p = params_with(true, Some("xhigh"));
        let mut body = Map::new();
        p.apply_openai_responses_reasoning(&mut body);
        assert_eq!(
            body.get("reasoning")
                .and_then(|v| v.get("effort"))
                .and_then(Value::as_str),
            Some("xhigh")
        );
        assert_eq!(
            body.get("reasoning")
                .and_then(|v| v.get("summary"))
                .and_then(Value::as_str),
            Some("auto")
        );
        assert!(!body.contains_key("reasoning_effort"));

        let p_def = params_with(true, Some("default"));
        let mut body_def = Map::new();
        p_def.apply_openai_responses_reasoning(&mut body_def);
        assert!(body_def
            .get("reasoning")
            .and_then(|v| v.get("effort"))
            .is_none());
        assert_eq!(
            body_def
                .get("reasoning")
                .and_then(|v| v.get("summary"))
                .and_then(Value::as_str),
            Some("auto")
        );
    }

    #[test]
    fn volcengine_responses_uses_reasoning_effort_object() {
        let p = params(true);
        let mut body = Map::new();
        p.apply_volcengine_responses_reasoning(&mut body);
        assert_eq!(
            body.get("reasoning")
                .and_then(|v| v.get("effort"))
                .and_then(Value::as_str),
            Some("high")
        );
        assert_eq!(
            body.get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("enabled")
        );
        assert!(body
            .get("reasoning")
            .and_then(|v| v.get("summary"))
            .is_none());
        assert!(!body.contains_key("reasoning_effort"));

        let off = params(false);
        let mut body_off = Map::new();
        off.apply_volcengine_responses_reasoning(&mut body_off);
        assert_eq!(
            body_off
                .get("reasoning")
                .and_then(|v| v.get("effort"))
                .and_then(Value::as_str),
            Some("minimal")
        );
        assert_eq!(
            body_off
                .get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("disabled")
        );
    }

    #[test]
    fn volcengine_thinking_disabled_sends_disabled_type_only() {
        let p = params(false);
        let mut body = Map::new();
        p.apply_thinking_params(
            &mut body,
            "https://ark.cn-beijing.volces.com/api/v3/chat/completions",
            "doubao-seed-2.1-pro",
        );
        assert!(!body.contains_key("reasoning_effort"));
        assert_eq!(
            body.get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("disabled")
        );
    }

    #[test]
    fn moonshot_k2_vs_k3_thinking() {
        // K2 uses thinking object only
        let p = params(true);
        let mut body_k2 = Map::new();
        p.apply_thinking_params(
            &mut body_k2,
            "https://api.moonshot.cn/v1/chat/completions",
            "kimi-k2.5",
        );
        assert!(!body_k2.contains_key("reasoning_effort"));
        assert_eq!(
            body_k2
                .get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("enabled")
        );
        assert_eq!(
            body_k2
                .get("thinking")
                .and_then(|v| v.get("keep"))
                .and_then(Value::as_str),
            Some("all")
        );

        // K3 uses top-level reasoning_effort and omits thinking object
        let mut body_k3 = Map::new();
        p.apply_thinking_params(
            &mut body_k3,
            "https://api.moonshot.cn/v1/chat/completions",
            "kimi-k3.1-pro",
        );
        assert_eq!(
            body_k3.get("reasoning_effort").and_then(Value::as_str),
            Some("high")
        );
        assert!(!body_k3.contains_key("thinking"));
    }

    #[test]
    fn moonshot_k2_thinking_disabled_omits_keep() {
        let p = params(false);
        let mut body = Map::new();
        p.apply_thinking_params(
            &mut body,
            "https://api.moonshot.cn/v1/chat/completions",
            "kimi-k2.5",
        );
        assert!(!body.contains_key("reasoning_effort"));
        assert_eq!(
            body.get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("disabled")
        );
        assert!(body.get("thinking").and_then(|v| v.get("keep")).is_none());
    }

    #[test]
    fn deepseek_thinking_and_effort() {
        let p = params_with(true, Some("max"));
        let mut body = Map::new();
        p.apply_thinking_params(
            &mut body,
            "https://api.deepseek.com/v1/chat/completions",
            "deepseek-v4-pro",
        );
        assert_eq!(
            body.get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("enabled")
        );
        assert_eq!(
            body.get("reasoning_effort").and_then(Value::as_str),
            Some("max")
        );

        let p_none = params_with(true, Some("none"));
        let mut body_none = Map::new();
        p_none.apply_thinking_params(
            &mut body_none,
            "https://api.deepseek.com/v1/chat/completions",
            "deepseek-v4-pro",
        );
        assert_eq!(
            body_none
                .get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Value::as_str),
            Some("disabled")
        );
        assert_eq!(
            body_none.get("reasoning_effort").and_then(Value::as_str),
            Some("none")
        );
    }

    #[test]
    fn openrouter_thinking_streams_reasoning_tokens() {
        let p = params(true);
        let mut body = Map::new();
        p.apply_thinking_params(
            &mut body,
            "https://openrouter.ai/api/v1/chat/completions",
            "anthropic/claude-sonnet-4",
        );
        assert_eq!(
            body.get("reasoning")
                .and_then(|v| v.get("effort"))
                .and_then(Value::as_str),
            Some("high")
        );
        assert_eq!(
            body.get("reasoning")
                .and_then(|v| v.get("exclude"))
                .and_then(Value::as_bool),
            Some(false)
        );
        assert!(body.get("reasoning_effort").is_none());

        let p_off = params(false);
        let mut body_off = Map::new();
        p_off.apply_thinking_params(
            &mut body_off,
            "https://openrouter.ai/api/v1/chat/completions",
            "anthropic/claude-sonnet-4",
        );
        assert_eq!(
            body_off
                .get("reasoning")
                .and_then(|v| v.get("enabled"))
                .and_then(Value::as_bool),
            Some(false)
        );
    }
}
