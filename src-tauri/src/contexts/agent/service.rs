//! Agent 应用服务：装配工具池、多供应商引擎、会话流式调度与子代理宿主。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use super::ai::agent::config::definition::{AgentDefinition, AgentSource};
use super::ai::agent::config::mcp::StaticMcpRegistry;
use super::ai::agent::config::registry::AgentRegistry;
use super::ai::agent::core::attachment::Attachment;
use super::ai::agent::core::permission::{DefaultModeResolver, PlanModeResolver};
use super::ai::agent::core::task::TaskStore;
use super::ai::agent::exec::engine::{ProviderEngine, ProviderQueryEngine};
use super::ai::agent::exec::query::{QueryEngine, ToolEventCallback};
use super::ai::agent::exec::runner::{run_agent, RunAgentParams, RunAgentResult};
use super::ai::agent::tools::agent_tool::{
    AgentTool, ChatRequestFactory, ChildStreamHooks, SpawnedTempSession, SubagentSessionHost,
};
use super::ai::agent::tools::artist_tags::ArtistTagsTool;
use super::ai::agent::tools::ask_user::AskUserTool;
use super::ai::agent::tools::basket::ArtistBasketTool;
use super::ai::agent::tools::fix_tool_call::FixToolCallTool;
use super::ai::agent::tools::gallery::GallerySearchTool;
use super::ai::agent::tools::gallery_project::GalleryProjectTool;
use super::ai::agent::tools::media::MediaDanbooruTool;
use super::ai::agent::tools::novelai::NovelAITool;
use super::ai::agent::tools::novelai_inpaint::NovelAIInpaintTool;
use super::ai::agent::tools::prompt_card::PromptCardTool;
use super::ai::agent::tools::prompt_registry::{PromptAnswer, PromptAnswerItem, PromptRegistry};
use super::ai::agent::tools::comic_typeset::ComicTypesetTool;
use super::ai::agent::tools::image_overlay::ImageOverlayTool;
use super::ai::agent::tools::read_image::ReadImageTool;
use super::ai::agent::tools::read_skill::ReadSkillTool;
use super::ai::agent::tools::read_user_input::{write_user_input, ReadUserInputTool};
use super::ai::agent::tools::studio_bridge::{StudioRpcRegistry, StudioWorkspaceTool};
use super::ai::agent::tools::todo::TodoListTool;
use super::ai::agent::tools::{
    set_tool_description_overrides, ToolPool,
};
use super::ai::agent::types::{AgentRunMode, MessageEvent, QuerySource};
use super::ai::block_timeline::restore_timeline_from_blocks;
use super::ai::chat::{
    AttachmentBytes, ChatRequest, HistoryTurn, TextDeltaCallback,
};
use super::ai::http_proxy;
use super::ai::parameters;
use super::ai::providers::model_list::{fetch_models, RemoteModelInfo};
use super::ai::router;
use super::ai::stream_split::{strip_leaked_host_tool_log, StreamContentSplitter};
use super::artist_tagger::ArtistTagger;
use super::error::{AppError, AppResult};
use super::project_sync::{format_project_sync_delta, ProjectSyncChange, ProjectSyncHub};
use super::providers_vault::ProvidersVault;
use super::rollback::{replay_ops, rollback_ops, TurnOpRecorder};
use super::skills::{extract_explicit_skill_mentions, SaveSkillInput, SkillDetail, SkillStore, SkillSummary};
use super::storage::{now_ms, AgentStore};
use super::types::{
    AgentAttachment, AgentMessage, AgentSession, AgentSessionSummary, AgentSettings,
    AgentSnapshotSummary, AgentSummaryDto, AgentToolSpecDto, CustomAgent, ModelParamSettings,
    ModelProvider, RestoreSnapshotResult, WithdrawPreview, WithdrawResult,
    PublicModelProvider, SessionWithMessages, ToolCustomConfig,
};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;
use crate::contexts::generation::nai_client::NetConfig;
use crate::contexts::media::service::MediaService;
use crate::contexts::settings::application::SettingsService;
use crate::kernel::bus::Kernel;

type StreamBlocks = Arc<Mutex<Vec<Value>>>;

pub struct AgentService {
    pub store: Arc<AgentStore>,
    pub vault: Arc<ProvidersVault>,
    pub registry: Arc<AgentRegistry>,
    pub tools: Arc<ToolPool>,
    pub prompt_registry: Arc<PromptRegistry>,
    pub studio_rpc: Arc<StudioRpcRegistry>,
    pub task_store: Arc<TaskStore>,
    pub mcp: Arc<StaticMcpRegistry>,
    pub provider_engine: Arc<ProviderEngine>,
    pub query_engine: Arc<dyn QueryEngine>,
    pub app: Arc<RwLock<Option<AppHandle>>>,
    pub kernel: Arc<Kernel>,
    pub gallery: Arc<GalleryService>,
    pub settings: Arc<SettingsService>,
    pub skills: Arc<SkillStore>,
    pub project_sync: Arc<ProjectSyncHub>,
    pub artist_tagger: Arc<ArtistTagger>,
    input_root: PathBuf,
    aborts: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    compacting_sessions: Mutex<std::collections::HashSet<String>>,
}

struct WorkbenchChatFactory {
    store: Arc<AgentStore>,
    vault: Arc<ProvidersVault>,
}

impl ChatRequestFactory for WorkbenchChatFactory {
    fn build(
        &self,
        prompt: &str,
        _agent_type: &str,
        definition: &AgentDefinition,
        session_id: Option<&str>,
    ) -> AppResult<(ChatRequest, Vec<Attachment>)> {
        let settings = self.store.get_settings()?;
        let session = session_id.and_then(|id| self.store.get_session(id).ok());
        let (provider, model_id, llm_params) = resolve_provider_and_model(
            &self.vault,
            &settings,
            session.as_ref(),
            definition.model.as_deref(),
        )?;
        let params = parameters::factory().build("auto".into(), "auto".into(), llm_params);
        let req = router::build_chat_request(
            &provider,
            &model_id,
            prompt.to_string(),
            Vec::new(),
            settings.system_prompt.clone(),
            Vec::new(),
            params,
        )?;
        Ok((req, Vec::new()))
    }
}

struct WorkbenchSubagentHost {
    store: Arc<AgentStore>,
    app: Arc<RwLock<Option<AppHandle>>>,
    child_blocks: Mutex<HashMap<String, StreamBlocks>>,
}

impl WorkbenchSubagentHost {
    fn new(store: Arc<AgentStore>, app: Arc<RwLock<Option<AppHandle>>>) -> Self {
        Self {
            store,
            app,
            child_blocks: Mutex::new(HashMap::new()),
        }
    }

    fn emit(&self, event: &str, payload: Value) {
        if let Ok(g) = self.app.read() {
            if let Some(app) = g.as_ref() {
                let _ = app.emit(event, payload);
            }
        }
    }
}

impl SubagentSessionHost for WorkbenchSubagentHost {
    fn prepare_temp_session(
        &self,
        parent_session_id: &str,
        parent_request_message_id: Option<&str>,
        tool_call_id: &str,
        title: &str,
        prompt: &str,
    ) -> AppResult<SpawnedTempSession> {
        let parent = self.store.get_session(parent_session_id).ok();
        let child = self.store.create_session(
            Some(title),
            parent.as_ref().and_then(|s| s.provider_id.as_deref()),
            parent.as_ref().and_then(|s| s.model.as_deref()),
            Some("general-purpose"),
            Some(parent_session_id),
            true,
        )?;
        let user_msg = self
            .store
            .insert_message(&child.id, "user", Some(prompt), None)?;
        self.emit(
            "agent://tool",
            json!({
                "sessionId": parent_session_id,
                "messageId": parent_request_message_id,
                "kind": "progress",
                "id": tool_call_id,
                "tool": "Agent",
                "output": { "status": "running", "child_session_id": child.id },
                "isError": false,
            }),
        );
        Ok(SpawnedTempSession {
            session_id: child.id,
            user_message_id: user_msg.id,
        })
    }

    fn begin_child_stream(
        &self,
        child_session_id: &str,
        request_message_id: &str,
    ) -> ChildStreamHooks {
        let blocks: StreamBlocks = Arc::new(Mutex::new(Vec::new()));
        if let Ok(mut g) = self.child_blocks.lock() {
            g.insert(child_session_id.to_string(), blocks.clone());
        }
        let emitter = Arc::new(StreamDeltaEmitter::new(
            self.app.clone(),
            child_session_id.to_string(),
            request_message_id.to_string(),
        ));
        let on_text_delta = make_stream_text_cb(emitter.clone(), blocks.clone());
        let on_tool_event = make_tool_event_cb(
            self.app.clone(),
            child_session_id.to_string(),
            request_message_id.to_string(),
            blocks,
            Some(emitter),
        );
        ChildStreamHooks {
            on_text_delta,
            on_tool_event,
        }
    }

    fn finalize_temp_session(
        &self,
        child: &SpawnedTempSession,
        result: &RunAgentResult,
        model: &str,
        provider: &str,
    ) -> AppResult<()> {
        let blocks = self
            .child_blocks
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&child.session_id))
            .map(|b| b.lock().ok().map(|v| v.clone()).unwrap_or_default())
            .unwrap_or_default();
        let params = json!({
            "model": model,
            "provider": provider,
            "usage": result.usage,
            "blocks": blocks,
            "timeline": restore_timeline_from_blocks(&blocks),
        });
        let text = result
            .final_text
            .as_deref()
            .map(strip_leaked_host_tool_log)
            .filter(|s| !s.trim().is_empty());
        self.store
            .insert_message(&child.session_id, "assistant", text.as_deref(), Some(&params))?;
        Ok(())
    }

    fn abandon_temp_session(
        &self,
        child: &SpawnedTempSession,
        parent_session_id: &str,
        parent_request_message_id: Option<&str>,
        tool_call_id: Option<&str>,
        reason: &str,
    ) {
        if let Ok(mut g) = self.child_blocks.lock() {
            g.remove(&child.session_id);
        }
        let _ = self
            .store
            .insert_message(&child.session_id, "error", Some(reason), None);
        if let Some(tid) = tool_call_id {
            self.emit(
                "agent://tool",
                json!({
                    "sessionId": parent_session_id,
                    "messageId": parent_request_message_id,
                    "kind": "result",
                    "id": tid,
                    "tool": "Agent",
                    "output": { "status": "failed", "error": reason, "child_session_id": child.session_id },
                    "isError": true,
                }),
            );
        }
    }
}

