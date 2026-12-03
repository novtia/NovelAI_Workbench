//! `ComicTypeset` 工具：本地 ONNX 漫画气泡检测 + 一键洗白乱码 + 中文自适应嵌字排版。
//!
//! 典型工作流（供 Agent 调用）：
//! 1. `action: "detect"`：运行本地 RT-DETR-v2 模型检测气泡，返回带 `#1, #2, ...` 红框编号的标注图与坐标列表；
//! 2. `action: "typeset"`：按 `bubble_id`（或自定义 `bbox`）自动洗白气泡内乱码并填入中文台词（支持日漫竖排 / 横排），
//!    生成的新图存入工作台 Blob 并直接返回视觉附件供 Agent 验收；
//! 3. `action: "clean"`：仅一键洗白指定或全部气泡。

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::{DynamicImage, ImageFormat};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::assets;
use crate::contexts::agent::ai::agent::core::context::ToolUseContext;
use crate::contexts::agent::ai::agent::tools::read_image::prepare_image_bytes;
use crate::contexts::agent::ai::agent::tools::{
    Tool, ToolFuture, ToolInvocation, ToolResult, ToolSpec,
};
use crate::contexts::agent::error::AppResult;
use crate::contexts::agent::project_sync::{ProjectSyncChange, ProjectSyncHub};
use crate::contexts::agent::rollback::TurnOpRecorder;
use crate::contexts::comic::bubble_draw::{
    draw_bubble_and_typeset, draw_coord_grid, BubbleStyle, DrawBubbleSpec,
};
use crate::contexts::comic::cleaner::clean_bubble;
use crate::contexts::comic::detector::{detect_bubbles, draw_annotated_preview, ensure_model};
use crate::contexts::comic::typesetter::{
    load_font_by_choice, normalize_comic_text, render_typeset_item,
};
use crate::contexts::comic::{BubbleBox, TextDirection, TypesetSpec};
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;
use crate::contexts::settings::application::SettingsService;
use crate::kernel::bus::Kernel;
use crate::util::to_client;

pub const TOOL_NAME: &str = "ComicTypeset";

/// 可持久化、可二次编辑的单条矢量漫画气泡规格（前后端与工具共用）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditableBubbleItem {
    #[serde(alias = "x")]
    pub x: f32,
    #[serde(alias = "y")]
    pub y: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    #[serde(default, alias = "tail_x", skip_serializing_if = "Option::is_none")]
    pub tail_x: Option<f32>,
    #[serde(default, alias = "tail_y", skip_serializing_if = "Option::is_none")]
    pub tail_y: Option<f32>,
    #[serde(default = "default_bubble_style")]
    pub style: String,
    pub text: String,
    #[serde(default = "default_bubble_direction")]
    pub direction: String,
    #[serde(default = "default_fill_color", alias = "fill_color")]
    pub fill_color: String,
    #[serde(default = "default_border_color", alias = "border_color")]
    pub border_color: String,
    #[serde(default, alias = "color", alias = "text_color", skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
    #[serde(default, alias = "font_size", skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<bool>,
    #[serde(default, alias = "exact_size", skip_serializing_if = "Option::is_none")]
    pub exact_size: Option<bool>,
}

fn default_bubble_style() -> String {
    "speech".into()
}
fn default_bubble_direction() -> String {
    "auto".into()
}
fn default_fill_color() -> String {
    "#ffffff".into()
}
fn default_border_color() -> String {
    "#141414".into()
}

/// 共用矢量气泡绘制与嵌字内核（供 `ComicTypesetTool` 与前端二次编辑命令 `comic_render_bubbles` 共同调用）。
pub fn render_comic_bubbles_png(
    src_bytes: &[u8],
    bubbles: &[EditableBubbleItem],
    font_choice: &str,
    default_dir: &str,
    default_stroke: bool,
    data_dir: &Path,
) -> Result<(Vec<u8>, u32, u32, Vec<Value>), String> {
    let img = image::load_from_memory(src_bytes).map_err(|e| format!("无法解码底图：{e}"))?;
    let font = load_font_by_choice(data_dir, font_choice)?;
    let mut rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut drawn_info = Vec::new();

    for item in bubbles {
        let text = normalize_comic_text(item.text.trim());
        if text.is_empty() {
            continue;
        }
        let style = match item.style.trim().to_ascii_lowercase().as_str() {
            "monologue" | "thought" => BubbleStyle::Monologue,
            "shout" => BubbleStyle::Shout,
            "flash" => BubbleStyle::Flash,
            "narration" => BubbleStyle::Narration,
            _ => BubbleStyle::Speech,
        };
        let direction = match item.direction.trim().to_ascii_lowercase().as_str() {
            "vertical" => TextDirection::Vertical,
            "horizontal" => TextDirection::Horizontal,
            _ => match default_dir {
                "horizontal" => TextDirection::Horizontal,
                "vertical" => TextDirection::Vertical,
                _ => {
                    if style == BubbleStyle::Narration {
                        TextDirection::Horizontal
                    } else {
                        TextDirection::Vertical
                    }
                }
            },
        };
        let tail = match (item.tail_x, item.tail_y) {
            (Some(tx), Some(ty)) if style != BubbleStyle::Narration => Some((tx, ty)),
            _ => None,
        };
        let spec = DrawBubbleSpec {
            cx: item.x,
            cy: item.y,
            width: item.width,
            height: item.height,
            tail,
            style,
            text,
            direction,
            fill_color: parse_hex_color(&item.fill_color).unwrap_or([255, 255, 255]),
            border_color: parse_hex_color(&item.border_color).unwrap_or([20, 20, 20]),
            text_color: item
                .text_color
                .as_deref()
                .and_then(parse_hex_color),
            font_size: item.font_size,
            stroke: item.stroke.unwrap_or(default_stroke),
            exact_size: item.exact_size.unwrap_or(false),
        };
        drawn_info.push(
            serde_json::to_value(draw_bubble_and_typeset(&mut rgba, &font, &spec))
                .unwrap_or_default(),
        );
    }

    let out_png = copy_png_text_chunks(src_bytes, &encode_rgba_png(&rgba));
    Ok((out_png, w, h, drawn_info))
}

