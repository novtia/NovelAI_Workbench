use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const DEFAULT_HISTORY_TURNS: i64 = 12;
pub const DEFAULT_AGENT_LOOP_MAX_RETRIES: i64 = 3;
pub const MAX_AGENT_LOOP_MAX_RETRIES: i64 = 20;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelParamSettings {
    #[serde(default, alias = "temperature")]
    pub temperature: Option<f64>,
    #[serde(default, alias = "top_p")]
    pub top_p: Option<f64>,
    #[serde(default, alias = "max_tokens")]
    pub max_tokens: Option<i64>,
    #[serde(default, alias = "frequency_penalty")]
    pub frequency_penalty: Option<f64>,
    #[serde(default, alias = "presence_penalty")]
    pub presence_penalty: Option<f64>,
    #[serde(default, alias = "thinking_enabled")]
    pub thinking_enabled: Option<bool>,
    #[serde(default, alias = "thinking_effort")]
    pub thinking_effort: Option<String>,
    #[serde(default)]
    pub persona: Option<String>,
    /// 是否开启 `/NSFW` 文件阅读模式（用户输入写入 `input.txt`，由模型调用 `ReadUserInput` 读取）。
    #[serde(default, alias = "nsfw_input_mode")]
    pub nsfw_input_mode: bool,
    /// 当前会话绑定的漫画项目 ID（为空表示不限制项目范围）。
    #[serde(default, alias = "project_id", skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Gemini Interactions 会话冻结基线：锁死首轮顶层 `system_instruction`，
    /// 后续模式切换 / 设置变更通过 `system_input` 增量下发以保住前缀缓存。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactions_baseline: Option<InteractionsSessionBaseline>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionsSessionBaseline {
    pub frozen_system_prompt: String,
    pub last_agent_type: String,
    pub last_bubble_mode: String,
}