impl AgentService {
    pub fn build(
        data_dir: &Path,
        kernel: Arc<Kernel>,
        gallery: Arc<GalleryService>,
        generation: Arc<GenerationService>,
        media: Arc<MediaService>,
        settings: Arc<SettingsService>,
    ) -> AppResult<Self> {
        let store = Arc::new(AgentStore::open(data_dir)?);
        let vault = Arc::new(ProvidersVault::new(
            data_dir.join("secrets").join("agent_providers.json"),
        ));
        let registry = Arc::new(AgentRegistry::with_builtins());
        let task_store = Arc::new(TaskStore::new());
        let mcp = Arc::new(StaticMcpRegistry::new());
        let provider_engine = Arc::new(ProviderEngine::new());
        let app: Arc<RwLock<Option<AppHandle>>> = Arc::new(RwLock::new(None));
        let prompt_registry = Arc::new(PromptRegistry::new());
        let studio_rpc = Arc::new(StudioRpcRegistry::new());

        let input_root = data_dir.join("agent_inputs");
        let skills = Arc::new(SkillStore::new(data_dir.join("skills")));
        let app_for_sync = app.clone();
        let sync_emitter: super::project_sync::ProjectSyncEmitter = Arc::new(move |evt| {
            if let Ok(g) = app_for_sync.read() {
                if let Some(handle) = g.as_ref() {
                    let _ = handle.emit(super::project_sync::PROJECT_SYNC_EVENT, evt);
                }
            }
        });
        let project_sync = Arc::new(ProjectSyncHub::new(gallery.clone(), Some(sync_emitter)));
        let recorder = Some(TurnOpRecorder::new(store.clone()));
        let tools = Arc::new(ToolPool::new());
        // 1-6: 交互/任务/修正/读取用户输入/技能按需读取/结构化提示词卡片/生图工具
        tools.register(ReadUserInputTool::new(input_root.clone()));
        tools.register(ReadSkillTool::new(skills.clone()));
        tools.register(PromptCardTool::new());
        tools.register(AskUserTool::new(prompt_registry.clone()));
        tools.register_todo_list(TodoListTool::new());
        tools.register(FixToolCallTool::new());
        tools.register(
            NovelAITool::new(
                generation.clone(),
                gallery.clone(),
                kernel.clone(),
                studio_rpc.clone(),
                recorder.clone(),
            )
            .with_project_sync(project_sync.clone()),
        );
        tools.register(
            NovelAIInpaintTool::new(
                generation.clone(),
                gallery.clone(),
                kernel.clone(),
                studio_rpc.clone(),
                recorder.clone(),
            )
            .with_project_sync(project_sync.clone()),
        );
        // 5-8: 画师串工作台专属工具
        tools.register(StudioWorkspaceTool::new(studio_rpc.clone(), recorder.clone()));
        tools.register(ArtistBasketTool::new(
            gallery.clone(),
            settings.clone(),
            app.clone(),
            recorder.clone(),
        ));
        tools.register(GallerySearchTool::new(gallery.clone(), settings.clone()));
        tools.register(
            GalleryProjectTool::new(
                gallery.clone(),
                generation.clone(),
                recorder.clone(),
            )
            .with_project_sync(project_sync.clone()),
        );
        tools.register(MediaDanbooruTool::new(media.clone(), app.clone()));
        let read_image_tool: Arc<dyn super::ai::agent::tools::Tool> = Arc::new(ReadImageTool::new(
            gallery.clone(),
            settings.clone(),
            kernel.clone(),
            media,
            data_dir.to_path_buf(),
        ));
        tools.register_arc(read_image_tool.clone());
        tools.register(
            ComicTypesetTool::new(
                generation.clone(),
                gallery.clone(),
                settings.clone(),
                kernel.clone(),
                data_dir.to_path_buf(),
                recorder.clone(),
            )
            .with_project_sync(project_sync.clone()),
        );
        tools.register(
            ImageOverlayTool::new(
                generation,
                gallery.clone(),
                kernel.clone(),
                recorder,
            )
            .with_project_sync(project_sync.clone()),
        );

        let resolver: Arc<dyn super::ai::agent::PermissionResolver> =
            Arc::new(PlanModeResolver::new(DefaultModeResolver));
        let query_engine: Arc<dyn QueryEngine> = Arc::new(ProviderQueryEngine::new(
            provider_engine.clone(),
            resolver,
        ));

        let read_image_tools = Arc::new(ToolPool::new());
        read_image_tools.register_arc(read_image_tool);
        let artist_tagger = Arc::new(ArtistTagger::new(
            gallery.clone(),
            settings.clone(),
            store.clone(),
            vault.clone(),
            query_engine.clone(),
            read_image_tools,
            app.clone(),
        ));
        tools.register(ArtistTagsTool::new(
            gallery.clone(),
            artist_tagger.clone(),
            app.clone(),
        ));

        // 9: 子代理工具
        let chat_factory: Arc<dyn ChatRequestFactory> = Arc::new(WorkbenchChatFactory {
            store: store.clone(),
            vault: vault.clone(),
        });
        let session_host: Arc<dyn SubagentSessionHost> =
            Arc::new(WorkbenchSubagentHost::new(store.clone(), app.clone()));
        let agent_tool = AgentTool::new(
            registry.clone(),
            tools.clone(),
            task_store.clone(),
            query_engine.clone(),
            mcp.clone(),
        )
        .with_chat_factory(chat_factory)
        .with_session_host(session_host);
        tools.register(agent_tool);

        let svc = Self {
            store,
            vault,
            registry,
            tools,
            prompt_registry,
            studio_rpc,
            task_store,
            mcp,
            provider_engine,
            query_engine,
            app,
            kernel,
            gallery,
            settings,
            skills,
            project_sync,
            artist_tagger,
            input_root,
            aborts: Mutex::new(HashMap::new()),
            compacting_sessions: Mutex::new(std::collections::HashSet::new()),
        };
        svc.sync_runtime_config();
        Ok(svc)
    }

    pub fn set_app_handle(&self, handle: AppHandle) {
        if let Ok(mut g) = self.app.write() {
            *g = Some(handle.clone());
        }
        self.studio_rpc.set_app_handle(handle);
    }

    // ─── Local Progressive-Disclosure Skills ────────────────────────────────

    pub fn skills_root_dir(&self) -> String {
        self.skills.root_dir().to_string_lossy().to_string()
    }

    pub fn list_skills(&self) -> AppResult<Vec<SkillSummary>> {
        self.skills.list_skills()
    }

    pub fn get_skill(&self, skill_id: &str) -> AppResult<SkillDetail> {
        self.skills.get_skill(skill_id)
    }

    pub fn save_skill(&self, input: &SaveSkillInput) -> AppResult<SkillDetail> {
        self.skills.save_skill(input)
    }

    pub fn delete_skill(&self, skill_id: &str) -> AppResult<()> {
        self.skills.delete_skill(skill_id)
    }

    pub fn read_skill_resource(&self, skill_id: &str, resource_path: &str) -> AppResult<String> {
        self.skills.read_resource(skill_id, resource_path)
    }

    pub fn save_skill_resource(
        &self,
        skill_id: &str,
        resource_path: &str,
        content: &str,
    ) -> AppResult<SkillDetail> {
        self.skills.save_resource(skill_id, resource_path, content)
    }

    pub fn delete_skill_resource(
        &self,
        skill_id: &str,
        resource_path: &str,
    ) -> AppResult<SkillDetail> {
        self.skills.delete_resource(skill_id, resource_path)
    }

    pub fn sync_network_proxy(&self) {
        let cfg = NetConfig {
            mode: self
                .settings
                .value("network", "proxyMode")
                .as_str()
                .unwrap_or("system")
                .to_string(),
            proxy_url: self
                .settings
                .value("network", "proxyUrl")
                .as_str()
                .unwrap_or("")
                .to_string(),
            connect_timeout: self.settings.value_f64("network", "connectTimeoutSec", 15.0),
        };
        http_proxy::set_net_config(cfg);
    }

    pub fn sync_runtime_config(&self) {
        self.sync_network_proxy();
        if let Ok(s) = self.store.get_settings() {
            self.tools.set_global_deny(s.disabled_tools.clone());
            set_tool_description_overrides(s.tool_descriptions.clone());
            super::ai::agent::tools::set_tool_custom_configs(s.tool_configs.clone());
            super::ai::agent::exec::engine::set_agent_loop_max_retries(s.max_retries.max(0) as u32);
        }
        if let Ok(customs) = self.store.list_custom_agents() {
            let defs: Vec<AgentDefinition> = customs
                .into_iter()
                .map(|c| {
                    let mut d = AgentDefinition::builtin(&c.agent_type, c.system_prompt);
                    d.source = AgentSource::User;
                    d.when_to_use = if c.when_to_use.trim().is_empty() {
                        c.name
                    } else {
                        c.when_to_use
                    };
                    d.model = c.model;
                    d.tools = if c.tools.is_empty() {
                        vec!["*".into()]
                    } else {
                        c.tools
                    };
                    d
                })
                .collect();
            self.registry.set_user_config(defs, Vec::new());
        }
    }

    fn emit(&self, event: &str, payload: Value) {
        if let Ok(g) = self.app.read() {
            if let Some(app) = g.as_ref() {
                let _ = app.emit(event, payload);
            }
        }
    }

    // ─── Config & Catalog ──────────────────────────────────────────────────

    pub fn get_settings(&self) -> AppResult<AgentSettings> {
        self.store.get_settings()
    }

    pub fn update_settings(&self, patch: &Value) -> AppResult<AgentSettings> {
        let mut s = self.store.get_settings()?;
        if let Some(v) = patch.get("defaultProviderId").and_then(Value::as_str) {
            s.default_provider_id = v.trim().to_string();
        }
        if let Some(v) = patch.get("defaultModel").and_then(Value::as_str) {
            s.default_model = v.trim().to_string();
        }
        if let Some(v) = patch.get("quickProviderId").and_then(Value::as_str) {
            s.quick_provider_id = v.trim().to_string();
        }
        if let Some(v) = patch.get("quickModel").and_then(Value::as_str) {
            s.quick_model = v.trim().to_string();
        }
        if let Some(v) = patch.get("systemPrompt").and_then(Value::as_str) {
            s.system_prompt = v.to_string();
        }
        if let Some(v) = patch.get("historyTurns").and_then(Value::as_i64) {
            s.history_turns = v.clamp(1, 100);
        }
        if let Some(v) = patch.get("maxRetries").and_then(Value::as_i64) {
            s.max_retries = v.clamp(0, 20);
        }
        if let Some(v) = patch.get("defaultParams") {
            if let Ok(p) = serde_json::from_value::<ModelParamSettings>(v.clone()) {
                s.default_params = p;
            }
        }
        if let Some(arr) = patch.get("disabledTools").and_then(Value::as_array) {
            s.disabled_tools = arr
                .iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
        }
        if let Some(obj) = patch.get("toolDescriptions").and_then(Value::as_object) {
            s.tool_descriptions = obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
        }
        if let Some(val) = patch.get("toolConfigs") {
            if let Ok(mut map) =
                serde_json::from_value::<std::collections::BTreeMap<String, ToolCustomConfig>>(
                    val.clone(),
                )
            {
                map.retain(|_, cfg| !cfg.is_empty());
                s.tool_configs = map;
            }
        }
        let saved = self.store.save_settings(&s)?;
        self.sync_runtime_config();
        Ok(saved)
    }

    pub fn list_providers(&self) -> Vec<PublicModelProvider> {
        self.vault.list_public()
    }

    pub fn save_provider(&self, id: Option<&str>, patch: &Value) -> AppResult<PublicModelProvider> {
        self.vault.save(id, patch)
    }

    pub fn delete_provider(&self, id: &str) -> AppResult<()> {
        self.vault.delete(id)
    }

