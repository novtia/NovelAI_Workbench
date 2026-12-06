//! 单画师后台并发视觉打标引擎。
//!
//! 每位画师（每张图）运行在独立的异步任务中，通过 `tokio::sync::Semaphore` 控制并发度（默认 10 并发），
//! **不直接把图片作为附件塞进首轮消息**，而是通过 `QueryEngine` + 仅含 `ReadImage` 的精简工具池，
//! 让模型先调用 `ReadImage` 工具阅读对应画师的作品图，再输出 `styleTags`（标签列表）+ `styleNote`（自然语言描述），
//! 落库持久化并通过 Tauri 事件实时推送进度与图库刷新。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tokio::sync::Semaphore;

use crate::contexts::agent::ai::agent::core::context::{AbortHandle, AbortSignal, ToolUseContext};
use crate::contexts::agent::ai::agent::core::permission::PermissionMode;
use crate::contexts::agent::ai::agent::exec::query::{QueryEngine, QueryRequest};
use crate::contexts::agent::ai::agent::tools::read_image::TOOL_NAME as READ_IMAGE_TOOL_NAME;
use crate::contexts::agent::ai::agent::tools::ToolPool;
use crate::contexts::agent::ai::agent::types::{AgentId, QuerySource};
use crate::contexts::agent::ai::parameters;
use crate::contexts::agent::ai::router;
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::agent::providers_vault::ProvidersVault;
use crate::contexts::agent::service::resolve_provider_and_model;
use crate::contexts::agent::storage::AgentStore;
use crate::contexts::gallery::application::{GalleryService, SingleArtistTarget};
use crate::contexts::gallery::domain::normalize_style_tags;
use crate::contexts::gallery::rules::tag_key;
use crate::contexts::settings::application::SettingsService;
use crate::kernel::clock::{new_id, now_ms};

pub const DEFAULT_CONCURRENCY: usize = 10;
const MAX_CONCURRENCY: usize = 20;
const MAX_ERROR_LOG: usize = 50;

const TAGGING_SYSTEM_PROMPT: &str = r#"你是一名资深二次元插画与 NovelAI 画师风格分析师。
你的任务是先调用 `ReadImage` 工具阅读指定画师的作品图，再仔细观察画面，提炼出该画师最具辨识度的视觉画风特征，输出结构化 JSON，供后续 AI 选画师和搭配画师串使用。

执行流程（严格遵守）：
1. 第一步必须先调用 `ReadImage` 工具（传 `source: "gallery"` 与给定的 `artwork_id`）查看图片，严禁跳过看图或凭画师名盲猜。
2. 看完图片后，重点从以下维度提炼（只写画面中确实体现的显著特征，不要凑数）：
   - 上色技法：如 厚涂、半厚涂、平涂、赛璐璐、水彩、油画感、伪厚涂、粉彩、清透上色 等
   - 人物脸部画风：如 人物脸部国风、日系萌系、韩系精致、美系写实、复古90年代、锐利眼型、圆脸幼态、成熟御姐脸、精致眉眼 等
   - 线条质感：如 无线厚涂、精细细线、粗线条、手绘草稿感、彩色线稿、硬边阴影 等
   - 光影与色彩：如 柔光氛围、强对比光影、逆光通透、高饱和鲜艳、低饱和灰调、暖色调、冷色调、赛博霓虹、电影感打光 等
   - 质感与造型倾向：如 肉感丰满、纤细修长、精致服饰褶皱、皮肤光泽感、丝袜/材质细腻、写实肌理、华丽背景 等

最终输出格式要求（看图后严格输出纯 JSON 对象，不要输出任何额外解释）：
{
  "tags": ["标签1", "标签2", "标签3"],
  "note": "1-2句凝练的中文自然语言画风总结，说明该画师最突出的笔触、脸部风格、光影质感及适合搭配的题材。"
}