pub struct ComicTypesetTool {
    spec: ToolSpec,
    generation: Arc<GenerationService>,
    gallery: Arc<GalleryService>,
    settings: Arc<SettingsService>,
    kernel: Arc<Kernel>,
    data_dir: PathBuf,
    recorder: Option<TurnOpRecorder>,
    project_sync: Option<Arc<ProjectSyncHub>>,
}

impl ComicTypesetTool {
    pub fn new(
        generation: Arc<GenerationService>,
        gallery: Arc<GalleryService>,
        settings: Arc<SettingsService>,
        kernel: Arc<Kernel>,
        data_dir: PathBuf,
        recorder: Option<TurnOpRecorder>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "本地漫画对话框检测、一键洗白乱码、矢量绘制漫画气泡与中文嵌字排版工具（Rust + ONNX Runtime）。\
                    支持两种模式：\
                    1) 已有气泡洗白嵌字：先 action=\"detect\" 获取带 #1/#2/... 编号的标注图，再 action=\"typeset\" 按 bubble_id 洗白并填入中文台词；\
                    2) 无字纯画面直接画气泡嵌字：先 action=\"grid\" 获取带 0.1~0.9 坐标网格的预览图定位空白处，再 action=\"draw_bubbles\" 直接绘制矢量漫画气泡（对话/思考云/喊叫尖刺/旁白框，支持尾巴指向说话人）并填入中文台词。\
                    成图自动保留原图元数据、存入工作台并返回 wb:// 地址与视觉附件。"
                    .into(),
                schema: json!({
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["detect", "clean", "typeset", "grid", "draw_bubbles"],
                            "description": "detect=检测已有气泡并返回编号标注图；clean=仅洗白已有气泡；typeset=洗白已有气泡并填字；grid=叠加 0.1~0.9 坐标网格辅助定位；draw_bubbles=在无字纯画面上直接绘制漫画气泡并填入中文台词。"
                        },
                        "blob_hash": {
                            "type": "string",
                            "description": "图片来源：64 位 SHA-256 哈希，或工作台图片地址（wb://...、/api/blobs/...，可直接填 NovelAI 工具返回的 blobHash 或 url）。"
                        },
                        "artwork_id": {
                            "type": "string",
                            "description": "图片来源：本地图库作品 ID。"
                        },
                        "path": {
                            "type": "string",
                            "description": "图片来源：本机图片文件路径。"
                        },
                        "save_to_album_id": {
                            "type": "string",
                            "description": "可选：嵌字/洗白成图完成后自动归档到指定漫画项目章节目录的 ID。"
                        },
                        "save_name": {
                            "type": "string",
                            "description": "可选：配合 save_to_album_id 使用的归档文件名（如 P01_嵌字.png）。"
                        },
                        "threshold": {
                            "type": "number",
                            "minimum": 0.1,
                            "maximum": 0.95,
                            "description": "气泡检测置信度阈值，默认 0.35。"
                        },
                        "include_free_text": {
                            "type": "boolean",
                            "description": "detect 时是否包含气泡外的散落文字（text_free），默认 false。"
                        },
                        "bubble_ids": {
                            "type": "array",
                            "items": { "type": "integer", "minimum": 1 },
                            "description": "clean 模式下指定要洗白的气泡编号列表；留空则洗白所有检测到的气泡。"
                        },
                        "clean_other_bubbles": {
                            "type": "boolean",
                            "description": "typeset 模式下是否顺带洗白未出现在 items 中的其他检测气泡，默认 false。"
                        },
                        "items": {
                            "type": "array",
                            "description": "typeset 模式的嵌字清单：每项指定 bubble_id（或手动 bbox）和要填入的中文 text。",
                            "items": {
                                "type": "object",
                                "required": ["text"],
                                "properties": {
                                    "bubble_id": {
                                        "type": "integer",
                                        "minimum": 1,
                                        "description": "来自 detect 返回的气泡编号（#1, #2, ...）。"
                                    },
                                    "bbox": {
                                        "type": "array",
                                        "items": { "type": "integer" },
                                        "minItems": 4,
                                        "maxItems": 4,
                                        "description": "可选手动像素框 [x1, y1, x2, y2]（未填 bubble_id 时使用）。"
                                    },
                                    "text": {
                                        "type": "string",
                                        "description": "要填入气泡的中文台词（可用 \\n 手动换行/分列）。"
                                    },
                                    "direction": {
                                        "type": "string",
                                        "enum": ["vertical", "horizontal"],
                                        "description": "排版方向：vertical=日漫竖排，horizontal=横排；省略则按气泡长宽比自动选择。"
                                    },
                                    "clean": {
                                        "type": "boolean",
                                        "description": "嵌字前是否先洗白该气泡，默认 true。"
                                    },
                                    "font_size": {
                                        "type": "number",
                                        "minimum": 10,
                                        "maximum": 96,
                                        "description": "可选固定字号（px）；省略则自动计算最佳饱满字号。"
                                    },
                                    "color": {
                                        "type": "string",
                                        "description": "可选文字颜色（如 \"#111111\" 或 \"#ffffff\"）；省略则按气泡明暗自动选黑字或白字。"
                                    },
                                    "stroke": {
                                        "type": "boolean",
                                        "description": "是否绘制反色文字描边，默认 false。"
                                    }
                                }
                            }
                        },
                        "bubbles": {
                            "type": "array",
                            "description": "draw_bubbles 模式的绘制清单：直接在画面指定归一化坐标绘制漫画气泡并填入中文台词。",
                            "items": {
                                "type": "object",
                                "required": ["x", "y", "text"],
                                "properties": {
                                    "x": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "气泡中心 X 归一化坐标（0=最左，1=最右）。"
                                    },
                                    "y": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "气泡中心 Y 归一化坐标（0=最顶，1=最底）。"
                                    },
                                    "width": {
                                        "type": "number",
                                        "minimum": 0.05,
                                        "maximum": 0.85,
                                        "description": "可选气泡最大归一化宽度上限；默认请省略，引擎会自动以全页统一漫画字号紧贴文字生成饱满气泡。"
                                    },
                                    "height": {
                                        "type": "number",
                                        "minimum": 0.05,
                                        "maximum": 0.85,
                                        "description": "可选气泡最大归一化高度上限；默认请省略，引擎会自动紧贴文字生成饱满气泡。"
                                    },
                                    "tail_x": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "可选气泡尾巴指向的说话人 X 坐标（speech/thought 生效）。"
                                    },
                                    "tail_y": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "可选气泡尾巴指向的说话人 Y 坐标（speech/thought 生效）。"
                                    },
                                    "style": {
                                        "type": "string",
                                        "enum": ["speech", "shout", "flash", "monologue", "narration"],
                                        "description": "气泡样式：speech=手绘超椭圆对话气泡（默认），shout=日漫内凹弧线爆炸喊叫泡，flash=日漫海胆闪光集中线（高潮/震惊大喊），monologue=日漫柔雾羽化内心独白/思考泡（无硬边，所有内心戏统一使用此样式），narration=黑边旁白方框。"
                                    },
                                    "text": {
                                        "type": "string",
                                        "description": "要填入气泡的中文台词（可用 \\n 手动换行/分列）。"
                                    },
                                    "direction": {
                                        "type": "string",
                                        "enum": ["vertical", "horizontal"],
                                        "description": "排版方向：vertical=日漫竖排，horizontal=横排；省略则遵循设置或默认竖排。"
                                    },
                                    "fill_color": {
                                        "type": "string",
                                        "description": "可选气泡填充色（如 \"#ffffff\" 或 \"#fff0f5\"），默认 \"#ffffff\"。"
                                    },
                                    "border_color": {
                                        "type": "string",
                                        "description": "可选气泡边框色（如 \"#141414\" 或 \"#b91c1c\"），默认 \"#141414\"。"
                                    },
                                    "color": {
                                        "type": "string",
                                        "description": "可选文字颜色；省略则按气泡底色自动选黑字或白字。"
                                    },
                                    "font_size": {
                                        "type": "number",
                                        "minimum": 10,
                                        "maximum": 96,
                                        "description": "可选字号（px）；默认请省略，引擎会按图幅自动采用全页统一的清晰漫画字号并自动贴合气泡，仅在需要特大/特小情绪字时填写。"
                                    },
                                    "stroke": {
                                        "type": "boolean",
                                        "description": "是否绘制反色文字描边。"
                                    }
                                }
                            }
                        }
                    }
                }),
                read_only: false,
                concurrency_safe: false,
            },
            generation,
            gallery,
            settings,
            kernel,
            data_dir,
            recorder,
            project_sync: None,
        }
    }

    pub fn with_project_sync(mut self, sync: Arc<ProjectSyncHub>) -> Self {
        self.project_sync = Some(sync);
        self
    }

    fn load_source_bytes(&self, input: &Value) -> Result<(Vec<u8>, Option<String>), String> {
        if let Some(raw_ref) = input
            .get("blob_hash")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if raw_ref.eq_ignore_ascii_case("latest") || raw_ref.eq_ignore_ascii_case("last") {
                if let Ok(conn) = self.kernel.store.connect() {
                    if let Ok(items_raw) = conn.query_row(
                        "SELECT items_json FROM projections_jobs
                         WHERE status='done' AND items_json IS NOT NULL AND items_json != '[]'
                         ORDER BY created_at DESC, id DESC LIMIT 1",
                        [],
                        |r| r.get::<_, String>(0),
                    ) {
                        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&items_raw) {
                            if let Some(hash) = arr
                                .last()
                                .and_then(|it| it.get("blobHash"))
                                .and_then(Value::as_str)
                            {
                                if let Some(bytes) = self.kernel.blobs.get(hash) {
                                    if !bytes.is_empty() {
                                        return Ok((bytes, Some(hash.to_string())));
                                    }
                                }
                            }
                        }
                    }
                }
                return Err("找不到最近一张生图室成图，请提供具体的 blob_hash".into());
            }
            if let Some(hash) = extract_sha256(raw_ref) {
                if let Some(bytes) = self.kernel.blobs.get(&hash) {
                    if !bytes.is_empty() {
                        return Ok((bytes, Some(hash)));
                    }
                }
            }
            return Err(format!("找不到工作台图片 Blob：{raw_ref}"));
        }
        if let Some(artwork_id) = input
            .get("artwork_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let item = self
                .gallery
                .get_item(artwork_id, false)
                .map_err(|e| e.message)?
                .ok_or_else(|| format!("找不到图库作品：{artwork_id}"))?;
            let hash = item["blobHash"]
                .as_str()
                .or_else(|| item["hash"].as_str())
                .unwrap_or("");
            if let Some(bytes) = self.kernel.blobs.get(hash) {
                if !bytes.is_empty() {
                    let src_hash = (!hash.is_empty()).then(|| hash.to_string());
                    return Ok((bytes, src_hash));
                }
            }
            return Err(format!("图库作品 {artwork_id} 原图不存在"));
        }
        if let Some(path_str) = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let bytes = std::fs::read(path_str).map_err(|e| format!("读取本地图片失败：{e}"))?;
            return Ok((bytes, None));
        }
        Err("请提供图片来源（blob_hash、artwork_id 或 path）".into())
    }

    fn proxy_config(&self) -> (Option<String>, bool) {
        let mode = self.settings.value("network", "proxyMode");
        match mode.as_str().unwrap_or("system") {
            "none" => (None, true),
            "custom" => {
                let url = self
                    .settings
                    .value("network", "proxyUrl")
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                (url, false)
            }
            _ => (None, false),
        }
    }
}