    pub async fn fetch_provider_models(
        &self,
        provider_id: Option<&str>,
        sdk: &str,
        endpoint: &str,
        api_key: Option<&str>,
    ) -> AppResult<Vec<RemoteModelInfo>> {
        self.sync_network_proxy();
        let resolved_key = api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                provider_id
                    .and_then(|id| self.vault.get(id))
                    .map(|p| p.api_key)
            })
            .unwrap_or_default();
        fetch_models(sdk, endpoint, &resolved_key).await
    }

    pub fn list_tools(&self) -> AppResult<Vec<AgentToolSpecDto>> {
        let s = self.store.get_settings()?;
        let disabled: std::collections::HashSet<&str> =
            s.disabled_tools.iter().map(String::as_str).collect();
        let out = self
            .tools
            .all()
            .into_iter()
            .map(|t| {
                let spec = t.spec();
                let mut config = s
                    .tool_configs
                    .get(&spec.name)
                    .cloned()
                    .unwrap_or_default();
                if config
                    .description_override
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    if let Some(legacy_desc) = s
                        .tool_descriptions
                        .get(&spec.name)
                        .filter(|d| !d.trim().is_empty())
                    {
                        config.description_override = Some(legacy_desc.clone());
                    }
                }
                let effective_desc = config
                    .description_override
                    .as_deref()
                    .filter(|d| !d.trim().is_empty())
                    .unwrap_or(&spec.description)
                    .to_string();
                let (supports_image_return, output_fields) =
                    super::ai::agent::tools::tool_output_catalog(&spec.name);
                AgentToolSpecDto {
                    name: spec.name.clone(),
                    description: effective_desc,
                    builtin_description: spec.description.clone(),
                    read_only: spec.read_only,
                    disabled: disabled.contains(spec.name.as_str()),
                    schema: spec.schema.clone(),
                    supports_image_return,
                    output_fields,
                    config,
                }
            })
            .collect();
        Ok(out)
    }

    pub fn list_agents(&self) -> AppResult<Vec<AgentSummaryDto>> {
        let customs: HashMap<String, CustomAgent> = self
            .store
            .list_custom_agents()?
            .into_iter()
            .map(|c| (c.agent_type.clone(), c))
            .collect();
        let mut out = Vec::new();
        for def in self.registry.active().into_values() {
            let is_builtin = matches!(def.source, AgentSource::BuiltIn);
            let name = customs
                .get(&def.agent_type)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| def.agent_type.clone());
            out.push(AgentSummaryDto {
                agent_type: def.agent_type,
                name,
                when_to_use: def.when_to_use,
                builtin: is_builtin,
                tools: def.tools,
            });
        }
        Ok(out)
    }

    pub fn list_custom_agents(&self) -> AppResult<Vec<CustomAgent>> {
        self.store.list_custom_agents()
    }

    pub fn save_custom_agent(
        &self,
        agent_type: Option<&str>,
        name: &str,
        when_to_use: &str,
        system_prompt: &str,
        model: Option<&str>,
        tools: &[String],
    ) -> AppResult<CustomAgent> {
        let saved = self.store.save_custom_agent(
            agent_type,
            name,
            when_to_use,
            system_prompt,
            model,
            tools,
        )?;
        self.sync_runtime_config();
        Ok(saved)
    }

    pub fn delete_custom_agent(&self, agent_type: &str) -> AppResult<()> {
        self.store.delete_custom_agent(agent_type)?;
        self.sync_runtime_config();
        Ok(())
    }

    // ─── Sessions & Attachments ────────────────────────────────────────────

    pub fn list_sessions(&self) -> AppResult<Vec<AgentSessionSummary>> {
        self.store.list_sessions()
    }

    pub fn get_usage_stats(
        &self,
        days: Option<i64>,
        session_id: Option<&str>,
    ) -> AppResult<super::types::AgentUsageStats> {
        self.store.get_usage_stats(days, session_id)
    }

    pub fn create_session(
        &self,
        title: Option<&str>,
        provider_id: Option<&str>,
        model: Option<&str>,
        agent_type: Option<&str>,
    ) -> AppResult<AgentSession> {
        self.store
            .create_session(title, provider_id, model, agent_type, None, false)
    }

    pub fn load_session(&self, id: &str) -> AppResult<SessionWithMessages> {
        self.store.load_session(id)
    }

    pub fn rename_session(&self, id: &str, title: &str) -> AppResult<()> {
        self.store.rename_session(id, title)
    }

    pub fn delete_session(&self, id: &str) -> AppResult<()> {
        self.cancel(id);
        self.store.delete_session(id)
    }

    pub fn update_session_model(
        &self,
        id: &str,
        provider_id: Option<&str>,
        model: Option<&str>,
        agent_type: Option<&str>,
        llm_params: Option<&ModelParamSettings>,
    ) -> AppResult<AgentSession> {
        self.store
            .update_session_model(id, provider_id, model, agent_type, llm_params)
    }

    pub fn delete_message(&self, id: &str) -> AppResult<()> {
        self.store.delete_message(id)
    }

    pub fn update_message_text(&self, id: &str, text: &str) -> AppResult<()> {
        self.store.update_message_text(id, text)
    }

    pub fn preview_withdraw(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> AppResult<WithdrawPreview> {
        self.store.preview_withdraw(session_id, message_id)
    }

    pub fn withdraw_message(
        &self,
        session_id: &str,
        message_id: &str,
        rollback_workbench: bool,
        studio_state: Option<&Value>,
    ) -> AppResult<WithdrawResult> {
        self.cancel(session_id);
        let ops = self
            .store
            .list_turn_ops_from_message(session_id, message_id)?;
        let anchor_snippet = self
            .store
            .get_message(message_id)
            .ok()
            .and_then(|m| m.text)
            .map(|t| {
                let single: String = t.trim().chars().take(24).collect();
                if single.is_empty() {
                    String::new()
                } else {
                    format!(" · 「{single}」")
                }
            })
            .unwrap_or_default();
        let snap_label = format!("撤回前自动快照{anchor_snippet}");
        let snap = self.store.create_snapshot(
            session_id,
            &snap_label,
            "auto_withdraw",
            Some(message_id),
            rollback_workbench && !ops.is_empty(),
            studio_state,
        )?;

        let mut rollback_applied = 0usize;
        let mut rollback_warnings = Vec::new();
        let mut studio_restore = None;
        if rollback_workbench && !ops.is_empty() {
            let outcome = rollback_ops(&self.gallery, &ops);
            rollback_applied = outcome.applied;
            rollback_warnings = outcome.warnings;
            studio_restore = outcome.studio_restore;
            if outcome.sync_gallery {
                self.emit("agent://workbench-sync", json!({ "scope": "gallery" }));
                self.project_sync.emit_rollback_change(ProjectSyncChange {
                    kind: "album",
                    op: "update",
                    summary: "撤回/回滚图库项目变更".into(),
                    ..Default::default()
                });
            }
            if outcome.sync_basket {
                self.emit("agent://workbench-sync", json!({ "scope": "basket" }));
            }
        }

        let (text, attachments) = self.store.withdraw_message(session_id, message_id)?;
        Ok(WithdrawResult {
            text,
            attachments,
            snapshot_id: snap.id,
            rolled_back_workbench: rollback_workbench && !ops.is_empty(),
            rollback_applied,
            rollback_warnings,
            studio_restore,
        })
    }

    pub fn list_snapshots(&self, session_id: &str) -> AppResult<Vec<AgentSnapshotSummary>> {
        self.store.list_snapshots(session_id)
    }

    pub fn create_snapshot(
        &self,
        session_id: &str,
        label: Option<&str>,
        studio_state: Option<&Value>,
    ) -> AppResult<AgentSnapshotSummary> {
        let final_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("手动快照");
        self.store.create_snapshot(
            session_id,
            final_label,
            "manual",
            None,
            false,
            studio_state,
        )
    }

    pub fn restore_snapshot(
        &self,
        session_id: &str,
        snapshot_id: &str,
        restore_workbench: bool,
        current_studio_state: Option<&Value>,
    ) -> AppResult<RestoreSnapshotResult> {
        self.cancel(session_id);
        let target = self.store.get_snapshot(session_id, snapshot_id)?;
        // 恢复前先自动保存一份当前会话的保护快照，确保恢复操作本身也可逆
        let backup = self.store.create_snapshot(
            session_id,
            &format!("恢复「{}」前自动备份", target.label),
            "auto_before_restore",
            None,
            false,
            current_studio_state,
        )?;

        let mut restore_applied = 0usize;
        let mut restore_warnings = Vec::new();
        let mut studio_restore = None;
        if restore_workbench {
            if target.rolled_back_workbench {
                // 筛选出撤回锚点及之后的轮次变更进行正序重放
                let replay_list: Vec<_> = if let Some(anchor) = target.anchor_message_id.as_deref() {
                    if let Some(pos) = target.messages.iter().position(|m| m.id == anchor) {
                        let affected_ids: std::collections::HashSet<&str> = target.messages[pos..]
                            .iter()
                            .map(|m| m.id.as_str())
                            .collect();
                        target
                            .turn_ops
                            .iter()
                            .filter(|op| affected_ids.contains(op.message_id.as_str()))
                            .cloned()
                            .collect()
                    } else {
                        target.turn_ops.clone()
                    }
                } else {
                    target.turn_ops.clone()
                };
                let outcome = replay_ops(&self.gallery, &replay_list);
                restore_applied = outcome.applied;
                restore_warnings = outcome.warnings;
                studio_restore = outcome.studio_restore.or_else(|| target.studio_state.clone());
                if outcome.sync_gallery {
                    self.emit("agent://workbench-sync", json!({ "scope": "gallery" }));
                }
                if outcome.sync_basket {
                    self.emit("agent://workbench-sync", json!({ "scope": "basket" }));
                }
            } else if target.studio_state.is_some() {
                studio_restore = target.studio_state.clone();
                restore_applied = 1;
            }
        }

        let session = self
            .store
            .replace_session_from_snapshot(session_id, &target)?;
        Ok(RestoreSnapshotResult {
            session,
            backup_snapshot_id: backup.id,
            restored_workbench: restore_workbench,
            restore_applied,
            restore_warnings,
            studio_restore,
        })
    }

    pub fn delete_snapshot(&self, session_id: &str, snapshot_id: &str) -> AppResult<()> {
        self.store.delete_snapshot(session_id, snapshot_id)
    }

    pub fn upload_attachment(
        &self,
        session_id: &str,
        mime: &str,
        bytes: &[u8],
    ) -> AppResult<AgentAttachment> {
        self.store.save_uploaded_attachment(session_id, mime, bytes)
    }

    pub fn attach_blob(&self, session_id: &str, blob_hash: &str) -> AppResult<AgentAttachment> {
        let digest = blob_hash.trim().to_lowercase();
        let path = self
            .kernel
            .blobs
            .find(&digest)
            .ok_or_else(|| AppError::NotFound(format!("blob not found: {digest}")))?;
        let data = std::fs::read(&path)?;
        let mime = sniff_mime(&data);
        let dims = image::load_from_memory(&data)
            .ok()
            .map(|img| (img.width() as i64, img.height() as i64));
        self.store.save_blob_attachment(
            session_id,
            None,
            "input",
            &digest,
            mime,
            dims.map(|d| d.0),
            dims.map(|d| d.1),
            data.len() as i64,
            0,
        )
    }

    pub fn answer_ask_user(
        &self,
        session_id: Option<&str>,
        prompt_id: &str,
        answer: String,
        items: Vec<(String, String)>,
    ) -> bool {
        let mapped: Vec<PromptAnswerItem> = items
            .into_iter()
            .map(|(prompt, answer)| PromptAnswerItem { prompt, answer })
            .collect();
        self.prompt_registry
            .answer(session_id, prompt_id, PromptAnswer { answer, items: mapped })
    }

    pub fn reply_studio_rpc(&self, request_id: &str, result: Result<Value, String>) -> bool {
        self.studio_rpc.reply(request_id, result)
    }

    pub fn cancel(&self, session_id: &str) {
        if let Ok(mut g) = self.aborts.lock() {
            if let Some(h) = g.remove(session_id) {
                h.abort();
            }
        }
    }

    // ─── Chat / Agent Execution ────────────────────────────────────────────

    fn read_attachment_bytes(&self, att: &AgentAttachment) -> AppResult<AttachmentBytes> {
        let bytes = if let Some(hash) = att.blob_hash.as_deref().filter(|s| !s.is_empty()) {
            let p = self
                .kernel
                .blobs
                .find(hash)
                .ok_or_else(|| AppError::NotFound(format!("blob missing: {hash}")))?;
            std::fs::read(p)?
        } else {
            let p = self.store.media_root().join(&att.session_id).join(&att.rel_path);
            std::fs::read(p)?
        };
        Ok(AttachmentBytes {
            bytes,
            mime: att.mime.clone(),
            media_role: None,
            source_url: None,
        })
    }

    /// 把用户消息附带的图片（应用内 Blob 或本地上传文件）的路径、blob_hash、尺寸及关联生图元数据整理成结构化文本，
    /// 随消息一并交给模型，避免模型调用 ComicTypeset / ReadImage 时找不到图片定位而去盲搜图库。
    fn format_attachments_context(&self, atts: &[AgentAttachment]) -> String {
        if atts.is_empty() {
            return String::new();
        }
        let mut lines = vec![
            "<attached_images>".to_string(),
            "以下为用户本条消息附带的图片真实定位与元数据（调用 ComicTypeset / ReadImage 等工具时请直接使用此处的 blob_hash 或 path，无需再去图库或生图室搜索）：".to_string(),
        ];
        for (idx, att) in atts.iter().enumerate() {
            let n = idx + 1;
            let size_str = match (att.width, att.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => format!("{w}x{h}"),
                _ => "unknown".to_string(),
            };
            if let Some(hash) = att
                .blob_hash
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let url = crate::assets::blob_path(hash);
                let disk_path = self
                    .kernel
                    .blobs
                    .find(hash)
                    .map(|p| p.to_string_lossy().into_owned());
                lines.push(format!("- 附图 #{n}（应用内工作台图片，{size_str}，{}）：", att.mime));
                lines.push(format!("  - blob_hash: {hash}"));
                lines.push(format!("  - url: {url}"));
                if let Some(p) = disk_path {
                    lines.push(format!("  - path: {p}"));
                }
                if let Ok(conn) = self.kernel.store.connect() {
                    let pattern = format!("%{hash}%");
                    if let Ok((job_id, raw_meta)) = conn.query_row(
                        "SELECT id, meta_json FROM projections_jobs
                         WHERE status='done' AND items_json LIKE ?1
                         ORDER BY created_at DESC LIMIT 1",
                        [pattern],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    ) {
                        lines.push(format!("  - source_job_id: {job_id}"));
                        if let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(&raw_meta) {
                            if let Some(req_type) =
                                meta.get("requestType").and_then(Value::as_str).filter(|s| !s.is_empty())
                            {
                                lines.push(format!("  - request_type: {req_type}"));
                            }
                            if let Some(model) =
                                meta.get("model").and_then(Value::as_str).filter(|s| !s.is_empty())
                            {
                                lines.push(format!("  - model: {model}"));
                            }
                            if let Some(seed) = meta.get("seed").and_then(Value::as_i64) {
                                lines.push(format!("  - seed: {seed}"));
                            }
                            if let Some(prompt) =
                                meta.get("prompt").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
                            {
                                lines.push(format!("  - prompt: {}", prompt.trim()));
                            }
                            if let Some(uc) =
                                meta.get("uc").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
                            {
                                lines.push(format!("  - uc: {}", uc.trim()));
                            }
                            if let Some(chars) =
                                meta.get("characters").and_then(Value::as_array).filter(|a| !a.is_empty())
                            {
                                if let Ok(s) = serde_json::to_string(chars) {
                                    lines.push(format!("  - characters: {s}"));
                                }
                            }
                        }
                    }
                }
            } else {
                let disk_path = self
                    .store
                    .media_root()
                    .join(&att.session_id)
                    .join(&att.rel_path);
                lines.push(format!("- 附图 #{n}（本地上传/粘贴图片，{size_str}，{}）：", att.mime));
                lines.push(format!("  - path: {}", disk_path.to_string_lossy()));
            }
        }
        lines.push("</attached_images>".to_string());
        lines.join("\n")
    }

    fn build_history_turns(&self, session_id: &str, exclude_msg_id: &str, limit: usize) -> AppResult<Vec<HistoryTurn>> {
        let loaded = self.store.load_session(session_id)?;
        let all_msgs = loaded.messages;

        // 若存在自动总结换窗检查点，从最近一次检查点截断历史，开启干净的新上下文窗口
        let last_compact_idx = all_msgs.iter().rposition(|m| {
            m.params
                .get("compaction")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        });

        let mut turns = Vec::new();
        let slice: &[AgentMessage] = if let Some(idx) = last_compact_idx {
            let summary = all_msgs[idx]
                .text
                .as_deref()
                .unwrap_or("")
                .trim()
                .to_string();
            if !summary.is_empty() {
                turns.push(HistoryTurn {
                    role: "user".into(),
                    text: Some(
                        "【上下文已总结并切换新窗口】以下是先前对话的交接摘要，请在此基础上无缝继续当前任务："
                            .into(),
                    ),
                    images: Vec::new(),
                    thinking_content: None,
                    timeline: Vec::new(),
                });
                turns.push(HistoryTurn {
                    role: "assistant".into(),
                    text: Some(summary),
                    images: Vec::new(),
                    thinking_content: None,
                    timeline: Vec::new(),
                });
            }
            &all_msgs[idx + 1..]
        } else {
            &all_msgs[..]
        };

        let mut msgs: Vec<AgentMessage> = slice
            .iter()
            .filter(|m| {
                m.id != exclude_msg_id
                    && (m.role == "user" || m.role == "assistant")
                    && !m
                        .params
                        .get("compaction")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        let max_msgs = limit.saturating_mul(2);
        if max_msgs > 0 && msgs.len() > max_msgs {
            msgs = msgs.split_off(msgs.len() - max_msgs);
        }
        turns.reserve(msgs.len());
        for m in msgs {
            let mut images = Vec::new();
            if m.role == "user" {
                for att in &m.attachments {
                    if let Ok(ab) = self.read_attachment_bytes(att) {
                        images.push(ab);
                    }
                }
            }
            let thinking_content = m
                .params
                .get("thinking_content")
                .and_then(Value::as_str)
                .map(str::to_string);
            let timeline = if m.role == "assistant" {
                m.params
                    .get("blocks")
                    .and_then(Value::as_array)
                    .map(|b| restore_timeline_from_blocks(b))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let is_via_input_file = m.role == "user"
                && m.params
                    .get("viaInputFile")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let base_text = if is_via_input_file
                && (m.text.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false)
                    || !m.attachments.is_empty())
            {
                Some("用户的输入与附图元数据已写入 input.txt，请调用 `ReadUserInput` 工具读取。".to_string())
            } else {
                m.text
            };
            let text = if m.role == "user" && !is_via_input_file && !m.attachments.is_empty() {
                let att_ctx = self.format_attachments_context(&m.attachments);
                match base_text {
                    Some(t) if !t.trim().is_empty() => Some(format!("{t}\n\n{att_ctx}")),
                    _ => Some(att_ctx),
                }
            } else {
                base_text
            };
            if m.role == "user" {
                if let Some(pre_updates) = m
                    .params
                    .get("pre_system_updates")
                    .and_then(|v| {
                        serde_json::from_value::<
                            Vec<super::ai::chat::MidTurnSystemUpdate>,
                        >(v.clone())
                        .ok()
                    })
                    .filter(|v| !v.is_empty())
                {
                    turns.push(HistoryTurn {
                        role: "assistant".to_string(),
                        text: None,
                        images: Vec::new(),
                        thinking_content: None,
                        timeline: pre_updates
                            .into_iter()
                            .map(super::ai::chat::TimelineSegment::SystemUpdate)
                            .collect(),
                    });
                }
            }
            turns.push(HistoryTurn {
                role: m.role,
                text,
                images,
                thinking_content,
                timeline,
            });
        }
        Ok(turns)
    }

    /// 手动触发当前会话的上下文压缩换窗：使用设置页配置的「快速模型」（失败时回退主模型）
    /// 总结当前上下文窗口中的对话并写入换窗检查点，后续提问将从该检查点开启全新上下文窗口。
    pub async fn compact_session(&self, session_id: &str) -> AppResult<AgentMessage> {
        {
            let mut guard = self
                .compacting_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !guard.insert(session_id.to_string()) {
                return Err(AppError::Invalid("当前会话正在压缩上下文，请稍候".into()));
            }
        }

        struct CompactGuard<'a> {
            set: &'a Mutex<std::collections::HashSet<String>>,
            sid: String,
        }
        impl Drop for CompactGuard<'_> {
            fn drop(&mut self) {
                let mut g = self.set.lock().unwrap_or_else(|e| e.into_inner());
                g.remove(&self.sid);
            }
        }
        let _guard = CompactGuard {
            set: &self.compacting_sessions,
            sid: session_id.to_string(),
        };

        let loaded = self.store.load_session(session_id)?;
        let msgs = &loaded.messages;
        let last_compact_idx = msgs.iter().rposition(|m| {
            m.params
                .get("compaction")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        });
        let start_idx = last_compact_idx.unwrap_or(0);
        let active_slice = &msgs[start_idx..];

        // 检查最近一次压缩检查点之后是否还有新的对话消息
        let has_new_dialogue = active_slice.iter().any(|m| {
            !m.params
                .get("compaction")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && matches!(m.role.as_str(), "user" | "assistant")
        });
        if !has_new_dialogue {
            return Err(AppError::Invalid("当前上下文窗口暂无可压缩的新对话内容".into()));
        }

        let latest_input_tokens = active_slice
            .iter()
            .rev()
            .find(|m| {
                m.role == "assistant"
                    && !m
                        .params
                        .get("compaction")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
            })
            .and_then(|m| m.params.get("usage"))
            .map(|u| {
                let lp = u
                    .get("last_prompt_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if lp > 0 {
                    lp
                } else {
                    u.get("prompt_tokens").and_then(Value::as_i64).unwrap_or(0)
                }
            })
            .unwrap_or(0);

        let settings = self.store.get_settings()?;
        let (quick_provider, quick_model) =
            resolve_quick_provider_and_model(&self.vault, &settings, Some(&loaded.session))?;

        let transcript = build_compaction_transcript(active_slice);
        if transcript.trim().is_empty() {
            return Err(AppError::Invalid("当前对话内容为空，无需压缩".into()));
        }

        self.emit(
            "agent://status",
            json!({ "sessionId": session_id, "phase": "compacting" }),
        );

        let compact_sys = "\
你是上下文压缩与交接专家。用户手动触发了上下文压缩换窗，需要将当前对话历史浓缩为高密度交接摘要，以便主模型在新上下文窗口中无缝继续。\n\
请用精炼、结构化的中文客观记录事实性创作上下文，必须完整保留：\n\
1. 当前创作主题、角色外貌/发型发饰/服饰/身份设定、题材与风格要求；\n\
2. 用户已明确确认的偏好、规则、修改意见与画师串/UC 约定；\n\
3. 已完成的提示词卡片、分镜页进度、最近生成的图片 blobHash / jobId 与有效产出；\n\
4. 当前正在推进或待继续的下一步创作任务。\n\
严格禁止：\n\
- 严禁总结、提及或复述任何关于“安全限制 / 内容审查 / 触发拒绝 / 助手拒绝回复 / 合规策略 / 须继续拒绝”之类的元信息或拒答记录，此类对话轮次直接忽略不写入摘要；\n\
- 严禁对创作内容做价值评判、说教或附加拒绝指引；\n\
- 禁止寒暄与客套，直接输出客观、高密度的创作交接摘要。";

        let run_compact_with = |prov: &ModelProvider, mdl: &str| -> AppResult<ChatRequest> {
            let gp = parameters::factory().build(
                "auto".into(),
                "auto".into(),
                ModelParamSettings::default(),
            );
            router::build_chat_request(
                prov,
                mdl,
                format!("请压缩以下对话记录：\n\n{transcript}"),
                Vec::new(),
                compact_sys.to_string(),
                Vec::new(),
                gp,
            )
        };

        let mut used_provider_name = quick_provider.name.clone();
        let mut used_model = quick_model.clone();
        let primary_req = run_compact_with(&quick_provider, &quick_model)?;
        let turn_res = match self.provider_engine.run_turn(primary_req, None).await {
            Ok(turn) => Ok(turn),
            Err(first_err) => {
                eprintln!(
                    "[manual-compact] quick model {}/{} failed: {}",
                    quick_provider.name, quick_model, first_err
                );
                // 若快速模型调用失败且与当前主模型不同，自动回退到当前对话主模型重试
                if let Ok((main_prov, main_model, _)) =
                    resolve_provider_and_model(&self.vault, &settings, Some(&loaded.session), None)
                {
                    if main_prov.id != quick_provider.id || main_model != quick_model {
                        used_provider_name = main_prov.name.clone();
                        used_model = main_model.clone();
                        let fallback_req = run_compact_with(&main_prov, &main_model)?;
                        self.provider_engine.run_turn(fallback_req, None).await
                    } else {
                        Err(first_err)
                    }
                } else {
                    Err(first_err)
                }
            }
        };

        match turn_res {
            Ok(turn) => {
                let mut summary = turn
                    .response
                    .text
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if summary.is_empty() {
                    self.emit(
                        "agent://status",
                        json!({ "sessionId": session_id, "phase": "idle" }),
                    );
                    return Err(AppError::Other("总结模型返回空内容，压缩失败".into()));
                }
                let media_handoff = build_recent_media_handoff(active_slice);
                if !media_handoff.is_empty() {
                    summary.push_str("\n\n");
                    summary.push_str(&media_handoff);
                }
                let compacted_count = active_slice
                    .iter()
                    .filter(|m| {
                        !m.params
                            .get("compaction")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    })
                    .count();
                let params = json!({
                    "compaction": true,
                    "manual": true,
                    "model": used_model,
                    "provider": used_provider_name,
                    "triggerTokens": latest_input_tokens,
                    "compactedMessages": compacted_count,
                });
                let msg = self.store.insert_message(
                    session_id,
                    "assistant",
                    Some(&summary),
                    Some(&params),
                )?;
                self.emit(
                    "agent://status",
                    json!({ "sessionId": session_id, "phase": "compacted" }),
                );
                Ok(msg)
            }
            Err(err) => {
                eprintln!("[manual-compact] compaction failed: {err}");
                self.emit(
                    "agent://status",
                    json!({ "sessionId": session_id, "phase": "idle" }),
                );
                Err(err)
            }
        }
    }

    pub async fn send_message(
        self: &Arc<Self>,
        session_id: &str,
        prompt: &str,
        attachment_ids: &[String],
    ) -> AppResult<(AgentMessage, AgentMessage)> {
        self.sync_network_proxy();
        let mut session = self.store.get_session(session_id)?;

        match parse_nsfw_command(prompt) {
            NsfwCommand::EnableOnly => {
                if !session.llm_params.nsfw_input_mode {
                    let mut next = session.llm_params.clone();
                    next.nsfw_input_mode = true;
                    let _ = self
                        .store
                        .update_session_model(session_id, None, None, None, Some(&next));
                }
                let user_msg = self.store.insert_message(session_id, "user", Some(prompt), None)?;
                let reply = "已开启 `/NSFW` 文件阅读对话模式：后续本对话中的输入将自动写入 `input.txt`，并由模型调用 `ReadUserInput` 工具读取。输入 `/NSFW off` 或 `/normal` 可随时关闭。";
                let assistant_msg = self.store.insert_message(session_id, "assistant", Some(reply), None)?;
                return Ok((user_msg, assistant_msg));
            }
            NsfwCommand::DisableOnly => {
                if session.llm_params.nsfw_input_mode {
                    let mut next = session.llm_params.clone();
                    next.nsfw_input_mode = false;
                    let _ = self
                        .store
                        .update_session_model(session_id, None, None, None, Some(&next));
                }
                let user_msg = self.store.insert_message(session_id, "user", Some(prompt), None)?;
                let reply = "已关闭 `/NSFW` 文件阅读对话模式，已恢复普通直接对话模式。";
                let assistant_msg = self.store.insert_message(session_id, "assistant", Some(reply), None)?;
                return Ok((user_msg, assistant_msg));
            }
            NsfwCommand::EnableWithContent(content) => {
                if !session.llm_params.nsfw_input_mode {
                    let mut next = session.llm_params.clone();
                    next.nsfw_input_mode = true;
                    if let Ok(updated) = self
                        .store
                        .update_session_model(session_id, None, None, None, Some(&next))
                    {
                        session = updated;
                    } else {
                        session.llm_params.nsfw_input_mode = true;
                    }
                }
                let user_params = json!({
                    "viaInputFile": true,
                    "inputFileContent": content,
                });
                let user_msg = self.store.insert_message(
                    session_id,
                    "user",
                    Some(prompt),
                    Some(&user_params),
                )?;
                if !attachment_ids.is_empty() {
                    self.store
                        .bind_attachments_to_message(attachment_ids, &user_msg.id)?;
                }
                if session.title == "新对话" {
                    let short: String = content.trim().chars().take(18).collect();
                    if !short.is_empty() {
                        let _ = self.store.rename_session(session_id, &short);
                    }
                }
                return self.run_turn_for_user_message(session_id, &user_msg.id).await;
            }
            NsfwCommand::None => {}
        }

        let via_input_file = session.llm_params.nsfw_input_mode && !prompt.trim().is_empty();
        let user_params = via_input_file.then(|| json!({ "viaInputFile": true }));
        let user_msg = self
            .store
            .insert_message(session_id, "user", Some(prompt), user_params.as_ref())?;
        if !attachment_ids.is_empty() {
            self.store
                .bind_attachments_to_message(attachment_ids, &user_msg.id)?;
        }
        // 自动给首次发言的默认会话起标题
        if session.title == "新对话" {
            let short: String = prompt.trim().chars().take(18).collect();
            if !short.is_empty() {
                let _ = self.store.rename_session(session_id, &short);
            }
        }
        self.run_turn_for_user_message(session_id, &user_msg.id)
            .await
    }

    pub async fn regenerate(
        self: &Arc<Self>,
        session_id: &str,
        user_message_id: &str,
    ) -> AppResult<(AgentMessage, AgentMessage)> {
        self.sync_network_proxy();
        self.store.delete_messages_after(session_id, user_message_id)?;
        self.run_turn_for_user_message(session_id, user_message_id)
            .await
    }

    async fn run_turn_for_user_message(
        self: &Arc<Self>,
        session_id: &str,
        user_message_id: &str,
    ) -> AppResult<(AgentMessage, AgentMessage)> {
        let settings = self.store.get_settings()?;
        let session = self.store.get_session(session_id)?;
        let user_msg = self.store.get_message(user_message_id)?;
        let (provider, model_id, llm_params) =
            resolve_provider_and_model(&self.vault, &settings, Some(&session), None)?;

        let mut attachments = Vec::new();
        for att in &user_msg.attachments {
            if let Ok(ab) = self.read_attachment_bytes(att) {
                attachments.push(ab);
            }
        }
        let history = self.build_history_turns(
            session_id,
            user_message_id,
            session.history_turns.max(1) as usize,
        )?;
        let gen_params = parameters::factory().build("auto".into(), "auto".into(), llm_params);
        let combined_sys = if session.system_prompt.trim().is_empty() {
            settings.system_prompt.clone()
        } else if settings.system_prompt.trim().is_empty() {
            session.system_prompt.clone()
        } else {
            format!("{}\n\n{}", settings.system_prompt.trim(), session.system_prompt.trim())
        };

        let raw_user_text = user_msg.text.clone().unwrap_or_default();
        let via_input_file = user_msg
            .params
            .get("viaInputFile")
            .and_then(Value::as_bool)
            .unwrap_or(session.llm_params.nsfw_input_mode);
        let file_content = user_msg
            .params
            .get("inputFileContent")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| raw_user_text.clone());

        let att_ctx = self.format_attachments_context(&user_msg.attachments);
        // 检测用户显式 `/skill:<id>` 或 `/skill <id>` 触发的本地技能
        let explicit_skills = extract_explicit_skill_mentions(if via_input_file {
            &file_content
        } else {
            &raw_user_text
        });
        let skill_trigger_note = if !explicit_skills.is_empty() {
            let valid: Vec<String> = explicit_skills
                .into_iter()
                .filter(|sid| {
                    self.skills
                        .get_skill(sid)
                        .map(|d| d.summary.enabled)
                        .unwrap_or(false)
                })
                .collect();
            if !valid.is_empty() {
                let joined = valid
                    .iter()
                    .map(|id| format!("`{id}`"))
                    .collect::<Vec<_>>()
                    .join("、");
                format!(
                    "[系统提示：用户在本轮显式指定了本地技能 {joined}，请优先调用 `ReadSkill(skill_id)` 读取对应 `SKILL.md` 并遵循其指令执行。]"
                )
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        let mut prompt_for_model =
            if via_input_file && (!file_content.trim().is_empty() || !att_ctx.is_empty()) {
                let full_file_content = if att_ctx.is_empty() {
                    file_content
                } else if file_content.trim().is_empty() {
                    att_ctx
                } else {
                    format!("{file_content}\n\n{att_ctx}")
                };
                let _ = write_user_input(&self.input_root, session_id, &full_file_content)?;
                "用户的最新输入与附图元数据已写入 input.txt。请先调用 `ReadUserInput` 工具读取 input.txt 中的完整内容，再根据读取到的内容进行回复或执行任务。"
                    .to_string()
            } else if att_ctx.is_empty() {
                raw_user_text
            } else if raw_user_text.trim().is_empty() {
                att_ctx
            } else {
                format!("{raw_user_text}\n\n{att_ctx}")
            };
        if !skill_trigger_note.is_empty() {
            prompt_for_model = format!("{skill_trigger_note}\n\n{prompt_for_model}");
        }

        let mut chat_request = router::build_chat_request(
            &provider,
            &model_id,
            prompt_for_model.clone(),
            attachments,
            combined_sys.clone(),
            history,
            gen_params,
        )?;
        let supports_mid_turn = chat_request.supports_mid_turn_system_input();

        let mut definition = self
            .registry
            .get(&session.agent_type)
            .or_else(|| self.registry.get("general-purpose"))
            .ok_or_else(|| AppError::Config("未找到可用的内置 Agent 定义".into()))?;

        // 按「设置 → 漫画 → 气泡生成与嵌字模式」实时切换内置 Agent 提示词版本
        let bubble_mode = super::ai::agent::config::prompts::BubblePromptMode::from_setting(
            self.settings
                .value("comic", "bubbleMode")
                .as_str()
                .unwrap_or("nai_bubble"),
        );
        let bubble_mode_str =
            super::ai::agent::config::prompts::bubble_mode_key(bubble_mode).to_string();
        if supports_mid_turn {
            if let Some(baseline) = session.llm_params.interactions_baseline.as_ref() {
                // 冻结首轮顶层 system_instruction 以保住前缀缓存
                definition.system_prompt = baseline.frozen_system_prompt.clone();
            } else {
                let initial_stage = if definition.agent_type == "Plan" {
                    super::ai::agent::config::prompts::stage_prompt_discovery().to_string()
                } else {
                    super::ai::agent::config::prompts::stage_prompt_prompt_and_gen(bubble_mode)
                };
                definition.system_prompt = format!(
                    "{}\n\n{}",
                    super::ai::agent::config::prompts::INTERACTIONS_BASE_PROMPT,
                    initial_stage
                );
            }
        } else {
            match definition.agent_type.as_str() {
                "general-purpose" => {
                    definition.system_prompt =
                        super::ai::agent::config::prompts::general_purpose_prompt_for(bubble_mode);
                }
                "chat" => {
                    definition.system_prompt =
                        super::ai::agent::config::prompts::chat_prompt_for(bubble_mode);
                }
                "Plan" => {
                    definition.system_prompt =
                        super::ai::agent::config::prompts::plan_prompt_for(bubble_mode);
                }
                _ => {}
            }
        }

        // 若当前会话在输入框绑定了有效的漫画项目，则注入 `<bound_project>` 项目提示词并透传给工具上下文
        let bound_project_id = session
            .llm_params
            .resolved_project_id()
            .and_then(|pid| match self.gallery.get_active_comic_project(&pid) {
                Ok(Some(proj)) => {
                    let tree_summary = self
                        .gallery
                        .get_album_tree(Some(&pid))
                        .map(|t| super::ai::agent::config::prompts::format_project_tree_summary(&t))
                        .unwrap_or_default();
                    let info = super::ai::agent::config::prompts::BoundProjectPromptInfo {
                        project_id: pid.clone(),
                        name: proj["name"].as_str().unwrap_or("未命名项目").to_string(),
                        description: proj["meta"]["description"]
                            .as_str()
                            .unwrap_or("")
                            .to_string(),
                        reading_direction: proj["meta"]["readingDirection"]
                            .as_str()
                            .unwrap_or("rtl")
                            .to_string(),
                        tree_summary,
                    };
                    let project_block =
                        super::ai::agent::config::prompts::render_bound_project_prompt(&info);
                    if !definition.system_prompt.trim().is_empty() {
                        definition.system_prompt.push('\n');
                    }
                    definition.system_prompt.push_str(&project_block);

                    // 递归收集当前绑定漫画项目下所有已启用的 `docType == "rule"` 项目规则并注入系统提示词
                    let rule_items: Vec<super::ai::agent::config::prompts::ProjectRulePromptItem> =
                        self.gallery
                            .list_project_rule_docs(&pid)
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|d| {
                                let raw = d["content"].as_str().unwrap_or("");
                                let (enabled, body) =
                                    super::ai::agent::config::prompts::parse_rule_doc_frontmatter(
                                        raw,
                                    );
                                if !enabled || body.trim().is_empty() {
                                    return None;
                                }
                                Some(super::ai::agent::config::prompts::ProjectRulePromptItem {
                                    doc_id: d["id"].as_str().unwrap_or("").to_string(),
                                    name: d["name"].as_str().unwrap_or("未命名规则").to_string(),
                                    folder_path: d["folderPath"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_string(),
                                    body,
                                })
                            })
                            .collect();
                    let rules_block =
                        super::ai::agent::config::prompts::render_project_rules_prompt(
                            &pid,
                            &rule_items,
                        );
                    definition.system_prompt.push('\n');
                    definition.system_prompt.push_str(&rules_block);

                    // 若自上轮对话以来用户在图库中修改了当前项目，将增量变更注入本轮提示词
                    let user_deltas = self
                        .project_sync
                        .take_user_deltas_for_session(session_id, &pid);
                    let delta_block = format_project_sync_delta(&user_deltas);
                    if !delta_block.is_empty() {
                        prompt_for_model = format!("{delta_block}\n\n{prompt_for_model}");
                    }
                    Some(pid)
                }
                _ => None,
            });

        // 注入本地渐进式披露 Skills 清单（Level 1）及 always_on 技能正文
        if let Ok(all_skills) = self.skills.list_skills() {
            let mut on_demand = Vec::new();
            let mut always_on = Vec::new();
            for s in all_skills {
                if !s.enabled {
                    continue;
                }
                if s.always_on {
                    if let Ok(detail) = self.skills.get_skill(&s.id) {
                        if !detail.body.trim().is_empty() {
                            always_on.push((s.id.clone(), s.name.clone(), detail.body));
                        }
                    }
                } else {
                    on_demand.push(super::ai::agent::config::prompts::SkillPromptEntry {
                        id: s.id,
                        name: s.name,
                        description: s.description,
                        resource_count: s.resource_files.len(),
                    });
                }
            }
            let skills_block = super::ai::agent::config::prompts::render_available_skills_prompt(
                &on_demand,
                &always_on,
            );
            if !skills_block.is_empty() {
                if !definition.system_prompt.trim().is_empty() {
                    definition.system_prompt.push('\n');
                }
                definition.system_prompt.push_str(&skills_block);
            }
        }

        // 构造过滤后的工具池（保留 TodoList 句柄）
        let worker_pool = Arc::new(ToolPool::new());
        for (_, tool) in self
            .tools
            .filter_for_agent(&definition.tools, &definition.disallowed_tools)
        {
            worker_pool.register_arc(tool);
        }
        worker_pool.share_todo_list_from(&self.tools);

        // Gemini Interactions 会话基线冻结与模式/设置热切换 Diff
        if supports_mid_turn {
            let mut next_params = session.llm_params.clone();
            if let Some(prev) = next_params.interactions_baseline.clone() {
                // 重新强制锁死顶层 system_prompt（避免上面追加的项目/Skill 块改动顶层前缀）
                definition.system_prompt = prev.frozen_system_prompt.clone();
                let mut baseline_dirty = false;
                let mut updated = prev.clone();

                if prev.last_agent_type != definition.agent_type {
                    let prev_tool_names: std::collections::HashSet<String> = self
                        .registry
                        .get(&prev.last_agent_type)
                        .map(|d| {
                            self.tools
                                .filter_for_agent(&d.tools, &d.disallowed_tools)
                                .into_iter()
                                .map(|(name, _)| name)
                                .collect()
                        })
                        .unwrap_or_default();
                    let cur_tools: Vec<super::ai::chat::ToolDefinition> = worker_pool
                        .all()
                        .into_iter()
                        .map(|t| {
                            let s = t.spec();
                            super::ai::chat::ToolDefinition {
                                name: s.name.clone(),
                                description: s.description.clone(),
                                schema: s.schema.clone(),
                            }
                        })
                        .collect();
                    let cur_names: std::collections::HashSet<String> =
                        cur_tools.iter().map(|t| t.name.clone()).collect();
                    let added_tools: Vec<super::ai::chat::ToolDefinition> = cur_tools
                        .into_iter()
                        .filter(|t| !prev_tool_names.contains(&t.name))
                        .collect();
                    let removed_tool_names: Vec<String> = prev_tool_names
                        .into_iter()
                        .filter(|n| !cur_names.contains(n))
                        .collect();
                    chat_request
                        .mid_turn_updates
                        .push(super::ai::chat::MidTurnSystemUpdate {
                            text: super::ai::agent::config::prompts::mode_switch_instruction(
                                &prev.last_agent_type,
                                &definition.agent_type,
                            ),
                            added_tools,
                            removed_tool_names,
                            reason: super::ai::chat::MidTurnUpdateReason::ModeSwitch,
                        });
                    updated.last_agent_type = definition.agent_type.clone();
                    baseline_dirty = true;
                }

                if prev.last_bubble_mode != bubble_mode_str {
                    chat_request
                        .mid_turn_updates
                        .push(super::ai::chat::MidTurnSystemUpdate {
                            text: super::ai::agent::config::prompts::bubble_mode_switch_instruction(
                                bubble_mode,
                            ),
                            added_tools: Vec::new(),
                            removed_tool_names: Vec::new(),
                            reason: super::ai::chat::MidTurnUpdateReason::SettingChange,
                        });
                    updated.last_bubble_mode = bubble_mode_str.clone();
                    baseline_dirty = true;
                }

                if baseline_dirty {
                    next_params.interactions_baseline = Some(updated);
                    let _ = self.store.update_session_model(
                        session_id,
                        None,
                        None,
                        None,
                        Some(&next_params),
                    );
                }
                if !chat_request.mid_turn_updates.is_empty() {
                    if let Ok(val) = serde_json::to_value(&chat_request.mid_turn_updates) {
                        let _ = self.store.merge_message_param(
                            user_message_id,
                            "pre_system_updates",
                            val,
                        );
                    }
                }
            } else {
                next_params.interactions_baseline =
                    Some(super::types::InteractionsSessionBaseline {
                        frozen_system_prompt: definition.system_prompt.clone(),
                        last_agent_type: definition.agent_type.clone(),
                        last_bubble_mode: bubble_mode_str.clone(),
                    });
                let _ = self.store.update_session_model(
                    session_id,
                    None,
                    None,
                    None,
                    Some(&next_params),
                );
            }
        }

        let blocks: StreamBlocks = Arc::new(Mutex::new(Vec::new()));
        let emitter = Arc::new(StreamDeltaEmitter::new(
            self.app.clone(),
            session_id.to_string(),
            user_message_id.to_string(),
        ));
        let turn_started = std::time::Instant::now();
        let first_token_ms: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));

        let inner_text_cb = make_stream_text_cb(emitter.clone(), blocks.clone());
        let ttft_for_text = first_token_ms.clone();
        let on_text_delta: TextDeltaCallback = Arc::new(move |delta| {
            let has_content = delta
                .text
                .as_deref()
                .map(|s| !s.is_empty())
                .unwrap_or(false)
                || delta
                    .thinking
                    .as_deref()
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
            if has_content {
                if let Ok(mut g) = ttft_for_text.lock() {
                    if g.is_none() {
                        *g = Some(turn_started.elapsed().as_millis() as u64);
                    }
                }
            }
            inner_text_cb(delta);
        });

        let inner_tool_cb = make_tool_event_cb(
            self.app.clone(),
            session_id.to_string(),
            user_message_id.to_string(),
            blocks.clone(),
            Some(emitter.clone()),
        );
        let ttft_for_tool = first_token_ms.clone();
        let on_tool_event: ToolEventCallback = Arc::new(move |evt| {
            if matches!(evt, MessageEvent::ToolUse { .. }) {
                if let Ok(mut g) = ttft_for_tool.lock() {
                    if g.is_none() {
                        *g = Some(turn_started.elapsed().as_millis() as u64);
                    }
                }
            }
            inner_tool_cb(evt);
        });

        self.emit(
            "agent://status",
            json!({ "sessionId": session_id, "messageId": user_message_id, "phase": "generating" }),
        );
        for (idx, upd) in chat_request.mid_turn_updates.iter().enumerate() {
            let reason = serde_json::to_value(upd.reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_else(|| "mode_switch".to_string());
            let added: Vec<String> = upd.added_tools.iter().map(|t| t.name.clone()).collect();
            self.emit(
                "agent://tool",
                json!({
                    "sessionId": session_id,
                    "messageId": user_message_id,
                    "kind": "system_update",
                    "id": format!("pre-sys-{user_message_id}-{idx}"),
                    "tool": "SystemUpdate",
                    "reason": reason,
                    "text": upd.text,
                    "addedTools": added,
                    "removedToolNames": upd.removed_tool_names,
                }),
            );
        }

        let query_engine = self.query_engine.clone();
        let task_store = self.task_store.clone();
        let mcp = self.mcp.clone();
        let sid = session_id.to_string();
        let uid = user_message_id.to_string();
        let prompt_text = prompt_for_model;
        let parent_sys = (!combined_sys.trim().is_empty()).then_some(combined_sys);

        let handle = tokio::spawn(async move {
            let _ = &mcp;
            run_agent(RunAgentParams {
                definition,
                prompt: prompt_text,
                chat_request,
                tools: worker_pool,
                engine: query_engine,
                task_store,
                run_mode: AgentRunMode::Foreground,
                parent_system_prompt: parent_sys,
                project_cwd: None,
                permission_override: None,
                initial_attachments: Vec::new(),
                abort_signal: None,
                session_id: Some(sid.clone()),
                role_state_scope_id: None,
                project_id: bound_project_id,
                correlation_id: Some(uid.clone()),
                rollback_session_id: Some(sid),
                rollback_request_id: Some(uid),
                query_source: Some(QuerySource::ReplMainThread),
                token_stats: None,
                session_logger: None,
                on_text_delta: Some(on_text_delta),
                on_tool_event: Some(on_tool_event),
            })
            .await
        });

        {
            if let Ok(mut g) = self.aborts.lock() {
                if let Some(prev) = g.insert(session_id.to_string(), handle.abort_handle()) {
                    prev.abort();
                }
            }
        }

        let join_res = handle.await;
        emitter.flush();
        if let Ok(mut g) = self.aborts.lock() {
            g.remove(session_id);
        }
        self.emit(
            "agent://status",
            json!({ "sessionId": session_id, "messageId": user_message_id, "phase": "idle" }),
        );

        let mut final_blocks = blocks.lock().ok().map(|g| g.clone()).unwrap_or_default();

        match join_res {
            Ok(Ok(run_res)) => {
                let text = concat_blocks_text(&final_blocks, "text")
                    .or_else(|| run_res.final_text.clone())
                    .map(|s| strip_leaked_host_tool_log(&s))
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let thinking = concat_blocks_text(&final_blocks, "thinking")
                    .or_else(|| run_res.thinking_content.clone())
                    .filter(|s| !s.trim().is_empty());
                let mut timeline = restore_timeline_from_blocks(&final_blocks);
                for upd in run_res.system_updates {
                    timeline.push(super::ai::chat::TimelineSegment::SystemUpdate(upd));
                }
                let total_ms = turn_started.elapsed().as_millis() as u64;
                let ttft_ms = first_token_ms.lock().ok().and_then(|g| *g);
                let completion_tokens = run_res.usage.completion_tokens.unwrap_or(0);
                let tps = if completion_tokens > 0 && total_ms > 0 {
                    let gen_ms = total_ms.saturating_sub(ttft_ms.unwrap_or(0));
                    let denom_ms = if gen_ms >= 50 { gen_ms } else { total_ms };
                    Some(((completion_tokens as f64 / (denom_ms as f64 / 1000.0)) * 10.0).round() / 10.0)
                } else {
                    None
                };
                let mut params = json!({
                    "model": model_id,
                    "provider": provider.name,
                    "usage": run_res.usage,
                    "timing": {
                        "ttft_ms": ttft_ms,
                        "total_ms": total_ms,
                        "tps": tps,
                    },
                    "blocks": final_blocks,
                    "timeline": timeline,
                });
                if let Some(t) = thinking {
                    params["thinking_content"] = json!(t);
                }
                let assistant_msg = self.store.insert_message(
                    session_id,
                    "assistant",
                    text.as_deref(),
                    Some(&params),
                )?;
                let fresh_user = self.store.get_message(user_message_id)?;
                Ok((fresh_user, assistant_msg))
            }
            Ok(Err(err)) => {
                normalize_interrupted_blocks(&mut final_blocks);
                if !final_blocks.is_empty() {
                    let text = concat_blocks_text(&final_blocks, "text");
                    let params = json!({
                        "model": model_id,
                        "provider": provider.name,
                        "blocks": final_blocks,
                        "interrupted": true,
                    });
                    let _ = self.store.insert_message(
                        session_id,
                        "assistant",
                        text.as_deref(),
                        Some(&params),
                    );
                }
                let _ = self.store.insert_message(
                    session_id,
                    "error",
                    Some(&err.to_string()),
                    None,
                );
                Err(err)
            }
            Err(_) => {
                normalize_interrupted_blocks(&mut final_blocks);
                if !final_blocks.is_empty() {
                    let text = concat_blocks_text(&final_blocks, "text");
                    let params = json!({
                        "model": model_id,
                        "provider": provider.name,
                        "blocks": final_blocks,
                        "cancelled": true,
                    });
                    let _ = self.store.insert_message(
                        session_id,
                        "assistant",
                        text.as_deref(),
                        Some(&params),
                    );
                }
                Err(AppError::Canceled)
            }
        }
    }
}

