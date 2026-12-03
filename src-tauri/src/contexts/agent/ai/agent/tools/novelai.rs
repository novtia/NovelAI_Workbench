//! `NovelAI` 工具：直接对接画师串工作台现有的多账号 `GenerationService` 队列。
//! 生成的图片自动进入工作台后台任务与历史记录，同时返回 `wb://` 协议地址在 Agent 气泡内展示。

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

fn strip_prompt_groups(text: &str) -> String {
    static ADJ_RE: OnceLock<Regex> = OnceLock::new();
    static SEP_RE: OnceLock<Regex> = OnceLock::new();
    static GROUP_RE: OnceLock<Regex> = OnceLock::new();
    static DUP_COMMA_RE: OnceLock<Regex> = OnceLock::new();
    static DOT_COMMA_RE: OnceLock<Regex> = OnceLock::new();

    let adj_re = ADJ_RE.get_or_init(|| {
        Regex::new(r"\]\]\s*§+\s*\[\[#|\]\]\s*\n+\s*\[\[#|\]\]\[\[#").expect("valid adj regex")
    });
    let sep_re = SEP_RE.get_or_init(|| Regex::new(r"\s*§+\s*").expect("valid sep regex"));
    let group_re = GROUP_RE.get_or_init(|| {
        Regex::new(r"\[\[#[^|\[\]\r\n]+\|(?s:(.*?))\]\]").expect("valid prompt group regex")
    });
    let dup_comma = DUP_COMMA_RE.get_or_init(|| Regex::new(r",\s*,+").expect("valid comma regex"));
    let dot_comma = DOT_COMMA_RE.get_or_init(|| Regex::new(r"\.\s*,").expect("valid dot regex"));

    let mut out = adj_re.replace_all(text, "]], [[#").into_owned();
    out = sep_re.replace_all(&out, ", ").into_owned();
    loop {
        let next = group_re.replace_all(&out, "$1").into_owned();
        if next == out {
            break;
        }
        out = next;
    }
    out = dup_comma.replace_all(&out, ", ").into_owned();
    dot_comma.replace_all(&out, ".").into_owned()
}

use crate::assets;
use crate::contexts::agent::ai::agent::tools::read_image::prepare_image_bytes;
use crate::contexts::agent::ai::agent::tools::studio_bridge::StudioRpcRegistry;
use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::agent::project_sync::{ProjectSyncChange, ProjectSyncHub};
use crate::contexts::agent::rollback::TurnOpRecorder;
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;
use crate::kernel::bus::Kernel;

pub const TOOL_NAME: &str = "NovelAI";

pub struct NovelAITool {
    spec: ToolSpec,
    generation: Arc<GenerationService>,
    gallery: Arc<GalleryService>,
    kernel: Arc<Kernel>,
    studio_rpc: Arc<StudioRpcRegistry>,
    recorder: Option<TurnOpRecorder>,
    project_sync: Option<Arc<ProjectSyncHub>>,
}