约束：
- `tags` 输出 5 到 10 个中文短标签（每个 2-10 字，精炼准确，不要写角色名/场景物品名，只写画风与表现技法）。
- `note` 限制在 30 到 160 字以内，信息密度高，便于模型快速理解这位画师的风格定位。"#;

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StartTaggingRequest {
    /// `"missing"`（默认，仅打未打标画师）| `"all"`（全量重打）| `"selected"`（仅打 `artists` 指定画师）
    #[serde(default)]
    pub mode: Option<String>,
    /// 当 `mode == "selected"` 时指定的画师名列表
    #[serde(default)]
    pub artists: Vec<String>,
    /// 并发数（默认 10，范围 1..=20）
    #[serde(default)]
    pub concurrency: Option<usize>,
    /// 可选附加打标指令（例如用户自定义的重点关注维度）
    #[serde(default)]
    pub custom_instruction: Option<String>,
    /// 可选会话 ID，用于优先采用该会话选定的 Provider 与模型
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistTagError {
    pub artist: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistTaggingStatus {
    pub job_id: String,
    pub status: String,
    pub running: bool,
    pub mode: String,
    pub concurrency: usize,
    pub total: usize,
    pub done: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub in_flight: Vec<String>,
    pub last_tagged_artist: String,
    pub last_tags: Vec<String>,
    pub model: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub errors: Vec<ArtistTagError>,
}

impl Default for ArtistTaggingStatus {
    fn default() -> Self {
        Self {
            job_id: String::new(),
            status: "idle".into(),
            running: false,
            mode: "missing".into(),
            concurrency: DEFAULT_CONCURRENCY,
            total: 0,
            done: 0,
            succeeded: 0,
            failed: 0,
            in_flight: Vec::new(),
            last_tagged_artist: String::new(),
            last_tags: Vec::new(),
            model: String::new(),
            started_at: 0,
            finished_at: None,
            errors: Vec::new(),
        }
    }
}

struct RuntimeState {
    status: ArtistTaggingStatus,
    cancel: Arc<AtomicBool>,
    abort_handle: Option<AbortHandle>,
    last_sync_emit: Instant,
}

pub struct ArtistTagger {
    gallery: Arc<GalleryService>,
    settings: Arc<SettingsService>,
    store: Arc<AgentStore>,
    vault: Arc<ProvidersVault>,
    query_engine: Arc<dyn QueryEngine>,
    read_image_tools: Arc<ToolPool>,
    app: Arc<RwLock<Option<AppHandle>>>,
    runtime: Arc<Mutex<RuntimeState>>,
}

impl ArtistTagger {
    pub fn new(
        gallery: Arc<GalleryService>,
        settings: Arc<SettingsService>,
        store: Arc<AgentStore>,
        vault: Arc<ProvidersVault>,
        query_engine: Arc<dyn QueryEngine>,
        read_image_tools: Arc<ToolPool>,
        app: Arc<RwLock<Option<AppHandle>>>,
    ) -> Self {
        Self {
            gallery,
            settings,
            store,
            vault,
            query_engine,
            read_image_tools,
            app,
            runtime: Arc::new(Mutex::new(RuntimeState {
                status: ArtistTaggingStatus::default(),
                cancel: Arc::new(AtomicBool::new(false)),
                abort_handle: None,
                last_sync_emit: Instant::now() - Duration::from_secs(10),
            })),
        }
    }

    pub fn status(&self) -> ArtistTaggingStatus {
        self.runtime
            .lock()
            .map(|g| g.status.clone())
            .unwrap_or_default()
    }

    pub fn cancel(&self) -> ArtistTaggingStatus {
        let snap = {
            let mut g = self.runtime.lock().unwrap();
            if g.status.running {
                g.cancel.store(true, Ordering::SeqCst);
                if let Some(handle) = &g.abort_handle {
                    handle.abort();
                }
                g.status.status = "cancelling".into();
            }
            g.status.clone()
        };
        self.emit_progress(&snap);
        snap
    }

    /// 解析当前单画师目标列表与统计（遵循「工具读取此集」测试集设置）。
    pub fn list_targets(&self) -> AppResult<Vec<SingleArtistTarget>> {
        let preferred_ts = self
            .settings
            .value("gallery", "agentTestSetId")
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        let opt_ts = (!preferred_ts.is_empty()).then_some(preferred_ts.as_str());
        self.gallery
            .list_single_artist_targets(opt_ts)
            .map_err(|e| AppError::Invalid(e.to_string()))
    }

    /// 启动后台多并发视觉打标任务（每张图一个独立异步任务，通过 `ReadImage` 工具看图）。
    pub fn start(&self, req: StartTaggingRequest) -> AppResult<ArtistTaggingStatus> {
        {
            let g = self.runtime.lock().unwrap();
            if g.status.running {
                return Err(AppError::Invalid(format!(
                    "已有画师打标任务正在运行中（已完成 {}/{}），请等待完成或先停止。",
                    g.status.done, g.status.total
                )));
            }
        }

        let agent_settings = self.store.get_settings()?;
        let session = req
            .session_id
            .as_deref()
            .and_then(|id| self.store.get_session(id).ok());
        let (provider, model_id, llm_params) =
            resolve_provider_and_model(&self.vault, &agent_settings, session.as_ref(), None)?;

        let mode = match req
            .mode
            .as_deref()
            .unwrap_or("missing")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "all" => "all".to_string(),
            "selected" => "selected".to_string(),
            _ => "missing".to_string(),
        };
        let concurrency = req
            .concurrency
            .unwrap_or(DEFAULT_CONCURRENCY)
            .clamp(1, MAX_CONCURRENCY);

        let all_targets = self.list_targets()?;
        let targets: Vec<SingleArtistTarget> = match mode.as_str() {
            "all" => all_targets,
            "selected" => {
                let wanted: HashSet<String> = req
                    .artists
                    .iter()
                    .map(|a| tag_key(a))
                    .filter(|k| !k.is_empty())
                    .collect();
                if wanted.is_empty() {
                    return Err(AppError::Invalid(
                        "selected 模式需要提供至少一个画师名（artists）".into(),
                    ));
                }
                all_targets
                    .into_iter()
                    .filter(|t| wanted.contains(&t.key))
                    .collect()
            }
            _ => all_targets.into_iter().filter(|t| !t.is_tagged).collect(),
        };

        let job_id = format!("tag-{}", new_id());
        let started_at = now_ms();

        if targets.is_empty() {
            let empty_status = ArtistTaggingStatus {
                job_id,
                status: "done".into(),
                running: false,
                mode,
                concurrency,
                total: 0,
                done: 0,
                succeeded: 0,
                failed: 0,
                in_flight: Vec::new(),
                last_tagged_artist: String::new(),
                last_tags: Vec::new(),
                model: model_id,
                started_at,
                finished_at: Some(started_at),
                errors: Vec::new(),
            };
            if let Ok(mut g) = self.runtime.lock() {
                g.status = empty_status.clone();
                g.abort_handle = None;
            }
            self.emit_progress(&empty_status);
            return Ok(empty_status);
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let (abort_signal, abort_handle) = AbortSignal::new();
        let initial = ArtistTaggingStatus {
            job_id: job_id.clone(),
            status: "running".into(),
            running: true,
            mode,
            concurrency,
            total: targets.len(),
            done: 0,
            succeeded: 0,
            failed: 0,
            in_flight: Vec::new(),
            last_tagged_artist: String::new(),
            last_tags: Vec::new(),
            model: model_id.clone(),
            started_at,
            finished_at: None,
            errors: Vec::new(),
        };
        {
            let mut g = self.runtime.lock().unwrap();
            g.status = initial.clone();
            g.cancel = cancel.clone();
            g.abort_handle = Some(abort_handle);
            g.last_sync_emit = Instant::now() - Duration::from_secs(10);
        }
        self.emit_progress(&initial);

        let custom_instruction = req
            .custom_instruction
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let gallery = self.gallery.clone();
        let query_engine = self.query_engine.clone();
        let read_image_tools = self.read_image_tools.clone();
        let app = self.app.clone();
        let runtime = self.runtime.clone();

        tokio::spawn(async move {
            let sem = Arc::new(Semaphore::new(concurrency));
            let mut handles = Vec::with_capacity(targets.len());

            for target in targets {
                let sem = sem.clone();
                let cancel = cancel.clone();
                let abort_signal = abort_signal.clone();
                let gallery = gallery.clone();
                let query_engine = query_engine.clone();
                let read_image_tools = read_image_tools.clone();
                let provider = provider.clone();
                let model_id = model_id.clone();
                let llm_params = llm_params.clone();
                let custom_instruction = custom_instruction.clone();
                let runtime = runtime.clone();
                let app = app.clone();

                let handle = tokio::spawn(async move {
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(_permit) = sem.acquire_owned().await else {
                        return;
                    };
                    if cancel.load(Ordering::SeqCst) {
                        return;
                    }

                    // 登记为进行中
                    {
                        let snap = {
                            let mut g = runtime.lock().unwrap();
                            g.status.in_flight.push(target.name.clone());
                            g.status.clone()
                        };
                        emit_event(&app, "artist-tagger://progress", &snap);
                    }

                    let result = tag_single_artist_via_read_image(
                        &query_engine,
                        &read_image_tools,
                        &provider,
                        &model_id,
                        &llm_params,
                        &target,
                        custom_instruction.as_deref(),
                        &cancel,
                        &abort_signal,
                    )
                    .await;

                    if cancel.load(Ordering::SeqCst) {
                        let mut g = runtime.lock().unwrap();
                        g.status.in_flight.retain(|n| n != &target.name);
                        return;
                    }

                    let (snap, should_sync) = match result {
                        Ok((tags, note)) => {
                            let save_res = gallery.set_artist_profile(
                                &target.name,
                                tags.clone(),
                                &note,
                                &target.artwork_id,
                            );
                            let mut g = runtime.lock().unwrap();
                            g.status.in_flight.retain(|n| n != &target.name);
                            g.status.done += 1;
                            match save_res {
                                Ok(_) => {
                                    g.status.succeeded += 1;
                                    g.status.last_tagged_artist = target.name.clone();
                                    g.status.last_tags = tags;
                                }
                                Err(e) => {
                                    g.status.failed += 1;
                                    if g.status.errors.len() < MAX_ERROR_LOG {
                                        g.status.errors.push(ArtistTagError {
                                            artist: target.name.clone(),
                                            error: format!("落库失败：{e}"),
                                        });
                                    }
                                }
                            }
                            let sync = g.last_sync_emit.elapsed() >= Duration::from_millis(800);
                            if sync {
                                g.last_sync_emit = Instant::now();
                            }
                            (g.status.clone(), sync)
                        }
                        Err(err_msg) => {
                            let mut g = runtime.lock().unwrap();
                            g.status.in_flight.retain(|n| n != &target.name);
                            g.status.done += 1;
                            g.status.failed += 1;
                            if g.status.errors.len() < MAX_ERROR_LOG {
                                g.status.errors.push(ArtistTagError {
                                    artist: target.name.clone(),
                                    error: err_msg,
                                });
                            }
                            (g.status.clone(), false)
                        }
                    };

                    emit_event(&app, "artist-tagger://progress", &snap);
                    if should_sync {
                        emit_event(
                            &app,
                            "agent://workbench-sync",
                            &json!({ "scope": "gallery" }),
                        );
                    }
                });
                handles.push(handle);
            }

            for h in handles {
                let _ = h.await;
            }

            let final_snap = {
                let mut g = runtime.lock().unwrap();
                let was_cancelled = cancel.load(Ordering::SeqCst);
                g.status.running = false;
                g.status.in_flight.clear();
                g.abort_handle = None;
                g.status.status = if was_cancelled {
                    "cancelled".into()
                } else {
                    "done".into()
                };
                g.status.finished_at = Some(now_ms());
                g.status.clone()
            };
            emit_event(&app, "artist-tagger://progress", &final_snap);
            emit_event(
                &app,
                "agent://workbench-sync",
                &json!({ "scope": "gallery" }),
            );
        });

        Ok(initial)
    }

    fn emit_progress(&self, status: &ArtistTaggingStatus) {
        emit_event(&self.app, "artist-tagger://progress", status);
    }
}

fn emit_event<T: Serialize>(app: &Arc<RwLock<Option<AppHandle>>>, event: &str, payload: &T) {
    if let Ok(g) = app.read() {
        if let Some(handle) = g.as_ref() {
            let _ = handle.emit(event, payload);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn tag_single_artist_via_read_image(
    query_engine: &Arc<dyn QueryEngine>,
    read_image_tools: &Arc<ToolPool>,
    provider: &crate::contexts::agent::types::ModelProvider,
    model_id: &str,
    llm_params: &crate::contexts::agent::types::ModelParamSettings,
    target: &SingleArtistTarget,
    custom_instruction: Option<&str>,
    cancel: &Arc<AtomicBool>,
    abort_signal: &AbortSignal,
) -> Result<(Vec<String>, String), String> {
    if target.artwork_id.trim().is_empty() {
        return Err("缺少作品 ID（artwork_id）".into());
    }

    let mut user_prompt = format!(
        "请先调用 `ReadImage` 工具（参数：{{\"source\": \"gallery\", \"artwork_id\": \"{}\"}}）阅读画师 `{}` 的作品图。\n看完图片后，提炼该画师的画风标签（tags）与自然语言画风描述（note），并严格只输出纯 JSON 对象。",
        target.artwork_id, target.name
    );
    if let Some(extra) = custom_instruction {
        user_prompt.push_str("\n\n用户附加打标要求：\n");
        user_prompt.push_str(extra);
    }

    let mut last_err = String::new();
    for attempt in 0..2 {
        if cancel.load(Ordering::SeqCst) {
            return Err("已取消".into());
        }
        let mut params = parameters::factory().build("auto".into(), "auto".into(), llm_params.clone());
        params.model.max_tokens = Some(1024);

        // 首轮不附带任何图片字节，由模型主动调用 `ReadImage` 工具看图
        let req = router::build_chat_request(
            provider,
            model_id,
            user_prompt.clone(),
            Vec::new(),
            TAGGING_SYSTEM_PROMPT.to_string(),
            Vec::new(),
            params,
        )
        .map_err(|e| e.to_string())?;

        let mut qreq = QueryRequest::new(req, QuerySource::Subagent);
        qreq.max_turns = Some(4);
        qreq.tool_anchor = vec![READ_IMAGE_TOOL_NAME.to_string()];

        let (ctx, _local_abort) = ToolUseContext::builder(
            AgentId::new(),
            PathBuf::new(),
        )
        .query_source(QuerySource::Subagent)
        .permission_mode(PermissionMode::Default)
        .abort_signal(abort_signal.clone())
        .build();

        match query_engine.query(qreq, ctx, read_image_tools.clone()).await {
            Ok(res) => {
                if res.tool_call_count == 0 {
                    last_err = "模型未调用 ReadImage 工具阅读图片".into();
                } else {
                    match parse_tagging_response(res.final_text.as_deref().unwrap_or("")) {
                        Ok(parsed) => return Ok(parsed),
                        Err(e) => {
                            last_err = e;
                        }
                    }
                }
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
        if attempt == 0 && !cancel.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
    }
    Err(last_err)
}

/// 从模型输出中容错解析 `{ "tags": [...], "note": "..." }`。
pub fn parse_tagging_response(raw: &str) -> Result<(Vec<String>, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("模型返回为空".into());
    }

    let candidate = extract_json_object(trimmed).unwrap_or(trimmed);
    if let Ok(val) = serde_json::from_str::<Value>(candidate) {
        if let Some(obj) = val.as_object() {
            let mut raw_tags = Vec::new();
            if let Some(arr) = obj.get("tags").and_then(Value::as_array) {
                for item in arr {
                    if let Some(s) = item.as_str() {
                        raw_tags.push(s.to_string());
                    }
                }
            } else if let Some(s) = obj.get("tags").and_then(Value::as_str) {
                for part in s.split([',', '，', '、', ';', '；', '\n']) {
                    raw_tags.push(part.to_string());
                }
            }
            let tags = normalize_style_tags(raw_tags);
            let note = obj
                .get("note")
                .or_else(|| obj.get("description"))
                .or_else(|| obj.get("summary"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if !tags.is_empty() || !note.is_empty() {
                return Ok((tags, note));
            }
        }
    }

    Err(format!(
        "无法解析模型返回的标签 JSON：{}",
        trimmed.chars().take(120).collect::<String>()
    ))
}

fn extract_json_object(s: &str) -> Option<&str> {
    let start = s.find('{')?;
    let end = s.rfind('}')?;
    if end > start {
        Some(&s[start..=end])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_json_response() {
        let raw = r#"{"tags":["厚涂","人物脸部国风","柔光","厚涂"],"note":"半厚涂质感，人物五官偏国风唯美。"}"#;
        let (tags, note) = parse_tagging_response(raw).unwrap();
        assert_eq!(tags, vec!["厚涂", "人物脸部国风", "柔光"]);
        assert_eq!(note, "半厚涂质感，人物五官偏国风唯美。");
    }

    #[test]
    fn parses_fenced_markdown_json() {
        let raw = "好的，分析如下：\n```json\n{\n  \"tags\": [\"赛璐璐\", \"高饱和\", \"细线条\"],\n  \"note\": \"日系清透赛璐璐风格。\"\n}\n```";
        let (tags, note) = parse_tagging_response(raw).unwrap();
        assert_eq!(tags, vec!["赛璐璐", "高饱和", "细线条"]);
        assert_eq!(note, "日系清透赛璐璐风格。");
    }

    #[test]
    fn rejects_empty_or_invalid() {
        assert!(parse_tagging_response("").is_err());
        assert!(parse_tagging_response("这里没有JSON").is_err());
    }
}