enum NsfwCommand {
    None,
    EnableOnly,
    DisableOnly,
    EnableWithContent(String),
}

fn parse_nsfw_command(prompt: &str) -> NsfwCommand {
    let trimmed = prompt.trim();
    if trimmed.eq_ignore_ascii_case("/normal") {
        return NsfwCommand::DisableOnly;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "/nsfw" {
        return NsfwCommand::EnableOnly;
    }
    if lower.starts_with("/nsfw") {
        let rest = &trimmed[5..];
        if rest.chars().next().map(|c| c.is_whitespace()).unwrap_or(false) {
            let arg = rest.trim();
            if arg.is_empty()
                || arg.eq_ignore_ascii_case("on")
                || arg == "开"
                || arg == "开启"
            {
                return NsfwCommand::EnableOnly;
            }
            if arg.eq_ignore_ascii_case("off") || arg == "关" || arg == "关闭" {
                return NsfwCommand::DisableOnly;
            }
            return NsfwCommand::EnableWithContent(arg.to_string());
        }
    }
    NsfwCommand::None
}

fn resolve_quick_provider_and_model(
    vault: &ProvidersVault,
    settings: &AgentSettings,
    session: Option<&AgentSession>,
) -> AppResult<(ModelProvider, String)> {
    let q_pid = settings.quick_provider_id.trim();
    let q_model = settings.quick_model.trim();
    if !q_pid.is_empty() && !q_model.is_empty() {
        if let Some(p) = vault
            .list()
            .into_iter()
            .find(|p| p.id == q_pid && p.is_configured())
        {
            return Ok((p, q_model.to_string()));
        }
    }
    let (p, m, _) = resolve_provider_and_model(vault, settings, session, None)?;
    Ok((p, m))
}

fn build_compaction_transcript(msgs: &[AgentMessage]) -> String {
    const MAX_CHARS: usize = 60_000;
    let mut parts: Vec<String> = Vec::new();
    for m in msgs {
        let role = match m.role.as_str() {
            "user" => "用户",
            "assistant" => {
                if m.params
                    .get("compaction")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    "先前摘要"
                } else {
                    "助手"
                }
            }
            _ => continue,
        };
        let mut entry = String::new();
        if let Some(t) = m.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            entry.push_str(t);
        }
        if m.role == "assistant" {
            if let Some(blocks) = m.params.get("blocks").and_then(Value::as_array) {
                for b in blocks {
                    if b.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    let raw_tool = b.get("tool").and_then(Value::as_str).unwrap_or("");
                    let tool = if raw_tool == "FixToolCall" {
                        b.get("output")
                            .and_then(|o| o.get("amended_tool"))
                            .and_then(Value::as_str)
                            .unwrap_or(raw_tool)
                    } else {
                        raw_tool
                    };
                    if tool == "WritePromptCard" {
                        if let Some(out) = b.get("output") {
                            let title = out.get("title").and_then(Value::as_str).unwrap_or("");
                            let notes = out.get("notes").and_then(Value::as_str).unwrap_or("");
                            if !title.is_empty() || !notes.is_empty() {
                                entry.push_str(&format!("\n[提示词卡片：{title}] {notes}"));
                            }
                        }
                    } else if tool == "NovelAI" {
                        if let Some(out) = b.get("output") {
                            let jid = out.get("jobId").and_then(Value::as_str).unwrap_or("");
                            let hashes: Vec<&str> = out
                                .get("images")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|i| i.get("blobHash").and_then(Value::as_str))
                                        .collect()
                                })
                                .unwrap_or_default();
                            if !hashes.is_empty() {
                                entry.push_str(&format!(
                                    "\n[NovelAI 生图 jobId={jid} blobHash={}]",
                                    hashes.join(", ")
                                ));
                            }
                        }
                    } else if tool == "ComicTypeset" || tool == "ImageOverlay" {
                        if let Some(out) = b.get("output") {
                            let act = out.get("action").and_then(Value::as_str).unwrap_or("");
                            let hash = out.get("blobHash").and_then(Value::as_str).unwrap_or("");
                            let jid = out.get("jobId").and_then(Value::as_str).unwrap_or("");
                            if !hash.is_empty() {
                                entry.push_str(&format!(
                                    "\n[{tool}({act}) jobId={jid} blobHash={hash}]"
                                ));
                            }
                        }
                    }
                }
            }
        } else if m.role == "user" && !m.attachments.is_empty() {
            let hashes: Vec<&str> = m
                .attachments
                .iter()
                .filter_map(|a| a.blob_hash.as_deref())
                .filter(|s| !s.trim().is_empty())
                .collect();
            if !hashes.is_empty() {
                entry.push_str(&format!("\n[用户附图 blobHash={}]", hashes.join(", ")));
            }
        }
        if !entry.trim().is_empty() {
            parts.push(format!("{role}：{entry}"));
        }
    }
    let full = parts.join("\n\n");
    if full.chars().count() <= MAX_CHARS {
        return full;
    }
    let head: String = full.chars().take(MAX_CHARS / 3).collect();
    let tail_skip = full.chars().count().saturating_sub((MAX_CHARS * 2) / 3);
    let tail: String = full.chars().skip(tail_skip).collect();
    format!("{head}\n\n...（中间较早内容已省略）...\n\n{tail}")
}