impl ModelParamSettings {
    pub fn resolved_persona(&self) -> Option<String> {
        self.persona
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    pub fn resolved_project_id(&self) -> Option<String> {
        self.project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    pub fn is_thinking_enabled(&self) -> bool {
        self.thinking_enabled.unwrap_or(false)
    }

    /// Explicit thinking effort chosen by the user, or `None` when thinking is
    /// disabled or set to `"default"` / empty (meaning: let upstream use its
    /// own native default effort).
    pub fn explicit_thinking_effort(&self) -> Option<String> {
        if !self.is_thinking_enabled() {
            return None;
        }
        self.thinking_effort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
            .map(|s| s.to_ascii_lowercase())
    }

    pub fn resolved_thinking_effort(&self) -> Option<String> {
        if !self.is_thinking_enabled() {
            return None;
        }
        Some(
            self.explicit_thinking_effort()
                .unwrap_or_else(|| "high".into()),
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelPricing {
    #[serde(default, rename = "inputPer1M", skip_serializing_if = "Option::is_none")]
    pub input_per_1m: Option<f64>,
    #[serde(default, rename = "outputPer1M", skip_serializing_if = "Option::is_none")]
    pub output_per_1m: Option<f64>,
    #[serde(default, rename = "cacheReadPer1M", skip_serializing_if = "Option::is_none")]
    pub cache_read_per_1m: Option<f64>,
    #[serde(default, rename = "cacheWritePer1M", skip_serializing_if = "Option::is_none")]
    pub cache_write_per_1m: Option<f64>,
}

impl ModelPricing {
    pub fn is_empty(&self) -> bool {
        self.input_per_1m.is_none()
            && self.output_per_1m.is_none()
            && self.cache_read_per_1m.is_none()
            && self.cache_write_per_1m.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelServiceModel {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, alias = "context_window")]
    pub context_window: Option<i64>,
    #[serde(default, alias = "max_output_tokens", skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ModelPricing>,
    #[serde(default, alias = "input_modalities", skip_serializing_if = "Option::is_none")]
    pub input_modalities: Option<Vec<String>>,
    #[serde(default, alias = "output_modalities", skip_serializing_if = "Option::is_none")]
    pub output_modalities: Option<Vec<String>>,
    #[serde(default, alias = "route_providers", skip_serializing_if = "Vec::is_empty")]
    pub route_providers: Vec<String>,
}

fn default_enabled() -> bool {
    true
}

fn default_provider_sdk() -> String {
    "openai".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProvider {
    pub id: String,
    pub name: String,
    #[serde(default = "default_provider_sdk")]
    pub sdk: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default, alias = "api_key")]
    pub api_key: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, alias = "context_cache_enabled")]
    pub context_cache_enabled: bool,
    #[serde(default, alias = "safety_threshold", skip_serializing_if = "Option::is_none")]
    pub safety_threshold: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paygo: Option<String>,
    #[serde(default, alias = "batch_mode")]
    pub batch_mode: bool,
    #[serde(default, alias = "batch_gcs_bucket")]
    pub batch_gcs_bucket: String,
    #[serde(default)]
    pub models: Vec<ModelServiceModel>,
}

impl ModelProvider {
    pub fn vertex_batch_mode(&self) -> bool {
        false
    }

    pub fn vertex_safety_threshold(&self) -> Option<String> {
        self.safety_threshold.clone()
    }

    pub fn vertex_paygo(&self) -> Option<String> {
        self.paygo.clone()
    }

    pub fn route_providers_for(&self, model: &str) -> Vec<String> {
        self.models
            .iter()
            .find(|m| m.id == model)
            .map(|m| m.route_providers.clone())
            .unwrap_or_default()
    }

    pub fn is_configured(&self) -> bool {
        self.enabled && !self.endpoint.trim().is_empty() && !self.api_key.trim().is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicModelProvider {
    pub id: String,
    pub name: String,
    pub sdk: String,
    pub endpoint: String,
    pub has_api_key: bool,
    pub key_hint: String,
    #[serde(default)]
    pub key_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_account_email: Option<String>,
    pub enabled: bool,
    pub context_cache_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safety_threshold: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paygo: Option<String>,
    pub models: Vec<ModelServiceModel>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ToolReturnMode {
    #[default]
    Filter,
    Whitelist,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolCustomConfig {
    /// 覆盖工具暴露给模型的总说明；留空则使用内置说明。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description_override: Option<String>,
    /// 关闭的顶层入参字段名：从发给模型的 Schema 中移除，并在执行前拦截剥离。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_params: Vec<String>,
    /// 覆盖单个入参字段的说明文案（schema.properties[k].description）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub param_descriptions: BTreeMap<String, String>,
    /// 入参默认值或锁定值（模型省略时自动注入；若同时在 locked_params 中则强制覆盖）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub param_defaults: BTreeMap<String, Value>,
    /// 强制锁定的入参字段名（无论模型传入何值，均强制覆盖为 param_defaults[k]）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked_params: Vec<String>,
    /// 是否向大模型回传视觉图片附件（None/Some(true) 为回传，Some(false) 为仅前端展示不回传模型）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_images: Option<bool>,
    /// 返回 JSON 字段过滤模式：filter=黑名单排除，whitelist=白名单仅保留。
    #[serde(default)]
    pub return_mode: ToolReturnMode,
    /// filter 模式下要排除的返回字段路径（支持顶层键及 a.b / arr[].field 路径）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_return_fields: Vec<String>,
    /// whitelist 模式下仅保留的返回字段路径。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_return_fields: Vec<String>,
    /// 每次工具成功返回给模型时自动附加的自定义提示语。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_return_note: Option<String>,
}

impl ToolCustomConfig {
    pub fn is_empty(&self) -> bool {
        self.description_override
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
            && self.disabled_params.is_empty()
            && self.param_descriptions.is_empty()
            && self.param_defaults.is_empty()
            && self.locked_params.is_empty()
            && self.return_images.is_none()
            && self.return_mode == ToolReturnMode::Filter
            && self.disabled_return_fields.is_empty()
            && self.allowed_return_fields.is_empty()
            && self
                .extra_return_note
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettings {
    pub default_provider_id: String,
    pub default_model: String,
    pub quick_provider_id: String,
    pub quick_model: String,
    pub system_prompt: String,
    pub history_turns: i64,
    pub default_params: ModelParamSettings,
    pub disabled_tools: Vec<String>,
    pub tool_descriptions: BTreeMap<String, String>,
    #[serde(default)]
    pub tool_configs: BTreeMap<String, ToolCustomConfig>,
    pub max_retries: i64,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            default_provider_id: String::new(),
            default_model: String::new(),
            quick_provider_id: String::new(),
            quick_model: String::new(),
            system_prompt: String::new(),
            history_turns: DEFAULT_HISTORY_TURNS,
            default_params: ModelParamSettings::default(),
            disabled_tools: Vec::new(),
            tool_descriptions: BTreeMap::new(),
            tool_configs: BTreeMap::new(),
            max_retries: DEFAULT_AGENT_LOOP_MAX_RETRIES,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSession {
    pub id: String,
    pub title: String,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub agent_type: String,
    pub system_prompt: String,
    pub history_turns: i64,
    pub llm_params: ModelParamSettings,
    pub parent_session_id: Option<String>,
    pub is_temporary: bool,
    pub context_window: Option<i64>,
    pub context_window_used: i64,
    pub last_response_id: Option<String>,
    pub cache_thinking_key: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSummary {
    pub id: String,
    pub title: String,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub agent_type: String,
    pub updated_at: i64,
    pub created_at: i64,
    pub message_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAttachment {
    pub id: String,
    pub session_id: String,
    pub message_id: Option<String>,
    pub role: String,
    pub mime: String,
    pub rel_path: String,
    pub blob_hash: Option<String>,
    pub url: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub bytes: i64,
    pub ord: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub text: Option<String>,
    pub params: serde_json::Value,
    pub attachments: Vec<AgentAttachment>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWithMessages {
    pub session: AgentSession,
    pub messages: Vec<AgentMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgent {
    pub agent_type: String,
    pub name: String,
    pub when_to_use: String,
    pub system_prompt: String,
    pub model: Option<String>,
    pub tools: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutputFieldDto {
    pub key: String,
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolSpecDto {
    pub name: String,
    pub description: String,
    pub builtin_description: String,
    pub read_only: bool,
    pub disabled: bool,
    pub schema: Value,
    pub supports_image_return: bool,
    pub output_fields: Vec<ToolOutputFieldDto>,
    pub config: ToolCustomConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSummaryDto {
    pub agent_type: String,
    pub name: String,
    pub when_to_use: String,
    pub builtin: bool,
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageTotals {
    pub messages: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub avg_ttft_ms: Option<f64>,
    pub avg_tps: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentModelUsageStat {
    pub model: String,
    pub provider: String,
    pub messages: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub avg_ttft_ms: Option<f64>,
    pub avg_tps: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDailyUsageStat {
    pub date: String,
    pub messages: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub cache_read_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionUsageStat {
    pub session_id: String,
    pub title: String,
    pub messages: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub total_tokens: i64,
    pub cache_read_tokens: i64,
    pub last_active_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUsageStats {
    pub days: Option<i64>,
    pub totals: AgentUsageTotals,
    pub current_session: Option<AgentSessionUsageStat>,
    pub by_model: Vec<AgentModelUsageStat>,
    pub by_day: Vec<AgentDailyUsageStat>,
    pub by_session: Vec<AgentSessionUsageStat>,
}

/// 单轮对话中 Agent 对工作台执行的一次写入变更记录（支持逆序回滚与正序重放）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnWorkbenchOp {
    pub id: String,
    pub session_id: String,
    pub message_id: String,
    pub seq: i64,
    pub tool_name: String,
    pub op_kind: String,
    pub summary: String,
    pub before_json: Option<Value>,
    pub after_json: Option<Value>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WithdrawChangeSummary {
    pub tool_name: String,
    pub op_kind: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WithdrawPreview {
    pub message_id: String,
    pub removed_message_count: i64,
    pub removed_turn_count: i64,
    pub has_workbench_changes: bool,
    pub changes: Vec<WithdrawChangeSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WithdrawResult {
    pub text: String,
    pub attachments: Vec<AgentAttachment>,
    pub snapshot_id: String,
    pub rolled_back_workbench: bool,
    pub rollback_applied: usize,
    pub rollback_warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studio_restore: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSnapshotSummary {
    pub id: String,
    pub session_id: String,
    pub label: String,
    pub trigger_kind: String,
    pub anchor_message_id: Option<String>,
    pub message_count: i64,
    pub workbench_change_count: i64,
    pub rolled_back_workbench: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSnapshotRecord {
    pub id: String,
    pub session_id: String,
    pub label: String,
    pub trigger_kind: String,
    pub anchor_message_id: Option<String>,
    pub message_count: i64,
    pub messages: Vec<AgentMessage>,
    pub turn_ops: Vec<TurnWorkbenchOp>,
    pub rolled_back_workbench: bool,
    pub studio_state: Option<Value>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreSnapshotResult {
    pub session: SessionWithMessages,
    pub backup_snapshot_id: String,
    pub restored_workbench: bool,
    pub restore_applied: usize,
    pub restore_warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub studio_restore: Option<Value>,
}
