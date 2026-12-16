//! `ImageOverlay` 工具：将一张或多张高清单图按归一化坐标精准遮盖/贴合到底图（漫画分镜页或单图）上。
//!
//! 典型工作流（解决多格漫画小格/远景脸部鬼图问题）：
//! 1. `action: "grid"`：在底图上叠加 0.1~0.9 归一化坐标网格并返回视觉附件，用于精准读取目标格或目标区域的 `[x1, y1, x2, y2]`；
//! 2. 模型用 `NovelAI` 按目标格相近宽高比单独生成一张高清单图；
//! 3. `action: "composite"`：将单图按 `fit`（默认 `cover`）缩放裁切并覆盖到底图目标区域，支持：
//!    - `canvas_scale`：先按 Lanczos3 放大底图（如 1.5~2.0 倍）再贴高清单图，保留面部高像素细节；
//!    - `src_crop`：从源单图中截取局部子区域；
//!    - `shape: "rect" | "ellipse"` + `feather_px`：既支持整格干净替换，也支持局部人脸软边缘羽化融合；
//!    - `border_width` / `border_color`：可选补画漫画白沟/黑边。
//!    成图自动保留底图 PNG 元数据、存入工作台历史并返回 `wb://` 地址与视觉附件供模型验收。

use std::io::Cursor;
use std::sync::Arc;

use image::imageops::{crop_imm, resize, FilterType};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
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
use crate::contexts::comic::bubble_draw::draw_coord_grid;
use crate::contexts::gallery::application::GalleryService;
use crate::contexts::generation::application::GenerationService;
use crate::kernel::bus::Kernel;
use crate::util::to_client;

pub const TOOL_NAME: &str = "ImageOverlay";