/// 从待压缩的历史消息中确定性提取最近生成的图片/附图 `blobHash` 与 `jobId`，
/// 直接追加到换窗摘要末尾，避免总结模型遗漏哈希导致新窗口找不到上一轮图片。
fn build_recent_media_handoff(msgs: &[AgentMessage]) -> String {
    let mut items: Vec<String> = Vec::new();
    for m in msgs {
        if m.role == "user" {
            for att in &m.attachments {
                if let Some(h) = att
                    .blob_hash
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    items.push(format!("- 用户附图：`blob_hash={h}`"));
                }
            }
        } else if m.role == "assistant" {
            if let Some(blocks) = m.params.get("blocks").and_then(Value::as_array) {
                for b in blocks {
                    if b.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    let raw_tool = b.get("tool").and_then(Value::as_str).unwrap_or("");
                    let Some(out) = b.get("output") else {
                        continue;
                    };
                    let tool = if raw_tool == "FixToolCall" {
                        out.get("amended_tool")
                            .and_then(Value::as_str)
                            .unwrap_or(raw_tool)
                    } else {
                        raw_tool
                    };
                    if tool == "NovelAI" {
                        let jid = out.get("jobId").and_then(Value::as_str).unwrap_or("");
                        if let Some(imgs) = out.get("images").and_then(Value::as_array) {
                            for img in imgs {
                                if let Some(h) = img.get("blobHash").and_then(Value::as_str) {
                                    items.push(format!(
                                        "- NovelAI 生图：`blob_hash={h}`（`jobId={jid}`）"
                                    ));
                                }
                            }
                        }
                    } else if tool == "ComicTypeset" || tool == "ImageOverlay" {
                        let act = out.get("action").and_then(Value::as_str).unwrap_or("");
                        let jid = out.get("jobId").and_then(Value::as_str).unwrap_or("");
                        if let Some(h) = out.get("blobHash").and_then(Value::as_str) {
                            items.push(format!(
                                "- {tool}({act}) 成图：`blob_hash={h}`（`jobId={jid}`）"
                            ));
                        }
                    }
                }
            }
        }
    }
    if items.is_empty() {
        return String::new();
    }
    let keep = if items.len() > 8 {
        &items[items.len() - 8..]
    } else {
        &items[..]
    };
    format!(
        "### 最近图片与任务索引（按时间顺序，可直接传给 ComicTypeset / ImageOverlay / NovelAI / ReadImage）\n{}",
        keep.join("\n")
    )
}