impl Tool for ComicTypesetTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let input = invocation.input;
            let action = input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if !matches!(
                action.as_str(),
                "detect" | "clean" | "typeset" | "grid" | "draw_bubbles"
            ) {
                return Ok(ToolResult::error(
                    "action 必须是 \"detect\"、\"clean\"、\"typeset\"、\"grid\" 或 \"draw_bubbles\"",
                ));
            }

            if let Some(target_album) = input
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

            let (raw_bytes, source_hash) = match self.load_source_bytes(&input) {
                Ok(v) => v,
                Err(e) => return Ok(ToolResult::error(e)),
            };
            let img = match image::load_from_memory(&raw_bytes) {
                Ok(i) => i,
                Err(e) => return Ok(ToolResult::error(format!("无法解码图片：{e}"))),
            };
            let cfg_model = self
                .settings
                .value("comic", "model")
                .as_str()
                .unwrap_or("int8")
                .to_string();
            let cfg_auto_download = self.settings.value_bool("comic", "autoDownload", true);
            let cfg_threshold = self.settings.value_f64("comic", "threshold", 0.35);
            let cfg_include_free = self.settings.value_bool("comic", "includeFreeText", false);
            let cfg_default_dir = self
                .settings
                .value("comic", "defaultDirection")
                .as_str()
                .unwrap_or("auto")
                .to_string();
            let cfg_font = self
                .settings
                .value("comic", "font")
                .as_str()
                .unwrap_or("")
                .to_string();
            let cfg_default_stroke = self.settings.value_bool("comic", "defaultStroke", false);
            let cfg_clean_other = self
                .settings
                .value_bool("comic", "cleanOtherBubbles", false);

            let threshold = input
                .get("threshold")
                .and_then(Value::as_f64)
                .unwrap_or(cfg_threshold)
                .clamp(0.1, 0.95) as f32;
            let include_free_text = input
                .get("include_free_text")
                .and_then(Value::as_bool)
                .unwrap_or(cfg_include_free);

            let items_arr = input
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let clean_other = input
                .get("clean_other_bubbles")
                .and_then(Value::as_bool)
                .unwrap_or(cfg_clean_other);

            let need_detect = action == "detect"
                || action == "clean"
                || (action == "typeset"
                    && (clean_other || items_arr.iter().any(|it| it.get("bubble_id").is_some())));

            let detected: Vec<BubbleBox> = if need_detect {
                let (proxy_url, no_proxy) = self.proxy_config();
                let model_file = match ensure_model(
                    &self.data_dir,
                    &cfg_model,
                    cfg_auto_download,
                    proxy_url.as_deref(),
                    no_proxy,
                )
                .await
                {
                    Ok(p) => p,
                    Err(e) => return Ok(ToolResult::error(e)),
                };
                let img_clone = img.clone();
                match tokio::task::spawn_blocking(move || {
                    detect_bubbles(&model_file, &img_clone, threshold, include_free_text)
                })
                .await
                {
                    Ok(Ok(list)) => list,
                    Ok(Err(e)) => return Ok(ToolResult::error(e)),
                    Err(e) => return Ok(ToolResult::error(format!("气泡检测任务异常：{e}"))),
                }
            } else {
                Vec::new()
            };

            match action.as_str() {
                "detect" => {
                    let preview_rgba = draw_annotated_preview(&img, &detected);
                    let preview_png = encode_rgba_png(&preview_rgba);
                    let mut attachments = Vec::new();
                    if let Ok((att, _, _)) = prepare_image_bytes(&preview_png) {
                        attachments.push(att);
                    }
                    let summary = json!({
                        "action": "detect",
                        "image_width": img.width(),
                        "image_height": img.height(),
                        "bubble_count": detected.len(),
                        "bubbles": detected,
                        "hint": "标注图中的红框 #1, #2, ... 对应 bubbles[].id；可直接调用 ComicTypeset(action=\"typeset\") 按 bubble_id 填入中文台词。"
                    });
                    Ok(ToolResult::ok_with_images(summary, attachments))
                }
                "clean" => {
                    let wanted_ids: Vec<usize> = input
                        .get("bubble_ids")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_u64().map(|n| n as usize))
                                .collect()
                        })
                        .unwrap_or_default();

                    let targets: Vec<&BubbleBox> = if wanted_ids.is_empty() {
                        detected.iter().collect()
                    } else {
                        detected
                            .iter()
                            .filter(|b| wanted_ids.contains(&b.id))
                            .collect()
                    };

                    let mut rgba = img.to_rgba8();
                    for b in &targets {
                        clean_bubble(&mut rgba, b.bbox);
                    }
                    let out_png = copy_png_text_chunks(&raw_bytes, &encode_rgba_png(&rgba));
                    self.store_and_return_image(
                        invocation.context,
                        &out_png,
                        "comic_clean",
                        source_hash.as_deref(),
                        &input,
                        json!({
                            "action": "clean",
                            "cleaned_count": targets.len(),
                            "cleaned_ids": targets.iter().map(|b| b.id).collect::<Vec<_>>(),
                        }),
                    )
                }
                "typeset" => {
                    if items_arr.is_empty() {
                        return Ok(ToolResult::error("typeset 模式必须提供非空的 items 数组"));
                    }
                    let font = match load_font_by_choice(&self.data_dir, &cfg_font) {
                        Ok(f) => f,
                        Err(e) => return Ok(ToolResult::error(e)),
                    };

                    let mut rgba = img.to_rgba8();
                    let mut used_ids = std::collections::HashSet::new();
                    let mut rendered_info = Vec::new();

                    for item in &items_arr {
                        let text = normalize_comic_text(
                            item.get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim(),
                        );
                        if text.is_empty() {
                            continue;
                        }
                        let matched_bubble = item
                            .get("bubble_id")
                            .and_then(Value::as_u64)
                            .and_then(|id| detected.iter().find(|b| b.id == id as usize));

                        let bbox = if let Some(b) = matched_bubble {
                            used_ids.insert(b.id);
                            b.bbox
                        } else if let Some(b) = parse_bbox(item.get("bbox")) {
                            b
                        } else {
                            return Ok(ToolResult::error(format!(
                                "嵌字项 \"{text}\" 缺少有效的 bubble_id 或 bbox"
                            )));
                        };

                        let direction = match item.get("direction").and_then(Value::as_str) {
                            Some("vertical") => TextDirection::Vertical,
                            Some("horizontal") => TextDirection::Horizontal,
                            _ => match cfg_default_dir.as_str() {
                                "vertical" => TextDirection::Vertical,
                                "horizontal" => TextDirection::Horizontal,
                                _ => matched_bubble
                                    .map(|b| b.suggested_direction)
                                    .unwrap_or_else(|| {
                                        let bw = bbox[2].saturating_sub(bbox[0]);
                                        let bh = bbox[3].saturating_sub(bbox[1]);
                                        if bh as f32 >= bw as f32 * 0.95 {
                                            TextDirection::Vertical
                                        } else {
                                            TextDirection::Horizontal
                                        }
                                    }),
                            },
                        };

                        let spec = TypesetSpec {
                            bbox,
                            text: text.clone(),
                            direction,
                            clean: item.get("clean").and_then(Value::as_bool).unwrap_or(true),
                            font_size: item
                                .get("font_size")
                                .and_then(Value::as_f64)
                                .map(|v| v as f32),
                            color: item
                                .get("color")
                                .and_then(Value::as_str)
                                .and_then(parse_hex_color),
                            stroke: item
                                .get("stroke")
                                .and_then(Value::as_bool)
                                .unwrap_or(cfg_default_stroke),
                        };

                        let used_size = render_typeset_item(&mut rgba, &font, &spec);
                        rendered_info.push(json!({
                            "bubble_id": matched_bubble.map(|b| b.id),
                            "bbox": bbox,
                            "direction": direction,
                            "font_size": used_size,
                            "text": text,
                        }));
                    }

                    if clean_other {
                        for b in &detected {
                            if !used_ids.contains(&b.id) {
                                clean_bubble(&mut rgba, b.bbox);
                            }
                        }
                    }

                    let out_png = copy_png_text_chunks(&raw_bytes, &encode_rgba_png(&rgba));
                    self.store_and_return_image(
                        invocation.context,
                        &out_png,
                        "comic_typeset",
                        source_hash.as_deref(),
                        &input,
                        json!({
                            "action": "typeset",
                            "rendered_count": rendered_info.len(),
                            "rendered": rendered_info,
                        }),
                    )
                }
                "grid" => {
                    let grid_rgba = draw_coord_grid(&img);
                    let grid_png = encode_rgba_png(&grid_rgba);
                    let mut attachments = Vec::new();
                    if let Ok((att, _, _)) = prepare_image_bytes(&grid_png) {
                        attachments.push(att);
                    }
                    Ok(ToolResult::ok_with_images(
                        json!({
                            "action": "grid",
                            "image_width": img.width(),
                            "image_height": img.height(),
                            "hint": "网格刻度为 0.1~0.9 归一化坐标（左上角 0,0，右下角 1,1）。请避开人脸与主体细节挑选空白处 (x, y) 以及说话人嘴部 (tail_x, tail_y)，再调用 ComicTypeset(action=\"draw_bubbles\") 绘制气泡并嵌字。"
                        }),
                        attachments,
                    ))
                }
                "draw_bubbles" => {
                    let bubbles_arr = input
                        .get("bubbles")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    if bubbles_arr.is_empty() {
                        return Ok(ToolResult::error(
                            "draw_bubbles 模式必须提供非空的 bubbles 数组",
                        ));
                    }
                    let font_choice = input
                        .get("font")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| cfg_font.clone());

                    let mut editable_bubbles: Vec<EditableBubbleItem> = Vec::new();
                    for item in &bubbles_arr {
                        let text = normalize_comic_text(
                            item.get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim(),
                        );
                        if text.is_empty() {
                            continue;
                        }
                        let Some(cx) = item.get("x").and_then(Value::as_f64).map(|v| v as f32)
                        else {
                            return Ok(ToolResult::error(format!(
                                "气泡 \"{text}\" 缺少有效的 x 坐标"
                            )));
                        };
                        let Some(cy) = item.get("y").and_then(Value::as_f64).map(|v| v as f32)
                        else {
                            return Ok(ToolResult::error(format!(
                                "气泡 \"{text}\" 缺少有效的 y 坐标"
                            )));
                        };
                        let style_str = match item.get("style").and_then(Value::as_str) {
                            Some("monologue") | Some("thought") => "monologue",
                            Some("shout") => "shout",
                            Some("flash") => "flash",
                            Some("narration") => "narration",
                            _ => "speech",
                        };
                        let dir_str = match item.get("direction").and_then(Value::as_str) {
                            Some("vertical") => "vertical",
                            Some("horizontal") => "horizontal",
                            _ => "auto",
                        };
                        editable_bubbles.push(EditableBubbleItem {
                            x: cx,
                            y: cy,
                            width: item.get("width").and_then(Value::as_f64).map(|v| v as f32),
                            height: item
                                .get("height")
                                .and_then(Value::as_f64)
                                .map(|v| v as f32),
                            tail_x: item
                                .get("tail_x")
                                .or_else(|| item.get("tailX"))
                                .and_then(Value::as_f64)
                                .map(|v| v as f32),
                            tail_y: item
                                .get("tail_y")
                                .or_else(|| item.get("tailY"))
                                .and_then(Value::as_f64)
                                .map(|v| v as f32),
                            style: style_str.to_string(),
                            text,
                            direction: dir_str.to_string(),
                            fill_color: item
                                .get("fill_color")
                                .or_else(|| item.get("fillColor"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("#ffffff")
                                .to_string(),
                            border_color: item
                                .get("border_color")
                                .or_else(|| item.get("borderColor"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("#141414")
                                .to_string(),
                            text_color: item
                                .get("color")
                                .or_else(|| item.get("textColor"))
                                .or_else(|| item.get("text_color"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                            font_size: item
                                .get("font_size")
                                .or_else(|| item.get("fontSize"))
                                .and_then(Value::as_f64)
                                .map(|v| v as f32),
                            stroke: item.get("stroke").and_then(Value::as_bool),
                            exact_size: item
                                .get("exactSize")
                                .or_else(|| item.get("exact_size"))
                                .and_then(Value::as_bool),
                        });
                    }

                    let (out_png, _ow, _oh, drawn_info) = match render_comic_bubbles_png(
                        &raw_bytes,
                        &editable_bubbles,
                        &font_choice,
                        &cfg_default_dir,
                        cfg_default_stroke,
                        &self.data_dir,
                    ) {
                        Ok(v) => v,
                        Err(e) => return Ok(ToolResult::error(e)),
                    };

                    // 确保无字纯底图保存在 BlobStore 中，供用户随时打开气泡二次编辑器无损重绘
                    let persisted_source_hash = match source_hash.clone() {
                        Some(h) if !h.is_empty() => Some(h),
                        _ => self
                            .kernel
                            .blobs
                            .put(&crate::kernel::blobs::Bucket::Inputs, &raw_bytes)
                            .ok(),
                    };
                    let comic_bubbles_project = persisted_source_hash.as_ref().map(|sh| {
                        json!({
                            "sourceBlobHash": sh,
                            "font": font_choice,
                            "bubbles": editable_bubbles,
                        })
                    });

                    self.store_and_return_image(
                        invocation.context,
                        &out_png,
                        "comic_draw_bubbles",
                        persisted_source_hash.as_deref(),
                        &input,
                        json!({
                            "action": "draw_bubbles",
                            "sourceBlobHash": persisted_source_hash,
                            "comicBubbles": comic_bubbles_project,
                            "drawn_count": drawn_info.len(),
                            "drawn": drawn_info,
                        }),
                    )
                }
                _ => unreachable!(),
            }
        })
    }
}

