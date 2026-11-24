//! LLM 供应商配置与敏感 API Key 保险箱：`secrets/agent_providers.json`。
//! 与 `secrets/accounts.json` / `secrets/media_sites.json` 一致，不进入 `events.sqlite`。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::error::{AppError, AppResult};
use super::types::{ModelProvider, ModelServiceModel, PublicModelProvider};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct VaultFile {
    #[serde(default)]
    providers: Vec<ModelProvider>,
}

pub struct ProvidersVault {
    path: PathBuf,
    lock: Mutex<()>,
}

fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = k.chars().collect();
    if chars.len() <= 8 {
        return "••••".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

fn default_providers() -> Vec<ModelProvider> {
    vec![
        ModelProvider {
            id: "openai".into(),
            name: "OpenAI".into(),
            sdk: "openai".into(),
            endpoint: "https://api.openai.com/v1/chat/completions".into(),
            api_key: String::new(),
            enabled: false,
            context_cache_enabled: false,
            safety_threshold: None,
            paygo: None,
            batch_mode: false,
            batch_gcs_bucket: String::new(),
            models: vec![
                ModelServiceModel {
                    id: "gpt-4.1".into(),
                    name: "GPT-4.1".into(),
                    group: "OpenAI".into(),
                    capabilities: vec!["vision".into(), "tools".into()],
                    context_window: Some(1_047_576),
                    max_output_tokens: Some(32_768),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
                ModelServiceModel {
                    id: "o4-mini".into(),
                    name: "o4-mini".into(),
                    group: "OpenAI".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(200_000),
                    max_output_tokens: Some(100_000),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
            ],
        },
        ModelProvider {
            id: "openrouter".into(),
            name: "OpenRouter".into(),
            sdk: "openai".into(),
            endpoint: "https://openrouter.ai/api/v1/chat/completions".into(),
            api_key: String::new(),
            enabled: false,
            context_cache_enabled: false,
            safety_threshold: None,
            paygo: None,
            batch_mode: false,
            batch_gcs_bucket: String::new(),
            models: vec![
                ModelServiceModel {
                    id: "anthropic/claude-sonnet-4".into(),
                    name: "Claude Sonnet 4".into(),
                    group: "Anthropic".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(200_000),
                    max_output_tokens: Some(64_000),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
                ModelServiceModel {
                    id: "google/gemini-2.5-pro".into(),
                    name: "Gemini 2.5 Pro".into(),
                    group: "Google".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(1_048_576),
                    max_output_tokens: Some(65_536),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
            ],
        },
        ModelProvider {
            id: "deepseek".into(),
            name: "DeepSeek".into(),
            sdk: "openai".into(),
            endpoint: "https://api.deepseek.com/v1/chat/completions".into(),
            api_key: String::new(),
            enabled: false,
            context_cache_enabled: false,
            safety_threshold: None,
            paygo: None,
            batch_mode: false,
            batch_gcs_bucket: String::new(),
            models: vec![
                ModelServiceModel {
                    id: "deepseek-chat".into(),
                    name: "DeepSeek Chat".into(),
                    group: "DeepSeek".into(),
                    capabilities: vec!["tools".into()],
                    context_window: Some(128_000),
                    max_output_tokens: Some(8_192),
                    pricing: None,
                    input_modalities: Some(vec!["text".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
                ModelServiceModel {
                    id: "deepseek-reasoner".into(),
                    name: "DeepSeek Reasoner".into(),
                    group: "DeepSeek".into(),
                    capabilities: vec!["reasoning".into(), "tools".into()],
                    context_window: Some(128_000),
                    max_output_tokens: Some(64_000),
                    pricing: None,
                    input_modalities: Some(vec!["text".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
            ],
        },
        ModelProvider {
            id: "claude".into(),
            name: "Anthropic Claude".into(),
            sdk: "claude".into(),
            endpoint: "https://api.anthropic.com/v1/messages".into(),
            api_key: String::new(),
            enabled: false,
            context_cache_enabled: false,
            safety_threshold: None,
            paygo: None,
            batch_mode: false,
            batch_gcs_bucket: String::new(),
            models: vec![ModelServiceModel {
                id: "claude-sonnet-4-20250514".into(),
                name: "Claude Sonnet 4".into(),
                group: "Claude".into(),
                capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                context_window: Some(200_000),
                max_output_tokens: Some(64_000),
                pricing: None,
                input_modalities: Some(vec!["text".into(), "image".into()]),
                output_modalities: Some(vec!["text".into()]),
                route_providers: Vec::new(),
            }],
        },
        ModelProvider {
            id: "gemini".into(),
            name: "Google Gemini".into(),
            sdk: "gemini".into(),
            endpoint: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: String::new(),
            enabled: false,
            context_cache_enabled: false,
            safety_threshold: None,
            paygo: None,
            batch_mode: false,
            batch_gcs_bucket: String::new(),
            models: vec![
                ModelServiceModel {
                    id: "gemini-2.5-pro".into(),
                    name: "Gemini 2.5 Pro".into(),
                    group: "Gemini".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(1_048_576),
                    max_output_tokens: Some(65_536),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
                ModelServiceModel {
                    id: "gemini-2.5-flash".into(),
                    name: "Gemini 2.5 Flash".into(),
                    group: "Gemini".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(1_048_576),
                    max_output_tokens: Some(65_536),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
            ],
        },
        ModelProvider {
            id: "vertex".into(),
            name: "Google Vertex AI".into(),
            sdk: "vertex".into(),
            endpoint: "https://aiplatform.googleapis.com/v1/projects/{project}/locations/global/publishers/google/models/{model}:generateContent".into(),
            api_key: String::new(),
            enabled: false,
            context_cache_enabled: false,
            safety_threshold: None,
            paygo: None,
            batch_mode: false,
            batch_gcs_bucket: String::new(),
            models: vec![
                ModelServiceModel {
                    id: "gemini-2.5-pro".into(),
                    name: "Gemini 2.5 Pro".into(),
                    group: "Vertex".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(1_048_576),
                    max_output_tokens: Some(65_536),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
                ModelServiceModel {
                    id: "gemini-2.5-flash".into(),
                    name: "Gemini 2.5 Flash".into(),
                    group: "Vertex".into(),
                    capabilities: vec!["vision".into(), "reasoning".into(), "tools".into()],
                    context_window: Some(1_048_576),
                    max_output_tokens: Some(65_536),
                    pricing: None,
                    input_modalities: Some(vec!["text".into(), "image".into()]),
                    output_modalities: Some(vec!["text".into()]),
                    route_providers: Vec::new(),
                },
            ],
        },
    ]
}

impl ProvidersVault {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_unlocked(&self) -> Vec<ModelProvider> {
        let Ok(raw) = std::fs::read_to_string(&self.path) else {
            return default_providers();
        };
        let Ok(file) = serde_json::from_str::<VaultFile>(&raw) else {
            return default_providers();
        };
        if file.providers.is_empty() {
            default_providers()
        } else {
            file.providers
        }
    }

    fn write_unlocked(&self, providers: &[ModelProvider]) -> AppResult<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(&VaultFile {
            providers: providers.to_vec(),
        })?;
        std::fs::write(&self.path, body)?;
        Ok(())
    }

    pub fn list(&self) -> Vec<ModelProvider> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.read_unlocked()
    }

    pub fn list_public(&self) -> Vec<PublicModelProvider> {
        self.list().into_iter().map(to_public).collect()
    }

    pub fn get(&self, id: &str) -> Option<ModelProvider> {
        self.list().into_iter().find(|p| p.id == id)
    }

    /// 新增或更新供应商。`apiKey` 留空或省略时保留原有密钥；显式传 `clearApiKey: true` 才清空。
    pub fn save(&self, id: Option<&str>, patch: &Value) -> AppResult<PublicModelProvider> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.read_unlocked();

        let target_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                patch
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_string)
            .unwrap_or_else(|| format!("custom-{}", ulid::Ulid::new().to_string().to_lowercase()));

        let existing = list.iter().position(|p| p.id == target_id);
        let mut prov = existing
            .map(|idx| list[idx].clone())
            .unwrap_or_else(|| ModelProvider {
                id: target_id.clone(),
                name: "自定义供应商".into(),
                sdk: "openai".into(),
                endpoint: String::new(),
                api_key: String::new(),
                enabled: true,
                context_cache_enabled: false,
                safety_threshold: None,
                paygo: None,
                batch_mode: false,
                batch_gcs_bucket: String::new(),
                models: Vec::new(),
            });

        if let Some(name) = patch.get("name").and_then(Value::as_str) {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                prov.name = trimmed.to_string();
            }
        }
        if let Some(sdk) = patch.get("sdk").and_then(Value::as_str) {
            let trimmed = sdk.trim();
            if !trimmed.is_empty() {
                prov.sdk = trimmed.to_string();
            }
        }
        if let Some(endpoint) = patch.get("endpoint").and_then(Value::as_str) {
            prov.endpoint = endpoint.trim().to_string();
        }
        if patch
            .get("clearApiKey")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            prov.api_key.clear();
        } else if let Some(key) = patch
            .get("apiKey")
            .or_else(|| patch.get("api_key"))
            .and_then(Value::as_str)
        {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                prov.api_key = trimmed.to_string();
            }
        }
        if let Some(enabled) = patch.get("enabled").and_then(Value::as_bool) {
            prov.enabled = enabled;
        }
        if let Some(cc) = patch
            .get("contextCacheEnabled")
            .or_else(|| patch.get("context_cache_enabled"))
            .and_then(Value::as_bool)
        {
            prov.context_cache_enabled = cc;
        }
        if let Some(safety) = patch
            .get("safetyThreshold")
            .or_else(|| patch.get("safety_threshold"))
        {
            prov.safety_threshold = safety
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if let Some(paygo) = patch.get("paygo") {
            prov.paygo = paygo
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
        if let Some(models_val) = patch.get("models") {
            if let Ok(models) = serde_json::from_value::<Vec<ModelServiceModel>>(models_val.clone())
            {
                prov.models = models;
            }
        }

        let public = to_public(prov.clone());
        match existing {
            Some(idx) => list[idx] = prov,
            None => list.push(prov),
        }
        self.write_unlocked(&list)?;
        Ok(public)
    }

    pub fn delete(&self, id: &str) -> AppResult<()> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.read_unlocked();
        let before = list.len();
        list.retain(|p| p.id != id);
        if list.len() == before {
            return Err(AppError::NotFound(format!("provider not found: {id}")));
        }
        self.write_unlocked(&list)?;
        Ok(())
    }
}

fn inspect_api_key_meta(raw: &str) -> (bool, String, String, Option<String>) {
    let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return (false, String::new(), String::new(), None);
    }
    if trimmed.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if v.get("type").and_then(Value::as_str) == Some("service_account") {
                let email = v
                    .get("client_email")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let hint = email
                    .as_deref()
                    .map(|e| format!("SA: {e}"))
                    .unwrap_or_else(|| "服务账号 JSON".into());
                return (true, hint, "service_account".into(), email);
            }
        }
    }
    (true, mask_key(trimmed), "api_key".into(), None)
}

fn to_public(p: ModelProvider) -> PublicModelProvider {
    let (has_api_key, key_hint, key_kind, service_account_email) =
        inspect_api_key_meta(&p.api_key);
    PublicModelProvider {
        id: p.id,
        name: p.name,
        sdk: p.sdk,
        endpoint: p.endpoint,
        has_api_key,
        key_hint,
        key_kind,
        service_account_email,
        enabled: p.enabled,
        context_cache_enabled: p.context_cache_enabled,
        safety_threshold: p.safety_threshold,
        paygo: p.paygo,
        models: p.models,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vault_masks_key_and_preserves_on_empty_patch() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ProvidersVault::new(dir.path().join("agent_providers.json"));
        let saved = vault
            .save(
                Some("openai"),
                &json!({
                    "enabled": true,
                    "apiKey": "sk-test-1234567890abcd"
                }),
            )
            .unwrap();
        assert!(saved.has_api_key);
        assert_eq!(saved.key_hint, "sk-t…abcd");
        assert_eq!(saved.key_kind, "api_key");
        assert!(saved.service_account_email.is_none());

        // Updating name without apiKey keeps the secret intact
        let updated = vault
            .save(Some("openai"), &json!({ "name": "OpenAI Main", "apiKey": "" }))
            .unwrap();
        assert!(updated.has_api_key);
        assert_eq!(vault.get("openai").unwrap().api_key, "sk-test-1234567890abcd");
    }

    #[test]
    fn vault_extracts_vertex_service_account_metadata_and_options() {
        let dir = tempfile::tempdir().unwrap();
        let vault = ProvidersVault::new(dir.path().join("agent_providers.json"));
        let sa_json = json!({
            "type": "service_account",
            "project_id": "my-gcp-proj",
            "client_email": "bot@my-gcp-proj.iam.gserviceaccount.com",
            "private_key": "-----BEGIN PRIVATE KEY-----\nFAKE\n-----END PRIVATE KEY-----\n"
        })
        .to_string();
        let saved = vault
            .save(
                Some("vertex"),
                &json!({
                    "enabled": true,
                    "apiKey": sa_json,
                    "endpoint": "https://aiplatform.googleapis.com/v1/projects/my-gcp-proj/locations/global/publishers/google/models/{model}:generateContent",
                    "paygo": "priority",
                    "safetyThreshold": "none"
                }),
            )
            .unwrap();
        assert!(saved.has_api_key);
        assert_eq!(saved.key_kind, "service_account");
        assert_eq!(
            saved.service_account_email.as_deref(),
            Some("bot@my-gcp-proj.iam.gserviceaccount.com")
        );
        assert_eq!(saved.paygo.as_deref(), Some("priority"));
        assert_eq!(saved.safety_threshold.as_deref(), Some("none"));
    }
}