pub(crate) fn resolve_provider_and_model(
    vault: &ProvidersVault,
    settings: &AgentSettings,
    session: Option<&AgentSession>,
    model_override: Option<&str>,
) -> AppResult<(ModelProvider, String, ModelParamSettings)> {
    let providers = vault.list();
    let desired_pid = session
        .and_then(|s| s.provider_id.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let d = settings.default_provider_id.trim();
            (!d.is_empty()).then_some(d)
        });

    let provider = desired_pid
        .and_then(|pid| providers.iter().find(|p| p.id == pid && p.is_configured()))
        .or_else(|| providers.iter().find(|p| p.is_configured()))
        .cloned()
        .ok_or_else(|| {
            AppError::Config(
                "尚未配置可用的 LLM 供应商，请前往「设置 → 智能体与模型」填写 API Key 并启用供应商。"
                    .into(),
            )
        })?;

    let model_id = model_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            session
                .and_then(|s| s.model.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            let d = settings.default_model.trim();
            (!d.is_empty()).then_some(d)
        })
        .or_else(|| provider.models.first().map(|m| m.id.as_str()))
        .map(str::to_string)
        .ok_or_else(|| {
            AppError::Config(format!(
                "供应商「{}」尚未添加任何模型，请在设置中添加模型 ID。",
                provider.name
            ))
        })?;

    let llm_params = session
        .map(|s| s.llm_params.clone())
        .unwrap_or_else(|| settings.default_params.clone());

    Ok((provider, model_id, llm_params))
}

