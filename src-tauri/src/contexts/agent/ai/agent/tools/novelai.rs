//! `NovelAI` 工具：直接对接画师串工作台现有的多账号 `GenerationService` 队列。
//! 生成的图片自动进入工作台后台任务与历史记录，同时返回 `wb://` 协议地址在 Agent 气泡内展示。

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::assets;
use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::{AppError, AppResult};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;

pub const TOOL_NAME: &str = "NovelAI";

pub struct NovelAITool {
    spec: ToolSpec,
    generation: Arc<GenerationService>,
    gallery: Arc<GalleryService>,
}

impl NovelAITool {
    pub fn new(generation: Arc<GenerationService>, gallery: Arc<GalleryService>) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "使用工作台现有的 NovelAI V5 多账号队列生成图片。任务会自动进入工作台后台队列与历史记录，并返回生成结果图（可直接预览）。支持主提示词、负面词、多角色卡（含坐标）、尺寸、步数、引导、采样器、种子，以及可选自动拼接当前「画师串篮子」。".into(),
                schema: json!({
                    "type": "object",
                    "properties": {
                        "prompt": {
                            "type": "string",
                            "description": "主体正向提示词（Danbooru 标签 + 简短自然语言）。"
                        },
                        "uc": {
                            "type": "string",
                            "description": "负向提示词（留空则沿用工作台默认负向预设）。"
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
                            "description": "可选角色独立提示词列表。",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "prompt": { "type": "string" },
                                    "uc": { "type": "string" },
                                    "x": { "type": "number", "minimum": 0, "maximum": 1 },
                                    "y": { "type": "number", "minimum": 0, "maximum": 1 }
                                },
                                "required": ["prompt"]
                            }
                        }
                    },
                    "required": ["prompt"]
                }),
                read_only: false,
                concurrency_safe: false,
            },
            generation,
            gallery,
        }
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
        if prompt.is_empty() {
            return Err(AppError::Invalid("NovelAI: `prompt` 不能为空".into()));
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
            let mut prompt = invocation
                .input
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();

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

            let cfg = &self.generation.settings;
            let model = cfg
                .value("generation", "model")
                .as_str()
                .unwrap_or("nai-diffusion-5-full")
                .to_string();
            let effort = cfg
                .value("generation", "effort")
                .as_str()
                .unwrap_or("high")
                .to_string();
            let v5_mode = cfg
                .value("generation", "v5Mode")
                .as_str()
                .unwrap_or("anime")
                .to_string();
            let quality = cfg
                .value("generation", "quality")
                .as_str()
                .unwrap_or("gallery")
                .to_string();
            let sampler = invocation
                .input
                .get("sampler")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    cfg.value("generation", "sampler")
                        .as_str()
                        .unwrap_or("k_euler_ancestral")
                        .to_string()
                });
            let noise_schedule = cfg
                .value("generation", "noiseSchedule")
                .as_str()
                .unwrap_or("karras")
                .to_string();
            let steps = invocation
                .input
                .get("steps")
                .and_then(Value::as_i64)
                .unwrap_or_else(|| cfg.value_i64("generation", "steps", 28))
                .clamp(1, 50);
            let scale = invocation
                .input
                .get("scale")
                .and_then(Value::as_f64)
                .unwrap_or_else(|| cfg.value_f64("generation", "scale", 5.0))
                .clamp(0.0, 30.0);
            let cfg_rescale = cfg.value_f64("generation", "cfgRescale", 0.0);
            let width = invocation
                .input
                .get("width")
                .and_then(Value::as_i64)
                .unwrap_or(832)
                .clamp(64, 2048);
            let height = invocation
                .input
                .get("height")
                .and_then(Value::as_i64)
                .unwrap_or(1216)
                .clamp(64, 2048);
            let n_samples = invocation
                .input
                .get("n_samples")
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, 4);
            let seed = invocation
                .input
                .get("seed")
                .and_then(Value::as_i64)
                .unwrap_or(-1);
            let uc = invocation
                .input
                .get("uc")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();

            let characters: Vec<Value> = invocation
                .input
                .get("characters")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|c| {
                            let p = c.get("prompt").and_then(Value::as_str)?.trim();
                            if p.is_empty() {
                                return None;
                            }
                            Some(json!({
                                "prompt": p,
                                "uc": c.get("uc").and_then(Value::as_str).unwrap_or(""),
                                "x": c.get("x").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0),
                                "y": c.get("y").and_then(Value::as_f64).unwrap_or(0.5).clamp(0.0, 1.0),
                            }))
                        })
                        .collect()
                })
                .unwrap_or_default();

            let payload = json!({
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
                "nSamples": n_samples,
                "useCoords": !characters.is_empty(),
            });

            let job = match self.generation.enqueue(&payload) {
                Ok(j) => j,
                Err(e) => return Ok(ToolResult::error(format!("提交生图任务失败：{e}"))),
            };
            let job_id = job["id"].as_str().unwrap_or("").to_string();
            if job_id.is_empty() {
                return Ok(ToolResult::error("生图任务缺少 job_id"));
            }

            // 轮询等待任务结束，同时响应用户中止信号
            let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
            loop {
                let current = match self.generation.get_job(&job_id) {
                    Ok(Some(j)) => j,
                    Ok(None) => return Ok(ToolResult::error("生图任务已被移除")),
                    Err(e) => return Ok(ToolResult::error(format!("查询任务失败：{e}"))),
                };
                let status = current["status"].as_str().unwrap_or("");
                match status {
                    "done" | "completed" => {
                        let items = current["items"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        let images: Vec<Value> = items
                            .iter()
                            .filter_map(|it| {
                                let hash = it["blobHash"].as_str()?;
                                Some(json!({
                                    "blobHash": hash,
                                    "url": format!("{}/blobs/{hash}", assets::base()),
                                    "width": it["width"],
                                    "height": it["height"],
                                }))
                            })
                            .collect();
                        let mut res = ToolResult::ok(json!({
                            "jobId": job_id,
                            "status": "done",
                            "images": images,
                            "model": model,
                            "width": width,
                            "height": height,
                            "steps": steps,
                            "sampler": sampler,
                            "scale": scale,
                            "prompt": prompt,
                        }));
                        res.metadata = Some(json!({
                            "kind": "novelai",
                            "jobId": job_id,
                            "count": images.len(),
                        }));
                        return Ok(res);
                    }
                    "failed" | "error" => {
                        let err = current["error"]
                            .as_str()
                            .unwrap_or("NovelAI 生图失败");
                        return Ok(ToolResult::error(err));
                    }
                    "cancelled" | "canceled" => {
                        return Ok(ToolResult::error("生图任务已取消"));
                    }
                    _ => {}
                }

                if tokio::time::Instant::now() >= deadline {
                    let _ = self.generation.cancel(&job_id);
                    return Ok(ToolResult::error("等待 NovelAI 生图超时"));
                }

                tokio::select! {
                    _ = invocation.context.abort.wait_aborted() => {
                        let _ = self.generation.cancel(&job_id);
                        return Ok(ToolResult::error("生图已中止"));
                    }
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }
        })
    }
}