impl NovelAITool {
    pub fn new(
        generation: Arc<GenerationService>,
        gallery: Arc<GalleryService>,
        kernel: Arc<Kernel>,
        studio_rpc: Arc<StudioRpcRegistry>,
        recorder: Option<TurnOpRecorder>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "使用工作台现有的 NovelAI V5 多账号队列生成图片。任务会自动进入工作台后台队列与历史记录，并直接将生成结果图以多模态视觉附件形式返回给模型查看（无需再调用 ReadImage 重复读取刚生成的图）。支持主提示词、负面词、多角色卡（含坐标）、尺寸、步数、引导、采样器、种子，以及可选自动拼接当前「画师串篮子」。【重要】重复 roll 图 / 抽卡 / 仅微调局部参数时，请直接传 `reuse_job_id`（可填上次返回的 `jobId`、图片 `blobHash` 或 `\"latest\"`）复用整套参数，禁止重复输出相同的长 prompt/uc/characters；连抽多张（1-4 张）时优先单次调用并设置 `n_samples`。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "reuse_job_id": {
                            "type": "string",
                            "description": "复用历史生图任务的完整参数（prompt、uc、characters、尺寸、步数、引导、采样器等）。可填上次 NovelAI 返回的 jobId、图片 blobHash（或前 6+ 位前缀）或 \"latest\"（复用最近一次生图）。传入后无需重复提供 prompt/uc/characters，本次显式传入的字段会覆盖原参数；默认自动使用新随机种子（seed=-1）以便 roll 新图。"
                        },
                        "prompt": {
                            "type": "string",
                            "description": "主体正向提示词（未传 reuse_job_id 时必填；固定死 Tag + 单幅英文自然语言画面，或多格漫画仅写纯几何切格布局句；多格严禁在主体写逐格剧情行，且禁含单格差分动作 Tag、台词原文或 Text:）。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "可选全局负向提示词。默认务必省略（自动 100% 原样继承生图室当前全局 UC 与画风+画师串共同锁死画风；修复漫画单图或普通生图严禁传入/删改全局 UC，仅在用户明确要求修改全局 UC 时填写；局部排除请写角色槽 characters[].uc）。"
                        },
                        "prepend_basket": {
                            "type": "boolean",
                            "description": "是否自动把当前「画师串篮子」里的画师拼接到 prompt 前面。默认 false。"
                        },
                        "width": {
                            "type": "integer",
                            "minimum": 64,
                            "maximum": 2048,
                            "description": "图片宽度（64 的倍数，默认 832）。"
                        },
                        "height": {
                            "type": "integer",
                            "minimum": 64,
                            "maximum": 2048,
                            "description": "图片高度（64 的倍数，默认 1216）。"
                        },
                        "steps": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 50,
                            "description": "采样步数（默认沿用工作台设置，通常 28）。"
                        },
                        "scale": {
                            "type": "number",
                            "minimum": 0,
                            "maximum": 30,
                            "description": "CFG 引导强度（默认沿用工作台设置）。"
                        },
                        "sampler": {
                            "type": "string",
                            "description": "采样器（如 k_euler_ancestral、k_euler、k_dpmpp_2m 等）。"
                        },
                        "seed": {
                            "type": "integer",
                            "description": "随机种子；-1 或省略为随机。"
                        },
                        "n_samples": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 4,
                            "description": "生成张数（1-4，默认 1）。"
                        },
                        "characters": {
                            "type": "array",
                            "description": "可选角色独立提示词列表（每槽填差分 Tag + 可选英文文字句；坐标按画面真实物理距离与构图角度摆放：紧贴/到底动作须极近微错 0.03–0.10，分离/抽离才拉开；防重合只需 x 或 y 至少一轴不同，允许同 x 垂直对齐或同 y 水平对齐，严禁为了防重合强行把 x 和 y 都错开；非空时自动启用坐标定位）。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "prompt": {
                                        "type": "string",
                                        "description": "该槽差分 Tag + 可选英文文字句（禁写自然语言动作句或未入画外貌）。"
                                    },
                                    "uc": {
                                        "type": "string",
                                        "description": "角色级负向词（无边框槽或叠加图底图槽追加 border）。"
                                    },
                                    "x": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "y": { "type": "number", "minimum": 0, "maximum": 1 }
                                },
                                "required": ["prompt"]
                            }
                        },
                        "save_to_album_id": {
                            "type": "string",
                            "description": "可选：生图完成后自动归档到指定图库目录或漫画项目章节目录的 ID。"
                        },
                        "save_name": {
                            "type": "string",
                            "description": "可选：配合 save_to_album_id 使用的归档文件名（如 P01_开场.png）。"
                        }
                    },
                    "required": []
                }),
                read_only: false,
                concurrency_safe: true,
            },
            generation,
            gallery,
            kernel,
            studio_rpc,
            recorder,
            project_sync: None,
        }
    }

    pub fn with_project_sync(mut self, sync: Arc<ProjectSyncHub>) -> Self {
        self.project_sync = Some(sync);
        self
    }
}