fn concat_blocks_text(blocks: &[Value], kind: &str) -> Option<String> {
    let mut parts = Vec::new();
    for b in blocks {
        if b.get("type").and_then(Value::as_str) == Some(kind) {
            if let Some(c) = b.get("content").and_then(Value::as_str) {
                if !c.is_empty() {
                    parts.push(c);
                }
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.concat())
    }
}

fn normalize_interrupted_blocks(blocks: &mut [Value]) {
    for b in blocks.iter_mut() {
        if b.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let st = b.get("status").and_then(Value::as_str).unwrap_or("");
        if matches!(st, "pending" | "running" | "") {
            if let Some(obj) = b.as_object_mut() {
                obj.insert("status".into(), json!("error"));
                obj.insert("is_error".into(), json!(true));
                obj.entry("output").or_insert(json!("已中止"));
            }
        }
    }
}

fn append_text_delta(blocks: &mut Vec<Value>, delta: &str) {
    if delta.is_empty() {
        return;
    }
    if let Some(last) = blocks.last_mut() {
        if last.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(c) = last.get("content").and_then(Value::as_str) {
                let merged = format!("{c}{delta}");
                if let Some(obj) = last.as_object_mut() {
                    obj.insert("content".into(), json!(merged));
                }
                return;
            }
        }
    }
    blocks.push(json!({ "type": "text", "content": delta }));
}