pub struct ImageOverlayTool {
    spec: ToolSpec,
    generation: Arc<GenerationService>,
    gallery: Arc<GalleryService>,
    kernel: Arc<Kernel>,
    recorder: Option<TurnOpRecorder>,
    project_sync: Option<Arc<ProjectSyncHub>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitMode {
    Cover,
    Contain,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskShape {
    Rect,
    Ellipse,
}

#[derive(Debug, Clone)]
pub struct PatchSpec {
    pub target: [f32; 4],
    pub src_crop: Option<[f32; 4]>,
    pub fit: FitMode,
    pub align_x: f32,
    pub align_y: f32,
    pub shape: MaskShape,
    pub feather_px: f32,
    pub corner_radius: f32,
    pub opacity: f32,
    pub border_width: u32,
    pub border_color: [u8; 3],
}

impl ImageOverlayTool {
    pub fn new(
        generation: Arc<GenerationService>,
        gallery: Arc<GalleryService>,
        kernel: Arc<Kernel>,
        recorder: Option<TurnOpRecorder>,
    ) -> Self {
        Self {
            spec: ToolSpec {
                name: TOOL_NAME.into(),
                description: "将一张或多张高清单图遮盖/合成到底图（漫画整页或单图）指定区域，仅用于修补已生成多格漫画的远景/小格脸部鬼图或整格高清替换（严禁用于代替 NAI V5 原生生成单分镜叠图）。\
                    支持两种动作：\
                    1) action=\"grid\"：给底图叠加 0.1~0.9 归一化坐标网格并返回视觉附件与宽高，方便精准读出目标区域 [x1, y1, x2, y2]；\
                    2) action=\"composite\"：按归一化坐标将单图缩放裁切并遮盖到底图上，支持 canvas_scale（如 1.5~2.0 倍放大底图以保留高清单图细节）、src_crop 源图裁切、cover/contain/stretch 适配、矩形/椭圆软羽化融合与可选极细描边。\
                    成图自动保留原图元数据、存入工作台历史并返回 wb:// 地址与视觉附件供模型自检。"
                    .into(),
                schema: json!({
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": ["grid", "composite"],
                            "description": "grid=叠加 0.1~0.9 坐标网格辅助定位；composite=将 patches 中的单图遮盖合成到底图上。"
                        },
                        "base_blob_hash": {
                            "type": "string",
                            "description": "底图来源（别名 blob_hash）：64 位 SHA-256 哈希、wb:// 地址、/api/blobs/... 或 \"latest\"。"
                        },
                        "blob_hash": {
                            "type": "string",
                            "description": "base_blob_hash 的简写别名。"
                        },
                        "base_artwork_id": {
                            "type": "string",
                            "description": "底图来源（别名 artwork_id）：本地图库作品 ID。"
                        },
                        "artwork_id": {
                            "type": "string",
                            "description": "base_artwork_id 的简写别名。"
                        },
                        "base_path": {
                            "type": "string",
                            "description": "底图来源（别名 path）：本机图片文件路径。"
                        },
                        "save_to_album_id": {
                            "type": "string",
                            "description": "可选：合成修补完成后自动归档到指定漫画项目章节目录的 ID。"
                        },
                        "save_name": {
                            "type": "string",
                            "description": "可选：配合 save_to_album_id 使用的归档文件名（如 P01_修补.png）。"
                        },
                        "path": {
                            "type": "string",
                            "description": "base_path 的简写别名。"
                        },
                        "canvas_scale": {
                            "type": "number",
                            "minimum": 1.0,
                            "maximum": 3.0,
                            "description": "仅 composite 模式：合成前将底图按 Lanczos3 放大的倍率（默认 1.0；修补漫画小格脸部时推荐 1.5 或 2.0，让贴入的高清单图保留清晰五官细节）。最大单边自动限制在 4096px 内。"
                        },
                        "patches": {
                            "type": "array",
                            "description": "composite 模式必填：按顺序叠放到目标区域的单图清单（可一次替换多个分镜格）。",
                            "items": {
                                "type": "object",
                                "required": ["target"],
                                "properties": {
                                    "blob_hash": {
                                        "type": "string",
                                        "description": "贴图来源：64 位 SHA-256 哈希、wb:// 地址或 \"latest\"（通常填 NovelAI 刚单独生成的高清单图 blobHash）。"
                                    },
                                    "artwork_id": {
                                        "type": "string",
                                        "description": "贴图来源：本地图库作品 ID。"
                                    },
                                    "path": {
                                        "type": "string",
                                        "description": "贴图来源：本机图片文件路径。"
                                    },
                                    "target": {
                                        "type": "array",
                                        "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                                        "minItems": 4,
                                        "maxItems": 4,
                                        "description": "底图上的目标遮盖区域 [x1, y1, x2, y2]（归一化 0~1 坐标，左上 0,0，右下 1,1）。"
                                    },
                                    "src_crop": {
                                        "type": "array",
                                        "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                                        "minItems": 4,
                                        "maxItems": 4,
                                        "description": "可选：先从源贴图中截取子区域 [sx1, sy1, sx2, sy2]（归一化 0~1），再贴入 target。"
                                    },
                                    "fit": {
                                        "type": "string",
                                        "enum": ["cover", "contain", "stretch"],
                                        "description": "缩放适配方式：cover（默认，保持比例铺满并裁切多余边缘，最适合整格替换）、contain（完整保留不裁切）、stretch（拉伸填满）。"
                                    },
                                    "align_x": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "fit=cover 水平裁切对齐位置（0=靠左，0.5=居中默认，1=靠右）。"
                                    },
                                    "align_y": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "fit=cover 垂直裁切对齐位置（0=靠顶保头部，0.5=居中默认，1=靠底）。"
                                    },
                                    "shape": {
                                        "type": "string",
                                        "enum": ["rect", "ellipse"],
                                        "description": "遮罩形状：rect（默认，适合漫画矩形格整格替换）；ellipse（椭圆软遮罩，适合局部人脸/主体修补）。"
                                    },
                                    "feather_px": {
                                        "type": "number",
                                        "minimum": 0,
                                        "maximum": 200,
                                        "description": "边缘羽化宽度（输出画布像素，默认 0；漫画整格替换保持 0，局部人脸修补建议 12~32）。"
                                    },
                                    "corner_radius": {
                                        "type": "number",
                                        "minimum": 0,
                                        "maximum": 200,
                                        "description": "仅 shape=rect：圆角半径（像素，默认 0）。"
                                    },
                                    "opacity": {
                                        "type": "number",
                                        "minimum": 0.0,
                                        "maximum": 1.0,
                                        "description": "不透明度（默认 1.0）。"
                                    },
                                    "border_width": {
                                        "type": "integer",
                                        "minimum": 0,
                                        "maximum": 8,
                                        "description": "可选：在 rect 贴图四周描边宽度（像素，默认 0 无边框；确需补齐极细漫画分割线时仅设 1~2，严禁粗白边）。"
                                    },
                                    "border_color": {
                                        "type": "string",
                                        "description": "可选：描边十六进制颜色（如 \"#ffffff\" 白沟或 \"#111111\" 黑框，默认 \"#ffffff\"）。"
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
            kernel,
            recorder,
            project_sync: None,
        }
    }

    pub fn with_project_sync(mut self, sync: Arc<ProjectSyncHub>) -> Self {
        self.project_sync = Some(sync);
        self
    }

    fn load_image_by_fields(
        &self,
        blob_hash: Option<&str>,
        artwork_id: Option<&str>,
        path: Option<&str>,
    ) -> Result<(Vec<u8>, Option<String>), String> {
        if let Some(raw_ref) = blob_hash.map(str::trim).filter(|s| !s.is_empty()) {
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
        if let Some(aid) = artwork_id.map(str::trim).filter(|s| !s.is_empty()) {
            let item = self
                .gallery
                .get_item(aid, false)
                .map_err(|e| e.message)?
                .ok_or_else(|| format!("找不到图库作品：{aid}"))?;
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
            return Err(format!("图库作品 {aid} 缺少底层图片文件"));
        }
        if let Some(p) = path.map(str::trim).filter(|s| !s.is_empty()) {
            let bytes = std::fs::read(p).map_err(|e| format!("读取本地图片失败 ({p})：{e}"))?;
            return Ok((bytes, None));
        }
        Err("请提供图片来源：blob_hash（或 base_blob_hash）、artwork_id 或 path".into())
    }

    fn load_base_bytes(&self, input: &Value) -> Result<(Vec<u8>, Option<String>), String> {
        let blob = input
            .get("base_blob_hash")
            .and_then(Value::as_str)
            .or_else(|| input.get("blob_hash").and_then(Value::as_str));
        let aid = input
            .get("base_artwork_id")
            .and_then(Value::as_str)
            .or_else(|| input.get("artwork_id").and_then(Value::as_str));
        let path = input
            .get("base_path")
            .and_then(Value::as_str)
            .or_else(|| input.get("path").and_then(Value::as_str));
        self.load_image_by_fields(blob, aid, path)
    }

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
            Err(e) => return Ok(ToolResult::error(format!("保存合成图失败：{}", e.message))),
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
                match self
                    .gallery
                    .import_existing_blob(target_album, &digest, save_name, None)
                {
                    Ok(saved) => {
                        obj.insert("savedAlbumId".into(), json!(target_album));
                        if let Some(id) = saved["id"].as_str() {
                            obj.insert("savedArtworkId".into(), json!(id));
                            let label_name = saved["name"].as_str().unwrap_or("合成图");
                            if let Some(sync) = &self.project_sync {
                                sync.emit_agent_change(ProjectSyncChange {
                                    kind: "artwork",
                                    op: "archive",
                                    album_id: Some(target_album.to_string()),
                                    artwork_id: Some(id.to_string()),
                                    summary: format!("修补合成并归档「{label_name}」"),
                                    ..Default::default()
                                });
                            }
                            if let Some(rec) = &self.recorder {
                                rec.record_ctx(
                                    ctx,
                                    TOOL_NAME,
                                    "artwork_create",
                                    format!("修补合成并归档「{label_name}」"),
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

impl Tool for ImageOverlayTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn is_concurrency_safe(&self, input: &Value) -> bool {
        input.get("action").and_then(Value::as_str) == Some("grid")
    }

    fn execute<'a>(&'a self, invocation: ToolInvocation<'a>) -> ToolFuture<'a> {
        Box::pin(async move {
            let input = &invocation.input;
            let action = input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("composite");
            if !matches!(action, "grid" | "composite") {
                return Ok(ToolResult::error(
                    "ImageOverlay: action 必须是 grid 或 composite",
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

            let (base_bytes, base_hash) = match self.load_base_bytes(input) {
                Ok(v) => v,
                Err(e) => return Ok(ToolResult::error(e)),
            };
            let base_dyn = match image::load_from_memory(&base_bytes) {
                Ok(img) => img,
                Err(e) => return Ok(ToolResult::error(format!("解析底图失败：{e}"))),
            };
            let orig_w = base_dyn.width();
            let orig_h = base_dyn.height();

            if action == "grid" {
                let grid_img = draw_coord_grid(&base_dyn);
                let png = encode_rgba_png(&grid_img);
                let (att, w, h) = match prepare_image_bytes(&png) {
                    Ok(v) => v,
                    Err(e) => return Ok(ToolResult::error(format!("编码坐标网格图失败：{e}"))),
                };
                let data = json!({
                    "action": "grid",
                    "width": w,
                    "height": h,
                    "baseBlobHash": base_hash,
                    "hint": "网格刻度为 0.1~0.9 归一化坐标（左上角 0,0，右下角 1,1）。调用 NovelAI 单独生成修补单图前，请先对照本图其他分镜锁死跨格连贯性：① 完整照抄原页画师串、风格特效、环境光影以及角色的完整发型、全部发饰/头饰/耳饰、衣物穿脱状态与对方肤色（严禁删减发饰或简化外貌）；② 保持与相邻分镜一致的体位姿势、朝向与人物左右位置（严禁擅自改体位或左右镜像反转）。单图生成后先核对连贯性达标，再调用 ImageOverlay(action=\"composite\") 合成覆盖。"
                });
                return Ok(ToolResult::ok_with_images(to_client(data), vec![att]));
            }

            // action == "composite"
            let raw_patches = match input.get("patches").and_then(Value::as_array) {
                Some(arr) if !arr.is_empty() => arr,
                _ => {
                    return Ok(ToolResult::error(
                        "ImageOverlay(composite): patches 不能为空，每项需提供 blob_hash/artwork_id/path 与 target=[x1,y1,x2,y2]",
                    ))
                }
            };

            let req_scale = input
                .get("canvas_scale")
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
                .clamp(1.0, 3.0) as f32;

            let max_side = 4096.0_f32;
            let eff_scale = req_scale.min(max_side / (orig_w.max(orig_h).max(1) as f32)).max(1.0);
            let mut canvas = if (eff_scale - 1.0).abs() > 0.01 {
                let nw = ((orig_w as f32 * eff_scale).round() as u32).max(1);
                let nh = ((orig_h as f32 * eff_scale).round() as u32).max(1);
                resize(&base_dyn.to_rgba8(), nw, nh, FilterType::Lanczos3)
            } else {
                base_dyn.to_rgba8()
            };

            let mut applied_info = Vec::with_capacity(raw_patches.len());

            for (idx, item) in raw_patches.iter().enumerate() {
                let target = match parse_norm_rect(item.get("target")) {
                    Some(r) => r,
                    None => {
                        return Ok(ToolResult::error(format!(
                            "patches[{idx}].target 必须是合法的归一化矩形 [x1, y1, x2, y2]（0~1 且 x2>x1, y2>y1）"
                        )))
                    }
                };
                let src_crop = match item.get("src_crop") {
                    Some(v) if !v.is_null() => match parse_norm_rect(Some(v)) {
                        Some(r) => Some(r),
                        None => {
                            return Ok(ToolResult::error(format!(
                                "patches[{idx}].src_crop 必须是合法的归一化矩形 [sx1, sy1, sx2, sy2]"
                            )))
                        }
                    },
                    _ => None,
                };
                let (patch_bytes, patch_hash) = match self.load_image_by_fields(
                    item.get("blob_hash").and_then(Value::as_str),
                    item.get("artwork_id").and_then(Value::as_str),
                    item.get("path").and_then(Value::as_str),
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        return Ok(ToolResult::error(format!(
                            "加载 patches[{idx}] 贴图失败：{e}"
                        )))
                    }
                };
                let patch_img = match image::load_from_memory(&patch_bytes) {
                    Ok(img) => img.to_rgba8(),
                    Err(e) => {
                        return Ok(ToolResult::error(format!(
                            "解析 patches[{idx}] 贴图失败：{e}"
                        )))
                    }
                };

                let fit = match item.get("fit").and_then(Value::as_str).unwrap_or("cover") {
                    "contain" => FitMode::Contain,
                    "stretch" => FitMode::Stretch,
                    _ => FitMode::Cover,
                };
                let shape = match item.get("shape").and_then(Value::as_str).unwrap_or("rect") {
                    "ellipse" => MaskShape::Ellipse,
                    _ => MaskShape::Rect,
                };
                let spec = PatchSpec {
                    target,
                    src_crop,
                    fit,
                    align_x: item
                        .get("align_x")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.5)
                        .clamp(0.0, 1.0) as f32,
                    align_y: item
                        .get("align_y")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.5)
                        .clamp(0.0, 1.0) as f32,
                    shape,
                    feather_px: item
                        .get("feather_px")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0)
                        .clamp(0.0, 200.0) as f32,
                    corner_radius: item
                        .get("corner_radius")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0)
                        .clamp(0.0, 200.0) as f32,
                    opacity: item
                        .get("opacity")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0)
                        .clamp(0.0, 1.0) as f32,
                    border_width: item
                        .get("border_width")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        .min(8) as u32,
                    border_color: item
                        .get("border_color")
                        .and_then(Value::as_str)
                        .and_then(parse_hex_color)
                        .unwrap_or([255, 255, 255]),
                };

                let rect_px = apply_patch(&mut canvas, &patch_img, &spec);
                applied_info.push(json!({
                    "index": idx,
                    "patchBlobHash": patch_hash,
                    "target": target,
                    "pixelRect": rect_px,
                    "fit": match fit {
                        FitMode::Cover => "cover",
                        FitMode::Contain => "contain",
                        FitMode::Stretch => "stretch",
                    },
                    "shape": match shape {
                        MaskShape::Rect => "rect",
                        MaskShape::Ellipse => "ellipse",
                    },
                }));
            }

            let out_png = copy_png_text_chunks(&base_bytes, &encode_rgba_png(&canvas));
            self.store_and_return_image(
                invocation.context,
                &out_png,
                "image_overlay",
                base_hash.as_deref(),
                input,
                json!({
                    "action": "composite",
                    "canvasScale": eff_scale,
                    "outputWidth": canvas.width(),
                    "outputHeight": canvas.height(),
                    "patchCount": applied_info.len(),
                    "patches": applied_info,
                }),
            )
        })
    }
}

/// 将单张 `patch` 按 `PatchSpec` 缩放、裁切并遮盖合成到 `canvas` 上，返回实际落盘像素框 `[x1, y1, x2, y2]`。
pub fn apply_patch(canvas: &mut RgbaImage, patch: &RgbaImage, spec: &PatchSpec) -> [u32; 4] {
    let cw = canvas.width();
    let ch = canvas.height();
    let dx1 = ((spec.target[0] * cw as f32).round() as u32).min(cw.saturating_sub(1));
    let dy1 = ((spec.target[1] * ch as f32).round() as u32).min(ch.saturating_sub(1));
    let dx2 = ((spec.target[2] * cw as f32).round() as u32).clamp(dx1 + 1, cw);
    let dy2 = ((spec.target[3] * ch as f32).round() as u32).clamp(dy1 + 1, ch);
    let dst_w = dx2 - dx1;
    let dst_h = dy2 - dy1;

    // 1. 源图可选裁切
    let cropped: RgbaImage = if let Some([sx1, sy1, sx2, sy2]) = spec.src_crop {
        let pw = patch.width();
        let ph = patch.height();
        let cx1 = ((sx1 * pw as f32).round() as u32).min(pw.saturating_sub(1));
        let cy1 = ((sy1 * ph as f32).round() as u32).min(ph.saturating_sub(1));
        let cx2 = ((sx2 * pw as f32).round() as u32).clamp(cx1 + 1, pw);
        let cy2 = ((sy2 * ph as f32).round() as u32).clamp(cy1 + 1, ph);
        crop_imm(patch, cx1, cy1, cx2 - cx1, cy2 - cy1).to_image()
    } else {
        patch.clone()
    };

    // 2. 按 fit 模式缩放到 (dst_w, dst_h)
    let fitted = fit_image(&cropped, dst_w, dst_h, spec.fit, spec.align_x, spec.align_y);

    // 3. 逐像素遮罩 + Alpha 混合
    let w_f = dst_w as f32;
    let h_f = dst_h as f32;
    let half_w = w_f * 0.5;
    let half_h = h_f * 0.5;
    let rad = spec.corner_radius.min(half_w).min(half_h);
    let feather = spec.feather_px.max(0.0);

    for py in 0..dst_h {
        let fy = py as f32 + 0.5;
        for px in 0..dst_w {
            let fx = px as f32 + 0.5;
            let mask = compute_mask(fx, fy, half_w, half_h, spec.shape, rad, feather);
            if mask <= 0.0005 {
                continue;
            }
            let src = fitted.get_pixel(px, py).0;
            let alpha = (src[3] as f32 / 255.0) * mask * spec.opacity;
            if alpha <= 0.0005 {
                continue;
            }
            let dst = canvas.get_pixel_mut(dx1 + px, dy1 + py);
            if alpha >= 0.9995 {
                *dst = Rgba([src[0], src[1], src[2], 255]);
            } else {
                let inv = 1.0 - alpha;
                dst.0[0] = (src[0] as f32 * alpha + dst.0[0] as f32 * inv).round() as u8;
                dst.0[1] = (src[1] as f32 * alpha + dst.0[1] as f32 * inv).round() as u8;
                dst.0[2] = (src[2] as f32 * alpha + dst.0[2] as f32 * inv).round() as u8;
                dst.0[3] = 255;
            }
        }
    }

    // 4. 可选矩形边框（补齐漫画白沟/黑框）
    if spec.border_width > 0 && spec.shape == MaskShape::Rect {
        let bw = spec.border_width.min(dst_w / 2).min(dst_h / 2);
        let bc = Rgba([
            spec.border_color[0],
            spec.border_color[1],
            spec.border_color[2],
            255,
        ]);
        for py in 0..dst_h {
            for px in 0..dst_w {
                if px < bw || px >= dst_w - bw || py < bw || py >= dst_h - bw {
                    canvas.put_pixel(dx1 + px, dy1 + py, bc);
                }
            }
        }
    }

    [dx1, dy1, dx2, dy2]
}

fn fit_image(
    src: &RgbaImage,
    dst_w: u32,
    dst_h: u32,
    fit: FitMode,
    align_x: f32,
    align_y: f32,
) -> RgbaImage {
    let sw = src.width().max(1);
    let sh = src.height().max(1);
    match fit {
        FitMode::Stretch => resize(src, dst_w, dst_h, FilterType::Lanczos3),
        FitMode::Cover => {
            let scale = (dst_w as f32 / sw as f32).max(dst_h as f32 / sh as f32);
            let rw = ((sw as f32 * scale).round() as u32).max(dst_w);
            let rh = ((sh as f32 * scale).round() as u32).max(dst_h);
            let resized = resize(src, rw, rh, FilterType::Lanczos3);
            let ox = (((rw - dst_w) as f32) * align_x).round() as u32;
            let oy = (((rh - dst_h) as f32) * align_y).round() as u32;
            crop_imm(&resized, ox, oy, dst_w, dst_h).to_image()
        }
        FitMode::Contain => {
            let scale = (dst_w as f32 / sw as f32).min(dst_h as f32 / sh as f32);
            let rw = ((sw as f32 * scale).round() as u32).clamp(1, dst_w);
            let rh = ((sh as f32 * scale).round() as u32).clamp(1, dst_h);
            let resized = resize(src, rw, rh, FilterType::Lanczos3);
            let mut out = RgbaImage::from_pixel(dst_w, dst_h, Rgba([0, 0, 0, 0]));
            let ox = (((dst_w - rw) as f32) * align_x).round() as u32;
            let oy = (((dst_h - rh) as f32) * align_y).round() as u32;
            for y in 0..rh {
                for x in 0..rw {
                    out.put_pixel(ox + x, oy + y, *resized.get_pixel(x, y));
                }
            }
            out
        }
    }
}

fn smoothstep(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

fn compute_mask(
    fx: f32,
    fy: f32,
    half_w: f32,
    half_h: f32,
    shape: MaskShape,
    corner_radius: f32,
    feather_px: f32,
) -> f32 {
    let dx = (fx - half_w).abs();
    let dy = (fy - half_h).abs();

    // inside_dist > 0 表示在形状内部，距离边界的像素距离
    let inside_dist = match shape {
        MaskShape::Rect => {
            if corner_radius <= 0.5 {
                (half_w - dx).min(half_h - dy)
            } else {
                let qx = dx - (half_w - corner_radius);
                let qy = dy - (half_h - corner_radius);
                let out_d = qx.max(0.0).hypot(qy.max(0.0));
                let in_d = qx.max(qy).min(0.0);
                corner_radius - (out_d + in_d)
            }
        }
        MaskShape::Ellipse => {
            let nx = dx / half_w.max(1.0);
            let ny = dy / half_h.max(1.0);
            let r = nx.hypot(ny);
            (1.0 - r) * half_w.min(half_h)
        }
    };

    if feather_px > 0.5 {
        smoothstep(inside_dist / feather_px)
    } else if matches!(shape, MaskShape::Rect) && corner_radius <= 0.5 {
        if inside_dist >= 0.0 { 1.0 } else { 0.0 }
    } else {
        // 1px 抗锯齿边缘
        (inside_dist + 0.5).clamp(0.0, 1.0)
    }
}

fn parse_norm_rect(val: Option<&Value>) -> Option<[f32; 4]> {
    let arr = val?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    let x1 = arr[0].as_f64()? as f32;
    let y1 = arr[1].as_f64()? as f32;
    let x2 = arr[2].as_f64()? as f32;
    let y2 = arr[3].as_f64()? as f32;
    if !(0.0..=1.0).contains(&x1)
        || !(0.0..=1.0).contains(&y1)
        || !(0.0..=1.0).contains(&x2)
        || !(0.0..=1.0).contains(&y2)
        || x2 <= x1 + 0.005
        || y2 <= y1 + 0.005
    {
        return None;
    }
    Some([x1, y1, x2, y2])
}

fn encode_rgba_png(img: &RgbaImage) -> Vec<u8> {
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

/// 将底图 PNG 中的文本元数据块无损复制到合成后的 PNG 中，保留生图参数与分组。
fn copy_png_text_chunks(src_png: &[u8], dst_png: &[u8]) -> Vec<u8> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if src_png.len() < 8 || dst_png.len() < 20 || src_png[..8] != SIG || dst_png[..8] != SIG {
        return dst_png.to_vec();
    }
    let mut text_chunks: Vec<&[u8]> = Vec::new();
    let mut off = 8usize;
    while off + 12 <= src_png.len() {
        let len = u32::from_be_bytes([
            src_png[off],
            src_png[off + 1],
            src_png[off + 2],
            src_png[off + 3],
        ]) as usize;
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
        let len = u32::from_be_bytes([
            dst_png[doff],
            dst_png[doff + 1],
            dst_png[doff + 2],
            dst_png[doff + 3],
        ]) as usize;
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
    fn rect_cover_patch_replaces_target_region_cleanly() {
        let mut base = RgbaImage::from_pixel(100, 100, Rgba([10, 20, 30, 255]));
        let patch = RgbaImage::from_pixel(200, 100, Rgba([220, 40, 50, 255]));
        let spec = PatchSpec {
            target: [0.2, 0.3, 0.6, 0.7],
            src_crop: None,
            fit: FitMode::Cover,
            align_x: 0.5,
            align_y: 0.5,
            shape: MaskShape::Rect,
            feather_px: 0.0,
            corner_radius: 0.0,
            opacity: 1.0,
            border_width: 2,
            border_color: [255, 255, 255],
        };
        let rect = apply_patch(&mut base, &patch, &spec);
        assert_eq!(rect, [20, 30, 60, 70]);
        // 外部像素保持底图颜色
        assert_eq!(base.get_pixel(10, 10).0, [10, 20, 30, 255]);
        // 边框像素为白色
        assert_eq!(base.get_pixel(20, 30).0, [255, 255, 255, 255]);
        // 内部像素为贴图颜色
        assert_eq!(base.get_pixel(40, 50).0, [220, 40, 50, 255]);
    }

    #[test]
    fn ellipse_feathered_patch_blends_center_and_preserves_corners() {
        let mut base = RgbaImage::from_pixel(100, 100, Rgba([0, 0, 200, 255]));
        let patch = RgbaImage::from_pixel(80, 80, Rgba([200, 0, 0, 255]));
        let spec = PatchSpec {
            target: [0.1, 0.1, 0.9, 0.9],
            src_crop: None,
            fit: FitMode::Cover,
            align_x: 0.5,
            align_y: 0.5,
            shape: MaskShape::Ellipse,
            feather_px: 12.0,
            corner_radius: 0.0,
            opacity: 1.0,
            border_width: 0,
            border_color: [255, 255, 255],
        };
        apply_patch(&mut base, &patch, &spec);
        // 椭圆中心完全被红色替换
        assert_eq!(base.get_pixel(50, 50).0, [200, 0, 0, 255]);
        // 矩形目标框的四角落在椭圆外，保持底图蓝色
        assert_eq!(base.get_pixel(11, 11).0, [0, 0, 200, 255]);
    }
}