impl Tool for NovelAITool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn validate(&self, input: &Value) -> AppResult<()> {
        let prompt = input
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let reuse = input
            .get("reuse_job_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if prompt.is_empty() && reuse.is_empty() {
            return Err(AppError::Invalid(
                "NovelAI: `prompt` 与 `reuse_job_id` 不能同时为空".into(),
            ));
        }
        if let Some(n) = input.get("n_samples").and_then(Value::as_i64) {
            if !(1..=4).contains(&n) {
                return Err(AppError::Invalid(
                    "NovelAI: `n_samples` 必须在 1 到 4 之间".into(),
                ));
            }
        }
        Ok(())
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            if let Some(target_album) = invocation
                .input
                .get("save_to_album_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Err(msg) = super::ensure_album_in_bound_project(
                    &self.gallery,
                    invocation.context,
                    target_album,
                ) {
                    return Ok(ToolResult::error(msg));
                }
            }

            let reuse_ref = invocation
                .input
                .get("reuse_job_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let (reused_from_job_id, base_payload): (Option<String>, Option<Value>) =
                if let Some(ref_key) = reuse_ref {
                    match self.generation.resolve_reusable_payload(ref_key) {
                        Ok(Some((resolved_id, base))) => (Some(resolved_id), Some(base)),
                        Ok(None) => {
                            return Ok(ToolResult::error(format!(
                                "未找到可复用的历史生图任务：{ref_key}"
                            )));
                        }
                        Err(e) => {
                            return Ok(ToolResult::error(format!(
                                "读取历史生图参数失败：{e}"
                            )));
                        }
                    }
                } else {
                    (None, None)
                };

            let explicit_prompt = invocation
                .input
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let mut prompt = if let Some(p) = explicit_prompt {
                strip_prompt_groups(p)
            } else {
                base_payload
                    .as_ref()
                    .and_then(|b| b.get("prompt"))
                    .and_then(Value::as_str)
                    .map(|s| strip_prompt_groups(s.trim()))
                    .unwrap_or_default()
            };

            if prompt.trim().is_empty() {
                return Ok(ToolResult::error("NovelAI: 复用或传入的 `prompt` 为空"));
            }

            if invocation
                .input
                .get("prepend_basket")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                if let Ok(artists) = self.gallery.basket() {
                    let tags: Vec<String> = artists
                        .iter()
                        .filter_map(|a| a.get("name").and_then(Value::as_str))
                        .map(|n| format!("artist:{n}"))
                        .collect();
                    if !tags.is_empty() {
                        prompt = format!("{}, {prompt}", tags.join(", "));
                    }
                }
            }

            // 自动读取当前会话归属（或当前激活）的前端生图室实时表单，作为未传入/被关闭参数的默认来源
            let mut rpc_req = json!({ "action": "get" });
            if let (Some(obj), Some(sid)) = (
                rpc_req.as_object_mut(),
                invocation.context.session_id.as_deref(),
            ) {
                obj.insert("sessionId".into(), json!(sid));
            }
            let studio_resp: Option<Value> = self.studio_rpc.call(rpc_req).await.ok();
            let studio_tab_id: Option<String> = studio_resp
                .as_ref()
                .and_then(|resp| resp.get("tabId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let studio_form: Option<Value> = studio_resp
                .as_ref()
                .and_then(|resp| resp.get("form").cloned())
                .filter(|v| v.is_object());

            let cfg = &self.generation.settings;
            let base_str = |key: &str| -> Option<String> {
                base_payload
                    .as_ref()
                    .and_then(|b| b.get(key))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            let base_i64 = |key: &str| -> Option<i64> {
                base_payload
                    .as_ref()
                    .and_then(|b| b.get(key))
                    .and_then(Value::as_i64)
            };
            let base_f64 = |key: &str| -> Option<f64> {
                base_payload
                    .as_ref()
                    .and_then(|b| b.get(key))
                    .and_then(Value::as_f64)
            };
            let studio_str = |key: &str| -> Option<String> {
                studio_form
                    .as_ref()
                    .and_then(|f| f.get(key))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            };
            let studio_i64 = |key: &str| -> Option<i64> {
                studio_form
                    .as_ref()
                    .and_then(|f| f.get(key))
                    .and_then(Value::as_i64)
            };
            let studio_f64 = |key: &str| -> Option<f64> {
                studio_form
                    .as_ref()
                    .and_then(|f| f.get(key))
                    .and_then(Value::as_f64)
            };
            let studio_bool = |key: &str| -> Option<bool> {
                studio_form
                    .as_ref()
                    .and_then(|f| f.get(key))
                    .and_then(Value::as_bool)
            };

            let model = base_str("model")
                .or_else(|| studio_str("model"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "model")
                        .as_str()
                        .unwrap_or("nai-diffusion-5-full")
                        .to_string()
                });
            let effort = base_str("effort")
                .or_else(|| studio_str("effort"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "effort")
                        .as_str()
                        .unwrap_or("high")
                        .to_string()
                });
            let v5_mode = base_str("v5Mode")
                .or_else(|| studio_str("v5Mode"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "v5Mode")
                        .as_str()
                        .unwrap_or("anime")
                        .to_string()
                });
            let quality = base_str("quality")
                .or_else(|| studio_str("quality"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "quality")
                        .as_str()
                        .unwrap_or("gallery")
                        .to_string()
                });
            let sampler = invocation
                .input
                .get("sampler")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .or_else(|| base_str("sampler"))
                .or_else(|| studio_str("sampler"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "sampler")
                        .as_str()
                        .unwrap_or("k_euler_ancestral")
                        .to_string()
                });
            let noise_schedule = base_str("noiseSchedule")
                .or_else(|| studio_str("noiseSchedule"))
                .unwrap_or_else(|| {
                    cfg.value("generation", "noiseSchedule")
                        .as_str()
                        .unwrap_or("karras")
                        .to_string()
                });
            let steps = invocation
                .input
                .get("steps")
                .and_then(Value::as_i64)
                .or_else(|| base_i64("steps"))
                .or_else(|| studio_i64("steps"))
                .unwrap_or_else(|| cfg.value_i64("generation", "steps", 28))
                .clamp(1, 50);
            let scale = invocation
                .input
                .get("scale")
                .and_then(Value::as_f64)
                .or_else(|| base_f64("scale"))
                .or_else(|| studio_f64("scale"))
                .unwrap_or_else(|| cfg.value_f64("generation", "scale", 5.0))
                .clamp(0.0, 30.0);
            let cfg_rescale = base_f64("cfgRescale")
                .or_else(|| studio_f64("cfgRescale"))
                .unwrap_or_else(|| cfg.value_f64("generation", "cfgRescale", 0.0));
            let width = invocation
                .input
                .get("width")
                .and_then(Value::as_i64)
                .or_else(|| base_i64("width"))
                .or_else(|| studio_i64("width"))
                .unwrap_or(832)
                .clamp(64, 2048);
            let height = invocation
                .input
                .get("height")
                .and_then(Value::as_i64)
                .or_else(|| base_i64("height"))
                .or_else(|| studio_i64("height"))
                .unwrap_or(1216)
                .clamp(64, 2048);
            let n_samples = invocation
                .input
                .get("n_samples")
                .and_then(Value::as_i64)
                .or_else(|| studio_i64("nSamples"))
                .unwrap_or(1)
                .clamp(1, 4);
            // 复用时默认随机新种子 (-1)，除非本次显式传入 seed
            let seed = invocation
                .input
                .get("seed")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            let uc = if let Some(u) = invocation.input.get("uc").and_then(Value::as_str) {
                strip_prompt_groups(u)
            } else if let Some(u) = base_payload
                .as_ref()
                .and_then(|b| b.get("uc"))
                .and_then(Value::as_str)
            {
                strip_prompt_groups(u)
            } else if let Some(u) = studio_form
                .as_ref()
                .and_then(|f| f.get("uc"))
                .and_then(Value::as_str)
            {
                strip_prompt_groups(u)
            } else {
                String::new()
            };

            let raw_chars = invocation
                .input
                .get("characters")
                .and_then(Value::as_array)
                .or_else(|| {
                    base_payload
                        .as_ref()
                        .and_then(|b| b.get("characters"))
                        .and_then(Value::as_array)
                });

            let characters: Vec<Value> = raw_chars
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| {
                            let p = strip_prompt_groups(
                                c.get("prompt").and_then(Value::as_str)?.trim(),
                            );
                            if p.trim().is_empty() {
                                return None;
                            }
                            let cuc = strip_prompt_groups(
                                c.get("uc").and_then(Value::as_str).unwrap_or(""),
                            );
                            Some(json!({
                                "prompt": p,
                                "uc": cuc,
                                "x": c.get("x").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0),
                                "y": c.get("y").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0),
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let mut payload = json!({
                "source": "studio",
                "prompt": prompt,
                "uc": uc,
                "characters": characters,
                "model": model,
                "effort": effort,
                "v5Mode": v5_mode,
                "quality": quality,
                "width": width,
                "height": height,
                "sampler": sampler,
                "noiseSchedule": noise_schedule,
                "steps": steps,
                "scale": scale,
                "cfgRescale": cfg_rescale,
                "seed": seed,
                // 单次 NovelAI 请求固定 nSamples=1，多张图拆分为多条独立排队任务，
                // 既确保排队数量与出图数量一致，又遵守单张排队随机节流防封控策略与 Opus 免费额度规则。
                "nSamples": 1,
                "useCoords": !characters.is_empty(),
            });
            if let Some(obj) = payload.as_object_mut() {
                if let Some(v) = studio_str("ucPreset") {
                    obj.insert("ucPreset".into(), json!(v));
                }
                if let Some(v) = studio_bool("smea") {
                    obj.insert("smea".into(), json!(v));
                }
                if let Some(v) = studio_bool("smeaDyn") {
                    obj.insert("smeaDyn".into(), json!(v));
                }
                if let Some(v) = studio_bool("variety") {
                    obj.insert("variety".into(), json!(v));
                }
                if let Some(v) = studio_bool("decrisper") {
                    obj.insert("decrisper".into(), json!(v));
                }
                if let Some(tid) = studio_tab_id.as_deref() {
                    obj.insert("client".into(), json!({ "tabId": tid }));
                }
            }

            let mut job_ids: Vec<String> = Vec::with_capacity(n_samples as usize);
            for i in 0..n_samples {
                let mut single_payload = payload.clone();
                if let Some(obj) = single_payload.as_object_mut() {
                    obj.insert("nSamples".into(), json!(1));
                    let single_seed = if seed >= 0 { seed.saturating_add(i) } else { -1 };
                    obj.insert("seed".into(), json!(single_seed));
                }
                match self.generation.enqueue(&single_payload) {
                    Ok(j) => {
                        let jid = j["id"].as_str().unwrap_or("").to_string();
                        if jid.is_empty() {
                            for prev in &job_ids {
                                let _ = self.generation.cancel(prev);
                            }
                            return Ok(ToolResult::error("生图任务缺少 job_id"));
                        }
                        job_ids.push(jid);
                    }
                    Err(e) => {
                        for prev in &job_ids {
                            let _ = self.generation.cancel(prev);
                        }
                        return Ok(ToolResult::error(format!("提交生图任务失败：{e}")));
                    }
                }
            }
            let primary_job_id = job_ids[0].clone();

            // 轮询等待全部拆分任务结束，同时响应用户中止信号
            let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
            loop {
                let mut all_terminal = true;
                let mut items: Vec<Value> = Vec::new();
                let mut errors: Vec<String> = Vec::new();
                let mut cancelled_count = 0usize;

                for jid in &job_ids {
                    let current = match self.generation.get_job(jid) {
                        Ok(Some(j)) => j,
                        Ok(None) => {
                            errors.push(format!("生图任务 {jid} 已被移除"));
                            continue;
                        }
                        Err(e) => {
                            errors.push(format!("查询任务 {jid} 失败：{e}"));
                            continue;
                        }
                    };
                    match current["status"].as_str().unwrap_or("") {
                        "done" | "completed" => {
                            if let Some(arr) = current["items"].as_array() {
                                items.extend(arr.iter().cloned());
                            }
                        }
                        "failed" | "error" => {
                            let err = current["error"]
                                .as_str()
                                .unwrap_or("NovelAI 生图失败")
                                .to_string();
                            errors.push(err);
                        }
                        "cancelled" | "canceled" => {
                            cancelled_count += 1;
                        }
                        _ => {
                            all_terminal = false;
                        }
                    }
                }

                if all_terminal {
                    if items.is_empty() {
                        if let Some(first_err) = errors.first() {
                            return Ok(ToolResult::error(first_err.clone()));
                        }
                        if cancelled_count > 0 {
                            return Ok(ToolResult::error("生图任务已取消"));
                        }
                        return Ok(ToolResult::error("NovelAI 未返回生图结果"));
                    }

                    let mut images: Vec<Value> = Vec::new();
                    let mut atts = Vec::new();
                    for it in &items {
                        let Some(hash) = it["blobHash"].as_str() else {
                            continue;
                        };
                        images.push(json!({
                            "blobHash": hash,
                            "url": format!("{}/blobs/{hash}", assets::base()),
                            "width": it["width"],
                            "height": it["height"],
                        }));
                        if let Some(p) = self.kernel.blobs.find(hash) {
                            if let Ok(raw) = std::fs::read(&p) {
                                if let Ok((att, _, _)) = prepare_image_bytes(&raw) {
                                    atts.push(att);
                                }
                            }
                        }
                    }
                    let mut out_payload = json!({
                        "jobId": primary_job_id,
                        "jobIds": job_ids,
                        "status": "done",
                        "images": images,
                        "attachedToVision": !atts.is_empty(),
                        "model": model,
                        "width": width,
                        "height": height,
                    });
                    if !errors.is_empty() {
                        out_payload["partialErrors"] = json!(errors);
                    }
                    if let Some(target_album) = invocation
                        .input
                        .get("save_to_album_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let base_name = invocation
                            .input
                            .get("save_name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let mut saved_ids = Vec::new();
                        let mut save_warnings = Vec::new();
                        for (idx, it) in items.iter().enumerate() {
                            let Some(hash) = it["blobHash"].as_str() else {
                                continue;
                            };
                            let fname = base_name.map(|n| {
                                if items.len() > 1 {
                                    format!("{}_{}", n.trim_end_matches(".png"), idx + 1)
                                } else {
                                    n.to_string()
                                }
                            });
                            match self.gallery.import_existing_blob(
                                target_album,
                                hash,
                                fname.as_deref(),
                                None,
                            ) {
                                Ok(saved) => {
                                    if let Some(id) = saved["id"].as_str() {
                                        saved_ids.push(id.to_string());
                                        let label_name = saved["name"].as_str().unwrap_or("生图");
                                        if let Some(sync) = &self.project_sync {
                                            sync.emit_agent_change(ProjectSyncChange {
                                                kind: "artwork",
                                                op: "archive",
                                                album_id: Some(target_album.to_string()),
                                                artwork_id: Some(id.to_string()),
                                                summary: format!("生图并归档「{label_name}」"),
                                                ..Default::default()
                                            });
                                        }
                                        if let Some(rec) = &self.recorder {
                                            rec.record_ctx(
                                                invocation.context,
                                                TOOL_NAME,
                                                "artwork_create",
                                                format!("生图并归档「{label_name}」"),
                                                None,
                                                Some(&json!({
                                                    "artworkId": id,
                                                    "albumId": target_album,
                                                    "blobHash": hash,
                                                    "name": label_name,
                                                })),
                                            );
                                        }
                                    }
                                }
                                Err(e) => save_warnings.push(e.to_string()),
                            }
                        }
                        out_payload["savedAlbumId"] = json!(target_album);
                        out_payload["savedArtworkIds"] = json!(saved_ids);
                        if let Some(first) = saved_ids.first() {
                            out_payload["savedArtworkId"] = json!(first);
                        }
                        if !save_warnings.is_empty() {
                            out_payload["saveWarning"] = json!(save_warnings.join("; "));
                        }
                    }
                    if let Some(src_id) = &reused_from_job_id {
                        out_payload["reusedFromJobId"] = json!(src_id);
                    }
                    let mut res = if atts.is_empty() {
                        ToolResult::ok(out_payload)
                    } else {
                        ToolResult::ok_with_images(out_payload, atts)
                    };
                    res.metadata = Some(json!({
                        "kind": "novelai",
                        "jobId": primary_job_id,
                        "jobIds": job_ids,
                        "count": images.len(),
                    }));
                    return Ok(res);
                }

                if tokio::time::Instant::now() >= deadline {
                    for jid in &job_ids {
                        let _ = self.generation.cancel(jid);
                    }
                    return Ok(ToolResult::error("等待 NovelAI 生图超时"));
                }

                tokio::select! {
                    _ = invocation.context.abort.wait_aborted() => {
                        for jid in &job_ids {
                            let _ = self.generation.cancel(jid);
                        }
                        return Ok(ToolResult::error("生图已中止"));
                    }
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }
        })
    }
}