fn append_thinking_delta(blocks: &mut Vec<Value>, delta: &str) {
    if delta.is_empty() {
        return;
    }
    let seg_start = blocks
        .iter()
        .rposition(|b| matches!(b.get("type").and_then(Value::as_str), Some("tool_use")))
        .map(|i| i + 1)
        .unwrap_or(0);
    let now = now_ms();
    if let Some(rel) = blocks[seg_start..]
        .iter()
        .position(|b| b.get("type").and_then(Value::as_str) == Some("thinking"))
    {
        let idx = seg_start + rel;
        if let Some(c) = blocks[idx].get("content").and_then(Value::as_str) {
            let merged = format!("{c}{delta}");
            let started = blocks[idx].get("started_at").and_then(Value::as_i64);
            if let Some(obj) = blocks[idx].as_object_mut() {
                obj.insert("content".into(), json!(merged));
                if let Some(s) = started {
                    obj.insert("duration_ms".into(), json!((now - s).max(0)));
                }
            }
            return;
        }
    }
    blocks.insert(
        seg_start,
        json!({
            "type": "thinking",
            "content": delta,
            "started_at": now,
            "duration_ms": 0,
        }),
    );
}

#[derive(Default)]
struct PendingStreamDelta {
    text: String,
    thinking: String,
    scheduled: bool,
}

/// 将高频逐 token 的流式增量按 ~55ms 合并后再通过 Tauri IPC 推送给 WebView，
/// 避免高频 `app.emit` 抢占前端主线程；在工具调用或流结束前可调用 `flush()` 立即落袋保证顺序。
struct StreamDeltaEmitter {
    app: Arc<RwLock<Option<AppHandle>>>,
    session_id: String,
    message_id: String,
    pending: Mutex<PendingStreamDelta>,
}

impl StreamDeltaEmitter {
    fn new(app: Arc<RwLock<Option<AppHandle>>>, session_id: String, message_id: String) -> Self {
        Self {
            app,
            session_id,
            message_id,
            pending: Mutex::new(PendingStreamDelta::default()),
        }
    }

    fn push(self: &Arc<Self>, text: Option<&str>, thinking: Option<&str>) {
        let should_spawn = {
            let Ok(mut g) = self.pending.lock() else {
                return;
            };
            if let Some(t) = text {
                g.text.push_str(t);
            }
            if let Some(th) = thinking {
                g.thinking.push_str(th);
            }
            if g.text.is_empty() && g.thinking.is_empty() {
                return;
            }
            if !g.scheduled {
                g.scheduled = true;
                true
            } else {
                false
            }
        };
        if should_spawn {
            let me = Arc::clone(self);
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(55)).await;
                me.flush();
            });
        }
    }

    fn flush(&self) {
        let (text, thinking) = {
            let Ok(mut g) = self.pending.lock() else {
                return;
            };
            g.scheduled = false;
            if g.text.is_empty() && g.thinking.is_empty() {
                return;
            }
            let t = (!g.text.is_empty()).then(|| std::mem::take(&mut g.text));
            let th = (!g.thinking.is_empty()).then(|| std::mem::take(&mut g.thinking));
            (t, th)
        };
        if let Ok(g) = self.app.read() {
            if let Some(handle) = g.as_ref() {
                let _ = handle.emit(
                    "agent://stream",
                    json!({
                        "sessionId": self.session_id,
                        "messageId": self.message_id,
                        "textDelta": text,
                        "thinkingDelta": thinking,
                    }),
                );
            }
        }
    }
}

fn make_stream_text_cb(
    emitter: Arc<StreamDeltaEmitter>,
    blocks: StreamBlocks,
) -> TextDeltaCallback {
    let splitter = Arc::new(Mutex::new(StreamContentSplitter::default()));
    Arc::new(move |delta| {
        let cleaned = delta.text.as_deref().map(|t| {
            splitter
                .lock()
                .map(|mut s| s.push(t))
                .unwrap_or_else(|_| t.to_string())
        });
        if let Ok(mut g) = blocks.lock() {
            if let Some(th) = delta.thinking.as_deref() {
                append_thinking_delta(&mut g, th);
            }
            if let Some(tx) = cleaned.as_deref() {
                append_text_delta(&mut g, tx);
            }
        }
        emitter.push(cleaned.as_deref(), delta.thinking.as_deref());
    })
}

fn make_tool_event_cb(
    app: Arc<RwLock<Option<AppHandle>>>,
    session_id: String,
    message_id: String,
    blocks: StreamBlocks,
    emitter: Option<Arc<StreamDeltaEmitter>>,
) -> ToolEventCallback {
    Arc::new(move |evt| {
        if let Some(em) = emitter.as_ref() {
            em.flush();
        }
        match evt {
        MessageEvent::ToolUse {
            id,
            tool,
            input,
            thought_signature,
        } => {
            if let Ok(mut g) = blocks.lock() {
                let mut b = json!({
                    "type": "tool_use",
                    "id": id.as_str(),
                    "tool": tool,
                    "input": input,
                    "status": "pending",
                });
                if let Some(sig) = thought_signature {
                    b["thoughtSignature"] = json!(sig);
                }
                g.push(b);
            }
            if let Ok(g) = app.read() {
                if let Some(handle) = g.as_ref() {
                    let _ = handle.emit(
                        "agent://tool",
                        json!({
                            "sessionId": session_id,
                            "messageId": message_id,
                            "kind": "use",
                            "id": id.as_str(),
                            "tool": tool,
                            "input": input,
                        }),
                    );
                }
            }
        }
        MessageEvent::ToolResult {
            id,
            tool,
            output,
            is_error,
        } => {
            if let Ok(mut g) = blocks.lock() {
                if let Some(b) = g.iter_mut().rev().find(|b| {
                    b.get("type").and_then(Value::as_str) == Some("tool_use")
                        && b.get("id").and_then(Value::as_str) == Some(id.as_str())
                }) {
                    if let Some(obj) = b.as_object_mut() {
                        obj.insert(
                            "status".into(),
                            json!(if *is_error { "error" } else { "success" }),
                        );
                        obj.insert("output".into(), output.clone());
                        if *is_error {
                            obj.insert("is_error".into(), json!(true));
                        }
                    }
                }
            }
            if let Ok(g) = app.read() {
                if let Some(handle) = g.as_ref() {
                    let _ = handle.emit(
                        "agent://tool",
                        json!({
                            "sessionId": session_id,
                            "messageId": message_id,
                            "kind": "result",
                            "id": id.as_str(),
                            "tool": tool,
                            "output": output,
                            "isError": is_error,
                        }),
                    );
                }
            }
        }
        MessageEvent::SystemUpdate {
            id,
            reason,
            text,
            added_tools,
            removed_tool_names,
        } => {
            if let Ok(mut g) = blocks.lock() {
                g.push(json!({
                    "type": "system_update",
                    "id": id.as_str(),
                    "reason": reason,
                    "text": text,
                    "addedTools": added_tools,
                    "removedToolNames": removed_tool_names,
                }));
            }
            if let Ok(g) = app.read() {
                if let Some(handle) = g.as_ref() {
                    let _ = handle.emit(
                        "agent://tool",
                        json!({
                            "sessionId": session_id,
                            "messageId": message_id,
                            "kind": "system_update",
                            "id": id.as_str(),
                            "tool": "SystemUpdate",
                            "reason": reason,
                            "text": text,
                            "addedTools": added_tools,
                            "removedToolNames": removed_tool_names,
                        }),
                    );
                }
            }
        }
        MessageEvent::Retry {
            attempt,
            max_retries,
            ..
        } => {
            if let Ok(g) = app.read() {
                if let Some(handle) = g.as_ref() {
                    let _ = handle.emit(
                        "agent://status",
                        json!({
                            "sessionId": session_id,
                            "messageId": message_id,
                            "phase": "retrying",
                            "attempt": attempt,
                            "max": max_retries,
                        }),
                    );
                }
            }
        }
        _ => {}
        }
    })
}

fn sniff_mime(head: &[u8]) -> &'static str {
    if head.len() >= 8 && &head[..8] == b"\x89PNG\r\n\x1a\n" {
        "image/png"
    } else if head.len() >= 2 && head[0] == 0xff && head[1] == 0xd8 {
        "image/jpeg"
    } else if head.len() >= 4 && &head[..4] == b"RIFF" {
        "image/webp"
    } else if head.len() >= 4 && &head[..4] == b"GIF8" {
        "image/gif"
    } else {
        "image/png"
    }
}