impl ComicTypesetTool {
    fn store_and_return_image(
        &self,
        ctx: &ToolUseContext,
        png: &[u8],
        request_type: &str,
        source_hash: Option<&str>,
        input: &Value,
        mut extra: Value,
    ) -> AppResult<ToolResult> {
        let (rec, job) = match self.generation.record_studio_derived_image(
            png,
            request_type,
            source_hash,
        ) {
            Ok(v) => v,
            Err(e) => return Ok(ToolResult::error(format!("保存成图失败：{}", e.message))),
        };
        let digest = rec["blobHash"].as_str().unwrap_or("").to_string();
        let url = rec["url"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| assets::blob_path(&digest));
        let job_id = job["id"].as_str().unwrap_or("").to_string();
        let mut attachments = Vec::new();
        let (w, h) = match prepare_image_bytes(png) {
            Ok((att, w, h)) => {
                attachments.push(att);
                (w, h)
            }
            Err(_) => (
                rec["width"].as_u64().unwrap_or(0) as u32,
                rec["height"].as_u64().unwrap_or(0) as u32,
            ),
        };
        if let Some(obj) = extra.as_object_mut() {
            if !job_id.is_empty() {
                obj.insert("jobId".into(), json!(job_id));
            }
            obj.insert("blobHash".into(), json!(digest));
            obj.insert("url".into(), json!(url));
            obj.insert(
                "images".into(),
                json!([{ "url": url, "width": w, "height": h }]),
            );
            if let Some(target_album) = input
                .get("save_to_album_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let save_name = input
                    .get("save_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let meta_override = obj
                    .get("comicBubbles")
                    .filter(|v| v.is_object())
                    .map(|cb| json!({ "params": { "comicBubbles": cb } }));
                match self
                    .gallery
                    .import_existing_blob(target_album, &digest, save_name, meta_override)
                {
                    Ok(saved) => {
                        obj.insert("savedAlbumId".into(), json!(target_album));
                        if let Some(id) = saved["id"].as_str() {
                            obj.insert("savedArtworkId".into(), json!(id));
                            let label_name = saved["name"].as_str().unwrap_or("嵌字成图");
                            if let Some(sync) = &self.project_sync {
                                sync.emit_agent_change(ProjectSyncChange {
                                    kind: "artwork",
                                    op: "archive",
                                    album_id: Some(target_album.to_string()),
                                    artwork_id: Some(id.to_string()),
                                    summary: format!("嵌字并归档「{label_name}」"),
                                    ..Default::default()
                                });
                            }
                            if let Some(rec) = &self.recorder {
                                rec.record_ctx(
                                    ctx,
                                    TOOL_NAME,
                                    "artwork_create",
                                    format!("嵌字并归档「{label_name}」"),
                                    None,
                                    Some(&json!({
                                        "artworkId": id,
                                        "albumId": target_album,
                                        "blobHash": digest,
                                        "name": label_name,
                                    })),
                                );
                            }
                        }
                    }
                    Err(e) => {
                        obj.insert("saveWarning".into(), json!(e.to_string()));
                    }
                }
            }
        }
        Ok(ToolResult::ok_with_images(to_client(extra), attachments))
    }
}

fn encode_rgba_png(img: &image::RgbaImage) -> Vec<u8> {
    let mut buf = Vec::new();
    let _ = DynamicImage::ImageRgba8(img.clone()).write_to(&mut Cursor::new(&mut buf), ImageFormat::Png);
    buf
}

fn extract_sha256(s: &str) -> Option<String> {
    let lower = s.to_ascii_lowercase();
    for part in lower.split(|c: char| !c.is_ascii_hexdigit()) {
        if part.len() == 64 {
            return Some(part.to_string());
        }
    }
    None
}

fn parse_bbox(val: Option<&Value>) -> Option<[u32; 4]> {
    let arr = val?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    let x1 = arr[0].as_u64()? as u32;
    let y1 = arr[1].as_u64()? as u32;
    let x2 = arr[2].as_u64()? as u32;
    let y2 = arr[3].as_u64()? as u32;
    if x2 <= x1 + 4 || y2 <= y1 + 4 {
        return None;
    }
    Some([x1, y1, x2, y2])
}

fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

/// 将原图 PNG 中的文本元数据块（`tEXt`/`iTXt`/`zTXt`）无损复制到嵌字后的新 PNG 中，保留生图参数与分组。
fn copy_png_text_chunks(src_png: &[u8], dst_png: &[u8]) -> Vec<u8> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if src_png.len() < 8 || dst_png.len() < 20 || src_png[..8] != SIG || dst_png[..8] != SIG {
        return dst_png.to_vec();
    }
    let mut text_chunks: Vec<&[u8]> = Vec::new();
    let mut off = 8usize;
    while off + 12 <= src_png.len() {
        let len = u32::from_be_bytes([src_png[off], src_png[off + 1], src_png[off + 2], src_png[off + 3]]) as usize;
        let ct = &src_png[off + 4..off + 8];
        let Some(end) = off.checked_add(12).and_then(|v| v.checked_add(len)) else {
            break;
        };
        if end > src_png.len() {
            break;
        }
        if matches!(ct, b"tEXt" | b"iTXt" | b"zTXt") {
            text_chunks.push(&src_png[off..end]);
        }
        off = end;
        if ct == b"IEND" {
            break;
        }
    }
    if text_chunks.is_empty() {
        return dst_png.to_vec();
    }
    let extra_len: usize = text_chunks.iter().map(|c| c.len()).sum();
    let mut out = Vec::with_capacity(dst_png.len() + extra_len);
    out.extend_from_slice(&SIG);
    let mut doff = 8usize;
    let mut inserted = false;
    while doff + 12 <= dst_png.len() {
        let len = u32::from_be_bytes([dst_png[doff], dst_png[doff + 1], dst_png[doff + 2], dst_png[doff + 3]]) as usize;
        let ct = &dst_png[doff + 4..doff + 8];
        let Some(end) = doff.checked_add(12).and_then(|v| v.checked_add(len)) else {
            return dst_png.to_vec();
        };
        if end > dst_png.len() {
            return dst_png.to_vec();
        }
        if ct == b"IEND" && !inserted {
            for chunk in &text_chunks {
                out.extend_from_slice(chunk);
            }
            inserted = true;
        }
        out.extend_from_slice(&dst_png[doff..end]);
        doff = end;
        if ct == b"IEND" {
            break;
        }
    }
    if inserted { out } else { dst_png.to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_comic_bubbles_png_draws_multiple_styles() {
        let base = image::RgbaImage::from_pixel(512, 512, image::Rgba([240, 236, 228, 255]));
        let src_png = encode_rgba_png(&base);
        let bubbles = vec![
            EditableBubbleItem {
                x: 0.3,
                y: 0.28,
                width: None,
                height: None,
                tail_x: Some(0.42),
                tail_y: Some(0.45),
                style: "speech".to_string(),
                text: "测试台词".to_string(),
                direction: "auto".to_string(),
                fill_color: "#FFFFFF".to_string(),
                border_color: "#111111".to_string(),
                text_color: Some("#111111".to_string()),
                font_size: None,
                stroke: Some(false),
                exact_size: None,
            },
            EditableBubbleItem {
                x: 0.72,
                y: 0.76,
                width: Some(0.28),
                height: Some(0.14),
                tail_x: None,
                tail_y: None,
                style: "narration".to_string(),
                text: "旁白说明".to_string(),
                direction: "horizontal".to_string(),
                fill_color: "#FFFBEB".to_string(),
                border_color: "#B45309".to_string(),
                text_color: None,
                font_size: Some(22.0),
                stroke: None,
                exact_size: Some(true),
            },
        ];
        let tmp = std::env::temp_dir().join("moyan_comic_bubble_test");
        let (out_png, w, h, drawn) =
            render_comic_bubbles_png(&src_png, &bubbles, "", "auto", false, &tmp)
                .expect("should render comic bubbles");
        assert_eq!((w, h), (512, 512));
        assert_eq!(drawn.len(), 2);
        assert!(out_png.len() > 100);
        assert_ne!(out_png, src_png);
    }
}
